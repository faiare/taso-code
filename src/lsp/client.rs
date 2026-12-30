//! 言語サーバーのプロセスと、それとの JSON-RPC。
//!
//! 標準入出力の読み書きは、それぞれ専用のスレッドで行う（GPUI のバックグラウンドの
//! スレッドを、待ち続ける読み込みで塞がない）。サーバーが知らせてきたことは
//! [`ServerMessage`] としてチャンネルに流し、UI の側で受ける。

use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::io::{BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Instant;

use anyhow::{Result, anyhow};
use futures::channel::{mpsc as async_mpsc, oneshot};
use futures::{FutureExt as _, StreamExt as _};
use lsp_types::notification::{Cancel, Exit, Notification};
use lsp_types::request::{
    ApplyWorkspaceEdit, InlayHintRefreshRequest, RegisterCapability, Request,
    SemanticTokensRefresh, Shutdown, UnregisterCapability,
};
use lsp_types::{ApplyWorkspaceEditParams, WorkspaceEdit};
use serde::Deserialize as _;
use serde_json::{Value, json};

use crate::child_process::ProcessGroup;
use crate::localization::{tr, tr_format};
use crate::message_transport::{read_message, write_message};
use crate::shutdown::{self, POLL, STOP_GRACE};

/// サーバーから UI に知らせること。
pub enum ServerMessage {
    Notification {
        method: String,
        params: Value,
    },
    /// サーバーが終わった。標準エラーの最後の部分を添える。
    Exited {
        stderr: String,
    },
}

/// 応答を待っている要求。サーバーが終わったら `None` にする。送る側を捨てると、待っている側には
/// 終わったことが伝わる。終わった後に足そうとした要求も、足さずに捨てて、待たせ続けない。
type Pending = Arc<Mutex<Option<HashMap<i64, oneshot::Sender<Result<Value>>>>>>;

/// `pending` に要求を足す。サーバーが終わっていれば、`sender` を捨てる。
fn add_pending(pending: &Pending, id: i64, sender: oneshot::Sender<Result<Value>>) {
    if let Some(waiting) = &mut *pending
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
    {
        waiting.insert(id, sender);
    }
}

/// `pending` から要求を除いて返す。
fn take_pending(pending: &Pending, id: i64) -> Option<oneshot::Sender<Result<Value>>> {
    pending
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_mut()?
        .remove(&id)
}

/// サーバーの求める編集の渡し先。受け入れている間だけある。
type EditSink = Arc<Mutex<Option<async_mpsc::UnboundedSender<EditRequest>>>>;

/// サーバーが求めた編集（`workspace/applyEdit`）。答えずに捨てると、断ったことにする。
pub struct EditRequest {
    id: Value,
    edit: Option<WorkspaceEdit>,
    /// 答えたら取り出す。
    outgoing: Option<mpsc::Sender<Vec<u8>>>,
}

impl EditRequest {
    /// 求められた編集。読めない要求なら `None`。
    pub fn take_edit(&mut self) -> Option<WorkspaceEdit> {
        self.edit.take()
    }

    pub fn accept(mut self) {
        self.answer(&json!({"applied": true}));
    }

    pub fn refuse(mut self, reason: &str) {
        self.answer(&json!({"applied": false, "failureReason": reason}));
    }

    fn answer(&mut self, result: &Value) {
        if let Some(outgoing) = self.outgoing.take() {
            let body = json!({"jsonrpc": "2.0", "id": self.id, "result": result});
            outgoing.send(body.to_string().into_bytes()).ok();
        }
    }
}

impl Drop for EditRequest {
    fn drop(&mut self) {
        self.answer(&json!({
            "applied": false,
            "failureReason": tr!(
                "利用者が選んだ操作のほかでは、ファイルを書き換えません",
                "Files are only changed by actions the user chose",
                "사용자가 선택한 작업 외에는 파일을 변경하지 않습니다"
            ),
        }));
    }
}

/// サーバーの求める編集を受け取る。捨てると、受け入れるのをやめる。
///
/// 読むスレッドが直接渡すので、要求の答えが届いたときには、それより前に求められた編集も届いている。
pub struct AcceptedEdits {
    received: async_mpsc::UnboundedReceiver<EditRequest>,
    sink: EditSink,
}

impl AcceptedEdits {
    /// 次に求められる編集。サーバーが終わったら `None`。
    pub fn next(
        &mut self,
    ) -> futures::stream::Next<'_, async_mpsc::UnboundedReceiver<EditRequest>> {
        self.received.next()
    }

    /// 届いている編集。
    pub fn received(&mut self) -> Option<EditRequest> {
        self.received.next().now_or_never().flatten()
    }
}

impl Drop for AcceptedEdits {
    fn drop(&mut self) {
        stop_accepting(&self.sink);
    }
}

fn stop_accepting(sink: &EditSink) {
    sink.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
}

/// サーバーが、診断を問い合わせ直すよう頼む要求。応えたうえで、UI にも知らせる。
pub const DIAGNOSTIC_REFRESH: &str = "workspace/diagnostic/refresh";

/// サーバーが、選択肢を付けて利用者に見せる文。選択は返さず、文だけを見せる。
pub const SHOW_MESSAGE_REQUEST: &str = "window/showMessageRequest";

/// 調べている間にサーバーの見ている内容が変わり、答えを出せなかった。まだ答えが要るなら、
/// 尋ね直す（rust-analyzer は、プロジェクトを読み込み終えた直後によく返す）。
#[derive(Debug)]
pub struct ContentModified;

impl ContentModified {
    const CODE: i64 = -32801;
}

impl std::fmt::Display for ContentModified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr!(
            "調べている間に内容が変わりました",
            "The content changed during the request",
            "요청을 처리하는 동안 내용이 변경되었습니다"
        ))
    }
}

impl std::error::Error for ContentModified {}

/// 標準エラーのうち、終わったときに見せるために残す長さ。
const STDERR_TAIL: usize = 4 * 1024;

/// `child` の標準入力・標準出力・標準エラー。
fn pipes(child: &mut Child) -> Result<(ChildStdin, ChildStdout, ChildStderr)> {
    let stdin = child.stdin.take().ok_or_else(|| {
        anyhow!(tr!(
            "標準入力がありません",
            "Standard input is unavailable",
            "표준 입력이 없습니다"
        ))
    })?;
    let stdout = child.stdout.take().ok_or_else(|| {
        anyhow!(tr!(
            "標準出力がありません",
            "Standard output is unavailable",
            "표준 출력이 없습니다"
        ))
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        anyhow!(tr!(
            "標準エラーがありません",
            "Standard error is unavailable",
            "표준 오류가 없습니다"
        ))
    })?;
    Ok((stdin, stdout, stderr))
}

/// サーバーが終わって、答えを受け取れないこと。
#[derive(Debug)]
pub struct Exited;

impl std::error::Error for Exited {}

impl std::fmt::Display for Exited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr!(
            "言語サーバーが終了しました",
            "The language server exited",
            "언어 서버가 종료되었습니다"
        ))
    }
}

pub fn exited() -> anyhow::Error {
    Exited.into()
}

/// 要求の送り先。サーバーを持たずに、別のスレッドからも送れる。
#[derive(Clone)]
pub struct Requester {
    outgoing: mpsc::Sender<Vec<u8>>,
    pending: Pending,
    next_id: Arc<AtomicI64>,
}

pub struct LanguageServer {
    requester: Requester,
    edits: EditSink,
    /// 知らせを送った回数。
    notified: AtomicU64,
    /// `workspace/configuration` への答え。
    settings: Arc<Mutex<Value>>,
    /// サーバーと、サーバーが起動したプロセス。止めるときに取り出す。
    processes: Cell<Option<ProcessGroup>>,
    shutdown: shutdown::Shutdown,
}

/// 落とすと、`LanguageServer` をほかに持っているものがあっても、サーバーを止める。
///
/// エディタの受け口や答えを待つ処理も `LanguageServer` を持つので、それらがなくなるのを待つと、
/// ウィンドウを閉じてもサーバーが残りうる。
pub struct StopOnDrop(pub Rc<LanguageServer>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

impl Drop for LanguageServer {
    fn drop(&mut self) {
        self.stop();
    }
}

impl LanguageServer {
    /// `shutdown` と `exit` で終わるよう頼み、少し待ってからグループごと止める。待つのは専用の
    /// スレッドで行い、アプリが終わるときはそれを待たせる。止めた後に呼んでも、何もしない。
    ///
    /// 返す受け口は、止まり終えると（何も届かずに）閉じる。
    pub fn stop(&self) -> Option<oneshot::Receiver<()>> {
        let processes = self.processes.take()?;
        let id = self.requester.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, answer) = oneshot::channel();
        add_pending(&self.requester.pending, id, sender);
        self.requester
            .outgoing
            .send(
                json!({"jsonrpc": "2.0", "id": id, "method": Shutdown::METHOD})
                    .to_string()
                    .into_bytes(),
            )
            .ok();
        let outgoing = self.requester.outgoing.clone();
        let hold = self.shutdown.hold();
        let (stopping, stopped) = oneshot::channel::<()>();
        // スレッドを作れなければ、`processes` がここで落ちて、待たずに止まる。
        thread::Builder::new()
            .name("lsp-stop".into())
            .spawn(move || {
                // `processes` を落として止め終えてから落ちるよう、先に置く。
                let _stopping = stopping;
                let _hold = hold;
                let mut processes = processes;
                wait_for_exit(&mut processes, answer, &outgoing);
            })
            .ok();
        Some(stopped)
    }
}

/// `shutdown` の答えが届いたら `exit` を送り、サーバーが終わるか猶予が過ぎるまで待つ。
fn wait_for_exit(
    processes: &mut ProcessGroup,
    mut answer: oneshot::Receiver<Result<Value>>,
    outgoing: &mpsc::Sender<Vec<u8>>,
) {
    let deadline = Instant::now() + STOP_GRACE;
    let mut asked = false;
    while Instant::now() < deadline && matches!(processes.try_wait(), Ok(None)) {
        // エラーの答えでも、`exit` は送る。
        if !asked && !matches!(answer.try_recv(), Ok(None)) {
            asked = true;
            outgoing
                .send(
                    json!({"jsonrpc": "2.0", "method": Exit::METHOD})
                        .to_string()
                        .into_bytes(),
                )
                .ok();
        }
        thread::sleep(POLL);
    }
}

/// 送った要求。応答が届く前に捨てると、サーバーに取りやめを知らせる。
struct InFlight {
    id: i64,
    pending: Pending,
    outgoing: mpsc::Sender<Vec<u8>>,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        // 応答が届いていれば、すでに `pending` から除かれている。
        let waiting = take_pending(&self.pending, self.id);
        if waiting.is_some()
            && let Ok(body) = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "method": Cancel::METHOD,
                "params": {"id": self.id},
            }))
        {
            self.outgoing.send(body).ok();
        }
    }
}

impl Requester {
    /// [`LanguageServer::request`] と同じ。
    pub fn request<R: Request>(
        &self,
        params: &R::Params,
    ) -> impl Future<Output = Result<R::Result>> + use<R> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        add_pending(&self.pending, id, sender);
        let sent = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": R::METHOD,
            "params": without_nulls(params),
        }))
        .map_err(anyhow::Error::from)
        .and_then(|body| self.outgoing.send(body).map_err(|_| exited()));
        let in_flight = InFlight {
            id,
            pending: self.pending.clone(),
            outgoing: self.outgoing.clone(),
        };
        async move {
            let _in_flight = in_flight;
            sent?;
            let value = receiver.await.map_err(|_| exited())??;
            Ok(serde_json::from_value(value)?)
        }
    }
}

impl LanguageServer {
    /// `program` を `root` で起動する。サーバーからの知らせは `incoming` に流す。
    ///
    /// サーバーが呼ぶプログラム（`php` など）も見つかるよう、`search_path` を `PATH` にする
    /// （GUI から起動すると、`PATH` に入っていないことが多い）。アプリの終了は、`shutdown` で
    /// サーバーが止まるまで待たせる。
    pub fn spawn(
        program: &Path,
        args: &[String],
        settings: Value,
        root: &Path,
        search_path: &[PathBuf],
        incoming: async_mpsc::UnboundedSender<ServerMessage>,
        shutdown: shutdown::Shutdown,
    ) -> Result<Self> {
        let mut processes = ProcessGroup::new()?;
        let child = processes
            .spawn(
                Command::new(program)
                    .args(args)
                    .env("PATH", std::env::join_paths(search_path)?)
                    .current_dir(root)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .map_err(|error| {
                let program = program.display();
                anyhow!(tr_format!(
                    "{program} を起動できません: {error}",
                    "Couldn't start {program}: {error}",
                    "{program}을(를) 시작할 수 없습니다: {error}"
                ))
            })?;
        let (stdin, stdout, mut stderr) = pipes(child)?;

        let (outgoing, outgoing_rx) = mpsc::channel::<Vec<u8>>();
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let edits: EditSink = Arc::default();
        let settings = Arc::new(Mutex::new(settings));

        thread::Builder::new()
            .name("lsp-writer".into())
            .spawn(move || {
                let mut stdin = stdin;
                for body in outgoing_rx {
                    if write_message(&mut stdin, &body).is_err() {
                        break;
                    }
                }
            })?;

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let stderr_thread = thread::Builder::new().name("lsp-stderr".into()).spawn({
            let stderr_tail = stderr_tail.clone();
            move || {
                let mut buffer = [0u8; 4096];
                while let Ok(read) = stderr.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    let mut tail = stderr_tail
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    tail.push_str(&String::from_utf8_lossy(&buffer[..read]));
                    if tail.len() > STDERR_TAIL {
                        let cut = tail.ceil_char_boundary(tail.len() - STDERR_TAIL);
                        tail.drain(..cut);
                    }
                }
            }
        })?;

        thread::Builder::new().name("lsp-reader".into()).spawn({
            let pending = pending.clone();
            let outgoing = outgoing.clone();
            let edits = edits.clone();
            let settings = settings.clone();
            move || {
                let mut stdout = BufReader::new(stdout);
                while let Ok(Some(body)) = read_message(&mut stdout) {
                    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
                        continue;
                    };
                    dispatch(&message, &settings, &pending, &edits, &outgoing, &incoming);
                }
                stop_accepting(&edits);
                *pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
                stderr_thread.join().ok();
                let stderr = std::mem::take(
                    &mut *stderr_tail
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                );
                incoming
                    .unbounded_send(ServerMessage::Exited { stderr })
                    .ok();
            }
        })?;

        Ok(Self {
            requester: Requester {
                outgoing,
                pending,
                next_id: Arc::new(AtomicI64::new(1)),
            },
            edits,
            notified: AtomicU64::new(0),
            settings,
            processes: Cell::new(Some(processes)),
            shutdown,
        })
    }

    /// 要求を送る。返ったら、その結果になる。返る前に捨てると、要求を取りやめる。
    pub fn request<R: Request>(
        &self,
        params: &R::Params,
    ) -> impl Future<Output = Result<R::Result>> + use<R> {
        self.requester.request::<R>(params)
    }

    pub fn requester(&self) -> Requester {
        self.requester.clone()
    }

    /// サーバーの求める編集を受け入れ始める。すでに受け入れていれば `None`。
    pub fn accept_edits(&self) -> Option<AcceptedEdits> {
        let mut sink = self
            .edits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if sink.is_some() {
            return None;
        }
        let (sender, received) = async_mpsc::unbounded();
        *sink = Some(sender);
        Some(AcceptedEdits {
            received,
            sink: self.edits.clone(),
        })
    }

    /// 知らせを送る。
    pub fn notify<N: Notification>(&self, params: &N::Params) {
        self.notified.fetch_add(1, Ordering::Relaxed);
        if let Ok(body) = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "method": N::METHOD,
            "params": without_nulls(params),
        })) {
            self.requester.outgoing.send(body).ok();
        }
    }

    /// `workspace/configuration` への答えを替える。サーバーは、知らせるまで尋ね直さない。
    pub fn set_settings(&self, settings: Value) {
        *self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = settings;
    }

    /// 知らせを送った回数。変わっていれば、ファイルの中身が変わって、前の応答が
    /// 古くなっているかもしれない。
    pub fn notified(&self) -> u64 {
        self.notified.load(Ordering::Relaxed)
    }
}

/// `params` の最上位の、値のない（`null` の）フィールドを除いて JSON にする。
///
/// lsp-types は値のない任意のフィールドを `null` として書くことがあるが、LSP では書かないのが
/// 正しく、`null` を受け付けないサーバーがある（TypeScript 7 の `textDocument/diagnostic` の
/// `identifier` など）。
fn without_nulls(params: &impl serde::Serialize) -> Value {
    let mut value = serde_json::to_value(params).unwrap_or(Value::Null);
    if let Value::Object(fields) = &mut value {
        fields.retain(|_, field| !field.is_null());
    }
    value
}

/// 読んだメッセージを、応答・サーバーからの要求・知らせに振り分ける。
fn dispatch(
    message: &Value,
    settings: &Mutex<Value>,
    pending: &Pending,
    edits: &EditSink,
    outgoing: &mpsc::Sender<Vec<u8>>,
    incoming: &async_mpsc::UnboundedSender<ServerMessage>,
) {
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id").cloned();
    match (method, id) {
        // 応答。
        (None, Some(id)) => {
            let Some(waiting) = id.as_i64().and_then(|id| take_pending(pending, id)) else {
                return;
            };
            let result = match message.get("error") {
                Some(error) if error["code"] == ContentModified::CODE => {
                    Err(ContentModified.into())
                }
                Some(error) => Err(anyhow!(
                    "{}",
                    error.get("message").and_then(Value::as_str).unwrap_or(tr!(
                        "言語サーバーがエラーを返しました",
                        "The language server returned an error",
                        "언어 서버가 오류를 반환했습니다"
                    ))
                )),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            waiting.send(result).ok();
        }
        // 受け入れていなければ、`request` が捨てられて断る。
        (Some(ApplyWorkspaceEdit::METHOD), Some(id)) => {
            let request = EditRequest {
                id,
                edit: message
                    .get("params")
                    .and_then(|params| ApplyWorkspaceEditParams::deserialize(params).ok())
                    .map(|params| params.edit),
                outgoing: Some(outgoing.clone()),
            };
            let sink = edits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(sink) = &*sink {
                sink.unbounded_send(request).ok();
            }
        }
        // サーバーからの要求。応えないと待ち続けるサーバーがあるので、必ず応える。
        (Some(method), Some(id)) => {
            if matches!(
                method,
                DIAGNOSTIC_REFRESH
                    | InlayHintRefreshRequest::METHOD
                    | SemanticTokensRefresh::METHOD
                    | SHOW_MESSAGE_REQUEST
                    | RegisterCapability::METHOD
                    | UnregisterCapability::METHOD
            ) {
                incoming
                    .unbounded_send(ServerMessage::Notification {
                        method: method.to_owned(),
                        params: message.get("params").cloned().unwrap_or(Value::Null),
                    })
                    .ok();
            }
            let result = {
                let settings = settings
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                answer_server_request(method, message.get("params"), &settings)
            };
            if let Ok(body) =
                serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
            {
                outgoing.send(body).ok();
            }
        }
        (Some(method), None) => {
            incoming
                .unbounded_send(ServerMessage::Notification {
                    method: method.to_owned(),
                    params: message.get("params").cloned().unwrap_or(Value::Null),
                })
                .ok();
        }
        (None, None) => {}
    }
}

/// サーバーからの要求への答え。設定（`workspace/configuration`）は `settings` から引き、
/// ほかは既定（`null`）で答える。
fn answer_server_request(method: &str, params: Option<&Value>, settings: &Value) -> Value {
    match method {
        "workspace/configuration" => {
            let items = params
                .and_then(|params| params.get("items"))
                .and_then(Value::as_array)
                .map_or(&[][..], Vec::as_slice);
            Value::Array(
                items
                    .iter()
                    .map(|item| {
                        let section = item.get("section").and_then(Value::as_str).unwrap_or("");
                        setting(settings, section).cloned().unwrap_or(Value::Null)
                    })
                    .collect(),
            )
        }
        _ => Value::Null,
    }
}

/// `settings` の中の、`.` で区切った `section`（`""` なら全体）。
fn setting<'a>(settings: &'a Value, section: &str) -> Option<&'a Value> {
    section
        .split('.')
        .filter(|key| !key.is_empty())
        .try_fold(settings, |value, key| value.get(key))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use futures::channel::mpsc as async_mpsc;
    use futures::{FutureExt as _, StreamExt as _};
    use lsp_types::request::Shutdown as ShutdownRequest;
    use serde_json::{Value, json};

    use super::{Exited, LanguageServer, ServerMessage, answer_server_request, without_nulls};
    use crate::child_process::tests::{is_running, wait_for, wait_for_pids, wait_until_gone};
    use crate::shutdown::Shutdown;

    /// `script` を `dir` で動かす偽のサーバー。
    fn spawn(dir: &Path, script: &str) -> LanguageServer {
        spawn_with_messages(dir, script).0
    }

    fn spawn_with_messages(
        dir: &Path,
        script: &str,
    ) -> (LanguageServer, async_mpsc::UnboundedReceiver<ServerMessage>) {
        let (incoming, messages) = async_mpsc::unbounded();
        let server = LanguageServer::spawn(
            "/bin/sh".as_ref(),
            &["-c".to_owned(), script.to_owned()],
            Value::Null,
            dir,
            &[PathBuf::from("/usr/bin"), PathBuf::from("/bin")],
            incoming,
            Shutdown::default(),
        )
        .unwrap();
        (server, messages)
    }

    /// 起動してすぐに終わるサーバーでは、最初の要求が、終わったと分かった後になりうる。
    #[test]
    fn a_request_after_the_server_exited_fails_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (server, mut messages) = spawn_with_messages(dir.path(), "exit 7");
        let message = wait_for("サーバーの終了", || {
            messages.next().now_or_never().flatten()
        });
        assert!(matches!(message, ServerMessage::Exited { .. }));

        let answer = server.request::<ShutdownRequest>(&()).now_or_never();

        let error = answer.expect("答えを待ち続ける").unwrap_err();
        assert!(error.is::<Exited>(), "{error}");
    }

    #[test]
    fn dropping_a_server_also_stops_the_processes_it_started() {
        let dir = tempfile::tempdir().unwrap();
        // 標準入力を読まないので、頼んでも閉じても終わらない。失敗しても残り続けないよう、
        // 孫は 60 秒で終わる。
        let server = spawn(
            dir.path(),
            r#"sleep 60 & echo "$$ $!" > pids.tmp; mv pids.tmp pids; wait"#,
        );
        let pids = wait_for_pids(&dir.path().join("pids"));
        assert_eq!(pids.len(), 2);
        assert!(pids.iter().all(|&pid| is_running(pid)));

        drop(server);

        wait_until_gone(&pids);
    }

    #[test]
    fn dropping_a_server_asks_it_to_shut_down_and_then_to_exit() {
        let dir = tempfile::tempdir().unwrap();
        // `shutdown` を読んだら答え、その後に届いたものを書いて終わる。
        let script = r#"
            receive() {
                read -r _ length; read -r _
                dd bs=1 count="${length%?}" 2>/dev/null
            }
            echo $$ > pids.tmp; mv pids.tmp pids
            receive > first
            answer='{"jsonrpc":"2.0","id":1,"result":null}'
            printf 'Content-Length: %s\r\n\r\n%s' "${#answer}" "$answer"
            receive > second
        "#;
        let server = spawn(dir.path(), script);
        let pids = wait_for_pids(&dir.path().join("pids"));

        drop(server);

        wait_until_gone(&pids);
        let method = |file: &str| {
            let body = fs::read_to_string(dir.path().join(file)).unwrap();
            serde_json::from_str::<Value>(&body).unwrap()["method"].clone()
        };
        assert_eq!(method("first"), "shutdown");
        assert_eq!(method("second"), "exit");
    }

    #[test]
    fn top_level_null_fields_are_left_out() {
        let params = json!({"a": null, "b": {"c": null}, "d": 1});
        assert_eq!(without_nulls(&params), json!({"b": {"c": null}, "d": 1}));
    }

    #[test]
    fn configuration_requests_are_answered_from_the_settings() {
        let settings = json!({"vtsls": {"autoUseWorkspaceTsdk": true}});
        let params = json!({"items": [{"section": ""}, {"section": "vtsls.autoUseWorkspaceTsdk"}, {"section": "html"}]});
        assert_eq!(
            answer_server_request("workspace/configuration", Some(&params), &settings),
            json!([settings.clone(), true, null])
        );
    }

    #[test]
    fn configuration_requests_get_one_null_per_item() {
        let params = json!({"items": [{"section": "a"}, {"section": "b"}]});
        assert_eq!(
            answer_server_request("workspace/configuration", Some(&params), &Value::Null),
            json!([null, null])
        );
        assert_eq!(
            answer_server_request("client/registerCapability", None, &Value::Null),
            Value::Null
        );
    }
}

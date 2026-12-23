//! 言語サーバーのプロセスと、それとの JSON-RPC。
//!
//! 標準入出力の読み書きは、それぞれ専用のスレッドで行う（GPUI のバックグラウンドの
//! スレッドを、待ち続ける読み込みで塞がない）。サーバーが知らせてきたことは
//! [`ServerMessage`] としてチャンネルに流し、UI の側で受ける。

use std::collections::HashMap;
use std::future::Future;
use std::io::{BufReader, Read as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use anyhow::{Result, anyhow};
use futures::channel::{mpsc as async_mpsc, oneshot};
use lsp_types::notification::{Cancel, Notification};
use lsp_types::request::Request;
use rustix::process::{Pid, Signal};
use serde_json::{Value, json};

use super::transport::{read_message, write_message};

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

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>>;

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
        f.write_str("調べている間に内容が変わりました")
    }
}

impl std::error::Error for ContentModified {}

/// 標準エラーのうち、終わったときに見せるために残す長さ。
const STDERR_TAIL: usize = 4 * 1024;

pub struct LanguageServer {
    outgoing: mpsc::Sender<Vec<u8>>,
    pending: Pending,
    next_id: AtomicI64,
    /// 知らせを送った回数。
    notified: AtomicU64,
    /// 落とすと、サーバーを止める。
    _processes: ProcessGroup,
}

/// サーバーと、サーバーが起動したプロセスをまとめて止めるためのプロセスグループ。
///
/// 標準入力が閉じても終わらないサーバー（Phpactor）や、サーバーだけを止めると残る子プロセスが
/// ある。アプリが強制終了されたときは `Drop` も動かないので、グループのリーダーに見張りを置く。
/// 見張りはアプリとつないだパイプが閉じるのを待ち、閉じたら（アプリがどう終わっても、OS が
/// 閉じる）自分のグループごと止める。
struct ProcessGroup {
    watchdog: Child,
    server: Option<Child>,
}

impl ProcessGroup {
    fn new() -> Result<Self> {
        let watchdog = Command::new("/bin/sh")
            .args(["-c", "read -r _; kill -KILL 0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|error| anyhow!("言語サーバーの見張りを起動できません: {error}"))?;
        Ok(Self {
            watchdog,
            server: None,
        })
    }

    /// `command` をこのグループで起動する。
    fn spawn(&mut self, command: &mut Command) -> Result<&mut Child> {
        let group = i32::try_from(self.watchdog.id())?;
        let server = command.process_group(group).spawn()?;
        Ok(self.server.insert(server))
    }
}

impl Drop for ProcessGroup {
    /// 片付けを待たずに止める。行儀よく終えるなら、先に `shutdown` と `exit` を送っておく。
    fn drop(&mut self) {
        // 見張りはまだ回収していないので、この番号がほかのグループに使い回されることはない。
        rustix::process::kill_process_group(Pid::from_child(&self.watchdog), Signal::KILL).ok();
        if let Some(server) = &mut self.server {
            server.wait().ok();
        }
        self.watchdog.wait().ok();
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
        let waiting = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.id);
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

impl LanguageServer {
    /// `program` を `root` で起動する。サーバーからの知らせは `incoming` に流す。
    ///
    /// サーバーが呼ぶプログラム（`php` など）も見つかるよう、`search_path` を `PATH` にする
    /// （GUI から起動すると、`PATH` に入っていないことが多い）。
    pub fn spawn(
        program: &Path,
        args: &[String],
        env: &[(&'static str, PathBuf)],
        settings: Value,
        root: &Path,
        search_path: &[PathBuf],
        incoming: async_mpsc::UnboundedSender<ServerMessage>,
    ) -> Result<Self> {
        let mut processes = ProcessGroup::new()?;
        let child = processes
            .spawn(
                Command::new(program)
                    .args(args)
                    .envs(env.iter().map(|(name, value)| (name, value)))
                    .env("PATH", std::env::join_paths(search_path)?)
                    .current_dir(root)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .map_err(|error| anyhow!("{} を起動できません: {error}", program.display()))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("標準入力がありません"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("標準出力がありません"))?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("標準エラーがありません"))?;

        let (outgoing, outgoing_rx) = mpsc::channel::<Vec<u8>>();
        let pending: Pending = Arc::default();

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
            move || {
                let mut stdout = BufReader::new(stdout);
                while let Ok(Some(body)) = read_message(&mut stdout) {
                    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
                        continue;
                    };
                    dispatch(&message, &settings, &pending, &outgoing, &incoming);
                }
                // 応答を待っているものには、終わったことを返す。
                for (_, waiting) in pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .drain()
                {
                    waiting
                        .send(Err(anyhow!("言語サーバーが終了しました")))
                        .ok();
                }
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
            outgoing,
            pending,
            next_id: AtomicI64::new(1),
            notified: AtomicU64::new(0),
            _processes: processes,
        })
    }

    /// 要求を送る。返ったら、その結果になる。返る前に捨てると、要求を取りやめる。
    pub fn request<R: Request>(
        &self,
        params: &R::Params,
    ) -> impl Future<Output = Result<R::Result>> + use<R> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id, sender);
        let sent = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": R::METHOD,
            "params": without_nulls(params),
        }))
        .map_err(anyhow::Error::from)
        .and_then(|body| {
            self.outgoing
                .send(body)
                .map_err(|_| anyhow!("言語サーバーが終了しました"))
        });
        let in_flight = InFlight {
            id,
            pending: self.pending.clone(),
            outgoing: self.outgoing.clone(),
        };
        async move {
            let _in_flight = in_flight;
            sent?;
            let value = receiver
                .await
                .map_err(|_| anyhow!("言語サーバーが終了しました"))??;
            Ok(serde_json::from_value(value)?)
        }
    }

    /// 知らせを送る。
    pub fn notify<N: Notification>(&self, params: &N::Params) {
        self.notified.fetch_add(1, Ordering::Relaxed);
        if let Ok(body) = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "method": N::METHOD,
            "params": without_nulls(params),
        })) {
            self.outgoing.send(body).ok();
        }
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
    settings: &Value,
    pending: &Pending,
    outgoing: &mpsc::Sender<Vec<u8>>,
    incoming: &async_mpsc::UnboundedSender<ServerMessage>,
) {
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id").cloned();
    match (method, id) {
        // 応答。
        (None, Some(id)) => {
            let Some(waiting) = id.as_i64().and_then(|id| {
                pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&id)
            }) else {
                return;
            };
            let result = match message.get("error") {
                Some(error) if error["code"] == ContentModified::CODE => {
                    Err(ContentModified.into())
                }
                Some(error) => Err(anyhow!(
                    "{}",
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("言語サーバーがエラーを返しました")
                )),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            waiting.send(result).ok();
        }
        // サーバーからの要求。応えないと待ち続けるサーバーがあるので、必ず応える。
        (Some(method), Some(id)) => {
            if matches!(method, DIAGNOSTIC_REFRESH | SHOW_MESSAGE_REQUEST) {
                incoming
                    .unbounded_send(ServerMessage::Notification {
                        method: method.to_owned(),
                        params: message.get("params").cloned().unwrap_or(Value::Null),
                    })
                    .ok();
            }
            let result = answer_server_request(method, message.get("params"), settings);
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
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use futures::channel::mpsc as async_mpsc;
    use rustix::process::{Pid, Signal, test_kill_process};
    use serde_json::{Value, json};

    use super::{LanguageServer, ProcessGroup, answer_server_request, without_nulls};

    /// `ready` が値を返すまで待つ。
    fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + crate::test_wait::TIMEOUT;
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(Instant::now() < deadline, "{what}を待ちきれません");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn dropping_a_server_also_stops_the_processes_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let pids = dir.path().join("pids");
        // 標準入力を読まないので、閉じても終わらない偽のサーバー。書きかけを読まれないよう、
        // 自分と孫の番号は別名で書いてから移す。失敗しても残り続けないよう、孫は 60 秒で終わる。
        let script = r#"sleep 60 & echo "$$ $!" > pids.tmp; mv pids.tmp pids; wait"#;
        let (incoming, _messages) = async_mpsc::unbounded();
        let server = LanguageServer::spawn(
            "/bin/sh".as_ref(),
            &["-c".to_owned(), script.to_owned()],
            &[],
            Value::Null,
            dir.path(),
            &[PathBuf::from("/usr/bin"), PathBuf::from("/bin")],
            incoming,
        )
        .unwrap();
        let written = wait_for("番号の書き出し", || {
            std::fs::read_to_string(&pids).ok()
        });
        let pids: Vec<Pid> = written
            .split_whitespace()
            .map(|pid| Pid::from_raw(pid.parse().unwrap()).unwrap())
            .collect();
        assert_eq!(pids.len(), 2);
        assert!(pids.iter().all(|&pid| test_kill_process(pid).is_ok()));

        drop(server);

        wait_for("サーバーと孫の終了", || {
            pids.iter()
                .all(|&pid| test_kill_process(pid).is_err())
                .then_some(())
        });
    }

    #[test]
    fn a_server_is_stopped_when_the_pipe_to_the_app_closes_without_drop() {
        let mut group = ProcessGroup::new().unwrap();
        group.spawn(Command::new("/bin/sleep").arg("60")).unwrap();

        // アプリが強制終了されると、OS がパイプのアプリ側を閉じる。
        drop(group.watchdog.stdin.take());

        let server = group.server.as_mut().unwrap();
        let status = wait_for("サーバーの終了", || server.try_wait().unwrap());
        assert_eq!(status.signal(), Some(Signal::KILL.as_raw()));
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

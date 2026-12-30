//! 1 回のデバッグ。アダプタのプロセスと、それへの接続（子のセッションを含む）を持つ。
//!
//! 言語の違いは [`Plan`] に収め、ここでは言語を見分けない。
//!
//! - 開始の要求（`launch`・`attach`）の応答は、設定を終えるまで来ないことがあるので、待たずに
//!   進める。ブレークポイントは `initialized` が届いてから送る。
//! - 再開とステップは、送ったときに「動いている」とする。応答より先に、次の停止が届きうる。
//! - 止まっている間に取った番号（フレームや変数）は、再開すると無効になる。停止ごとに番号を
//!   振り、待つ間に変わっていれば答えを捨てる。
//! - 子のセッションは、親より先に切断する。先に親を切断すると、答えないアダプタがある。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Result, anyhow, bail};
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::future::{Either, join_all, select};
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::{AppContext as _, AsyncApp, Context, EventEmitter, Task, WeakEntity};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::client::{Client, Incoming, ReverseRequest};
use super::process::{Adapter, AdapterSource};
use super::protocol::{
    Capabilities, Evaluated, Frame, ReportedBreakpoint, Scope, SourceBreakpoint, ThreadInfo,
    Variable,
};
use crate::localization::{tr, tr_format};
use crate::shutdown::{self, STOP_GRACE};

/// 開始の要求。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartRequest {
    /// プログラムを起動する（または、つながるのを待ち受ける）。終えるときは、起動したものも止める。
    Launch,
    /// 動いているプログラムにつなぐ。終えるときは、切り離すだけにする。
    Attach,
}

impl StartRequest {
    fn command(self) -> &'static str {
        match self {
            Self::Launch => "launch",
            Self::Attach => "attach",
        }
    }
}

/// デバッグの始め方。言語ごとの違いは、すべてここに収める。
#[derive(Clone, Debug)]
pub struct Plan {
    pub adapter: AdapterSource,
    /// アダプタに名乗らせる種類。
    pub adapter_id: String,
    pub request: StartRequest,
    pub arguments: Value,
    /// アダプタが知らせた後に自分で再開する、停止の理由（`stopped` の `reason`）。止まったことに
    /// しない。
    pub passing_stops: &'static [&'static str],
}

/// ファイルごとのブレークポイント。
pub type FileBreakpoints = BTreeMap<PathBuf, Vec<SourceBreakpoint>>;

type ConnectionId = usize;

/// 接続をまたいでスレッドを見分ける。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadKey {
    connection: ConnectionId,
    id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    /// 停止ごとに変わる番号。
    number: u64,
    /// `breakpoint`・`step`・`exception` など。
    pub reason: String,
    /// 例外の文など。
    pub text: Option<String>,
}

#[derive(Debug)]
pub struct Thread {
    pub name: String,
    pub stop: Option<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Over,
    Into,
    Out,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Starting,
    Active,
    Stopping,
    /// 終わった。始められなかったか、途中で切れたなら、その理由。
    Ended(Option<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionEvent {
    /// 利用者の見る所で止まった。
    Stopped(ThreadKey),
    Output {
        category: String,
        text: String,
    },
    Ended,
}

struct Connection {
    client: Rc<Client>,
    request: StartRequest,
    capabilities: Option<Capabilities>,
    initialized: bool,
    configured: bool,
    threads: BTreeMap<i64, Thread>,
    breakpoints: BTreeMap<PathBuf, Vec<(u32, ReportedBreakpoint)>>,
    _incoming: Task<()>,
}

pub struct Session {
    status: Status,
    adapter_id: String,
    adapter: Option<Adapter>,
    connections: BTreeMap<ConnectionId, Connection>,
    next_connection: ConnectionId,
    last_stop: u64,
    breakpoints: FileBreakpoints,
    passing_stops: &'static [&'static str],
    /// アダプタが対応していないと、もう知らせた指定。
    unsupported: Vec<&'static str>,
}

impl EventEmitter<SessionEvent> for Session {}

impl Session {
    pub fn start(plan: Plan, breakpoints: FileBreakpoints, cx: &mut Context<Self>) -> Self {
        let Plan {
            adapter: source,
            adapter_id,
            request,
            arguments,
            passing_stops,
        } = plan;
        cx.spawn(async move |this, cx| {
            let (sender, incoming) = unbounded();
            let started = cx
                .background_spawn(async move { Adapter::open(&source, sender) })
                .await;
            this.update(cx, |this, cx| match started {
                // 起動を待つ間に止められた。
                Ok((adapter, _)) if this.status != Status::Starting => {
                    cx.background_spawn(async move { drop(adapter) }).detach();
                }
                Ok((adapter, client)) => {
                    this.adapter = Some(adapter);
                    this.add_connection(client, incoming, request, arguments, cx);
                }
                Err(error) => this.end(Some(error.to_string()), cx),
            })
            .ok();
        })
        .detach();
        Self {
            status: Status::Starting,
            adapter_id,
            adapter: None,
            connections: BTreeMap::new(),
            next_connection: 0,
            last_stop: 0,
            breakpoints,
            passing_stops,
            unsupported: Vec::new(),
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn threads(&self) -> impl Iterator<Item = (ThreadKey, &Thread)> {
        self.connections.iter().flat_map(|(connection, state)| {
            state.threads.iter().map(|(id, thread)| {
                let key = ThreadKey {
                    connection: *connection,
                    id: *id,
                };
                (key, thread)
            })
        })
    }

    fn thread_mut(&mut self, key: ThreadKey) -> Option<&mut Thread> {
        self.connections
            .get_mut(&key.connection)?
            .threads
            .get_mut(&key.id)
    }

    /// `key` のスレッドが止まっていれば、その止まり方。
    pub fn stop_of(&self, key: ThreadKey) -> Option<&Stop> {
        let connection = self.connections.get(&key.connection)?;
        connection.threads.get(&key.id)?.stop.as_ref()
    }

    fn stop_number(&self, key: ThreadKey) -> Option<u64> {
        Some(self.stop_of(key)?.number)
    }

    // 接続の開始

    fn add_connection(
        &mut self,
        client: Client,
        incoming: UnboundedReceiver<Incoming>,
        request: StartRequest,
        arguments: Value,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_connection;
        self.next_connection += 1;
        let client = Rc::new(client);
        let receiving = cx.spawn(async move |this, cx| receive(this, id, incoming, cx).await);
        self.connections.insert(
            id,
            Connection {
                client: client.clone(),
                request,
                capabilities: None,
                initialized: false,
                configured: false,
                threads: BTreeMap::new(),
                breakpoints: BTreeMap::new(),
                _incoming: receiving,
            },
        );
        let initialize = client.request(
            "initialize",
            &json!({
                "clientID": "taso-code",
                "clientName": "Taso Code",
                "adapterID": self.adapter_id,
                "pathFormat": "path",
                "linesStartAt1": true,
                "columnsStartAt1": true,
                "supportsVariableType": true,
                "supportsStartDebuggingRequest": true,
            }),
        );
        cx.spawn(async move |this, cx| {
            let started = async {
                let capabilities = initialize.await?;
                let capabilities = if capabilities.is_null() {
                    Capabilities::default()
                } else {
                    serde_json::from_value(capabilities)?
                };
                let start = client.request(request.command(), &arguments);
                this.update(cx, |this, cx| {
                    if let Some(connection) = this.connections.get_mut(&id) {
                        connection.capabilities = Some(capabilities);
                        this.configure_when_ready(id, cx);
                    }
                })?;
                start.await
            }
            .await;
            this.update(cx, |this, cx| match started {
                Ok(_) if this.status == Status::Starting => {
                    this.status = Status::Active;
                    cx.notify();
                }
                Err(error) if this.connections.contains_key(&id) => {
                    this.shut_down(Some(error.to_string()), cx);
                }
                Ok(_) | Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    /// できることが分かり、`initialized` も届いていれば、設定を送って動かす。
    fn configure_when_ready(&mut self, id: ConnectionId, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.get_mut(&id) else {
            return;
        };
        let Some(capabilities) = connection
            .capabilities
            .clone()
            .filter(|_| connection.initialized && !connection.configured)
        else {
            return;
        };
        connection.configured = true;
        let client = connection.client.clone();
        let paths: Vec<PathBuf> = self.breakpoints.keys().cloned().collect();
        let sent: Vec<Task<()>> = paths
            .iter()
            .map(|path| self.send_breakpoints(id, path, cx))
            .collect();
        let filters: Vec<&str> = capabilities
            .exception_breakpoint_filters
            .iter()
            .filter(|filter| filter.default)
            .map(|filter| &*filter.filter)
            .collect();
        let exceptions = (!capabilities.exception_breakpoint_filters.is_empty())
            .then(|| client.request("setExceptionBreakpoints", &json!({ "filters": filters })));
        cx.spawn(async move |this, cx| {
            join_all(sent).await;
            if let Some(exceptions) = exceptions {
                // 断られても、行のブレークポイントは使える。
                exceptions.await.ok();
            }
            if capabilities.supports_configuration_done_request
                && let Err(error) = client.request("configurationDone", &json!({})).await
            {
                this.update(cx, |this, cx| {
                    if this.connections.contains_key(&id) {
                        this.shut_down(Some(error.to_string()), cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    // ブレークポイント

    /// `path` のブレークポイントを置き換える。動いている間でも使える。
    pub fn set_breakpoints(
        &mut self,
        path: &Path,
        breakpoints: Vec<SourceBreakpoint>,
        cx: &mut Context<Self>,
    ) {
        if breakpoints.is_empty() {
            self.breakpoints.remove(path);
        } else {
            self.breakpoints.insert(path.to_path_buf(), breakpoints);
        }
        let configured: Vec<ConnectionId> = self
            .connections
            .iter()
            .filter(|(_, connection)| connection.configured)
            .map(|(id, _)| *id)
            .collect();
        for id in configured {
            self.send_breakpoints(id, path, cx).detach();
        }
    }

    fn send_breakpoints(
        &mut self,
        id: ConnectionId,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let breakpoints = self.breakpoints.get(path).cloned().unwrap_or_default();
        self.warn_unsupported(id, &breakpoints, cx);
        let Some(connection) = self.connections.get(&id) else {
            return Task::ready(());
        };
        let name = path.file_name().map(|name| name.to_string_lossy());
        let answer = connection.client.request(
            "setBreakpoints",
            &json!({
                "source": { "name": name, "path": path },
                "breakpoints": breakpoints,
            }),
        );
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let reported: Vec<ReportedBreakpoint> = match answer.await {
                Ok(mut body) => {
                    serde_json::from_value(body["breakpoints"].take()).unwrap_or_default()
                }
                Err(error) => {
                    let message = Some(error.to_string());
                    let refused = ReportedBreakpoint {
                        message,
                        ..Default::default()
                    };
                    vec![refused; breakpoints.len()]
                }
            };
            this.update(cx, |this, cx| {
                // 待つ間に置き直していれば、後の答えを使う。
                let current = this.breakpoints.get(&path).map_or(&[][..], Vec::as_slice);
                if current == breakpoints
                    && let Some(connection) = this.connections.get_mut(&id)
                {
                    let lines = breakpoints.iter().map(|breakpoint| breakpoint.line);
                    let reported = lines.zip(reported).collect();
                    connection.breakpoints.insert(path, reported);
                    cx.notify();
                }
            })
            .ok();
        })
    }

    /// 対応していない指定を、アダプタは黙って無視して毎回止まるので、出力で 1 度だけ知らせる。
    fn warn_unsupported(
        &mut self,
        id: ConnectionId,
        breakpoints: &[SourceBreakpoint],
        cx: &mut Context<Self>,
    ) {
        let connection = self.connections.get(&id);
        let Some(can) = connection.and_then(|connection| connection.capabilities.as_ref()) else {
            return;
        };
        let uses = |of: fn(&SourceBreakpoint) -> bool| breakpoints.iter().any(of);
        let kinds = [
            (
                "condition",
                tr!("条件", "Condition", "조건"),
                !can.supports_conditional_breakpoints && uses(|it| it.condition.is_some()),
            ),
            (
                "hit-condition",
                tr!("通った回数", "Hit count", "통과 횟수"),
                !can.supports_hit_conditional_breakpoints && uses(|it| it.hit_condition.is_some()),
            ),
            (
                "log-message",
                tr!("記録する文", "Log message", "기록할 메시지"),
                !can.supports_log_points && uses(|it| it.log_message.is_some()),
            ),
        ];
        for (key, kind, is_ignored) in kinds {
            if !is_ignored || self.unsupported.contains(&key) {
                continue;
            }
            self.unsupported.push(key);
            let text = tr_format!(
                "このデバッガーは、ブレークポイントの「{kind}」に対応していません。指定した行では毎回止まります。",
                "This debugger doesn't support “{kind}” on breakpoints. It pauses on those lines every time.",
                "이 디버거는 중단점의 ‘{kind}’을(를) 지원하지 않습니다. 지정한 줄에서 매번 멈춥니다."
            );
            cx.emit(SessionEvent::Output {
                category: "console".to_owned(),
                text: text + "\n",
            });
        }
    }

    /// `path` の `line` 行に置いたブレークポイントについての、アダプタの答え。使えると答えた
    /// 接続があれば、それを返す。
    pub fn reported_breakpoint(&self, path: &Path, line: u32) -> Option<&ReportedBreakpoint> {
        let reported = || {
            self.connections
                .values()
                .filter_map(|connection| connection.breakpoints.get(path))
                .flatten()
                .filter(move |(requested, _)| *requested == line)
                .map(|(_, reported)| reported)
        };
        reported()
            .find(|reported| reported.verified)
            .or_else(|| reported().next())
    }

    // 操作

    pub fn resume(&mut self, key: ThreadKey, cx: &mut Context<Self>) -> Task<Result<()>> {
        self.proceed(key, "continue", cx)
    }

    pub fn step(&mut self, key: ThreadKey, step: Step, cx: &mut Context<Self>) -> Task<Result<()>> {
        let command = match step {
            Step::Over => "next",
            Step::Into => "stepIn",
            Step::Out => "stepOut",
        };
        self.proceed(key, command, cx)
    }

    fn proceed(
        &mut self,
        key: ThreadKey,
        command: &str,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let Some(stop) = self.thread_mut(key).and_then(|thread| thread.stop.take()) else {
            return Task::ready(Ok(()));
        };
        let answer = self.connections[&key.connection]
            .client
            .request(command, &json!({ "threadId": key.id }));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            if answer.is_err() {
                // 断られたなら、止まったまま。
                this.update(cx, |this, cx| {
                    if let Some(thread) = this.thread_mut(key)
                        && thread.stop.is_none()
                    {
                        thread.stop = Some(stop);
                        cx.notify();
                    }
                })
                .ok();
            }
            answer.map(drop)
        })
    }

    /// 動いているスレッドを、いまの所で止めるよう頼む。`preferred` が動いていれば、それを選ぶ。
    pub fn pause(&self, preferred: Option<ThreadKey>, cx: &mut Context<Self>) -> Task<Result<()>> {
        let is_running = |key: &ThreadKey| self.stop_of(*key).is_none();
        let running = preferred
            .filter(is_running)
            .or_else(|| self.threads().map(|(key, _)| key).find(is_running));
        if let Some(key) = running {
            let answer = self.request(key.connection, "pause", &json!({ "threadId": key.id }));
            return cx.background_spawn(async move { answer.await.map(drop) });
        }
        if self.threads().next().is_some() {
            return Task::ready(Ok(()));
        }
        // スレッドの始まりを知らせないアダプタ（rdbg など）もあるので、尋ねる。プログラムを
        // 動かしているのは、子のセッションがあれば、そちら。
        let connections = self.connections.values().rev();
        let clients: Vec<_> = connections.map(|it| it.client.clone()).collect();
        cx.spawn(async move |_, _| {
            for client in clients {
                let mut body = client.request("threads", &json!({})).await?;
                let listed: Vec<ThreadInfo> =
                    serde_json::from_value(body["threads"].take()).unwrap_or_default();
                if let Some(thread) = listed.first() {
                    let arguments = json!({ "threadId": thread.id });
                    return client.request("pause", &arguments).await.map(drop);
                }
            }
            bail!(tr!(
                "一時停止できるスレッドが、まだありません",
                "There is no thread to pause yet",
                "일시 중지할 수 있는 스레드가 아직 없습니다"
            ))
        })
    }

    fn request(
        &self,
        id: ConnectionId,
        command: &str,
        arguments: &Value,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let answer = self
            .connections
            .get(&id)
            .map(|connection| connection.client.request(command, arguments));
        async move {
            match answer {
                Some(answer) => answer.await,
                None => Err(outdated()),
            }
        }
    }

    // 止まっている間だけ使えるもの

    /// 止まっているスレッドについて尋ね、`field` を取り出す。待つ間に動き出していれば失敗する。
    fn inspect<T: DeserializeOwned + 'static>(
        &self,
        key: ThreadKey,
        command: &str,
        arguments: &Value,
        field: Option<&'static str>,
        cx: &Context<Self>,
    ) -> Task<Result<T>> {
        let Some(number) = self.stop_number(key) else {
            return Task::ready(Err(outdated()));
        };
        let answer = self.request(key.connection, command, arguments);
        cx.spawn(async move |this, cx| {
            let mut body = answer.await?;
            if this.read_with(cx, |this, _| this.stop_number(key))? != Some(number) {
                return Err(outdated());
            }
            let value = match field {
                Some(field) => body[field].take(),
                None => body,
            };
            Ok(serde_json::from_value(value)?)
        })
    }

    pub fn frames(
        &self,
        key: ThreadKey,
        start: usize,
        count: usize,
        cx: &Context<Self>,
    ) -> Task<Result<Vec<Frame>>> {
        let arguments = json!({ "threadId": key.id, "startFrame": start, "levels": count });
        self.inspect(key, "stackTrace", &arguments, Some("stackFrames"), cx)
    }

    pub fn scopes(
        &self,
        key: ThreadKey,
        frame: i64,
        cx: &Context<Self>,
    ) -> Task<Result<Vec<Scope>>> {
        let arguments = json!({ "frameId": frame });
        self.inspect(key, "scopes", &arguments, Some("scopes"), cx)
    }

    pub fn variables(
        &self,
        key: ThreadKey,
        reference: i64,
        cx: &Context<Self>,
    ) -> Task<Result<Vec<Variable>>> {
        let arguments = json!({ "variablesReference": reference });
        self.inspect(key, "variables", &arguments, Some("variables"), cx)
    }

    /// `frame` で `expression` を評価する。`purpose` は `watch`・`repl`・`hover`。
    pub fn evaluate(
        &self,
        key: ThreadKey,
        frame: i64,
        expression: &str,
        purpose: &str,
        cx: &Context<Self>,
    ) -> Task<Result<Evaluated>> {
        let arguments = json!({ "expression": expression, "frameId": frame, "context": purpose });
        self.inspect(key, "evaluate", &arguments, None, cx)
    }

    // 届いたもの

    fn received(&mut self, id: ConnectionId, incoming: Incoming, cx: &mut Context<Self>) {
        match incoming {
            Incoming::Event { name, body } => self.event(id, &name, &body, cx),
            Incoming::Request(request) => self.asked(id, request, cx),
            Incoming::Closed => self.connection_ended(id, true, cx),
        }
    }

    fn event(&mut self, id: ConnectionId, name: &str, body: &Value, cx: &mut Context<Self>) {
        let Some(connection) = self.connections.get_mut(&id) else {
            return;
        };
        match name {
            "initialized" => {
                connection.initialized = true;
                self.configure_when_ready(id, cx);
            }
            "stopped" => self.stopped(id, body, cx),
            "continued" => {
                let all = body["allThreadsContinued"].as_bool() == Some(true);
                let one = body["threadId"].as_i64();
                for (thread_id, thread) in &mut connection.threads {
                    if all || one == Some(*thread_id) {
                        thread.stop = None;
                    }
                }
                cx.notify();
            }
            "thread" => {
                let Some(thread_id) = body["threadId"].as_i64() else {
                    return;
                };
                if body["reason"] == "exited" {
                    connection.threads.remove(&thread_id);
                } else {
                    connection
                        .threads
                        .entry(thread_id)
                        .or_insert_with(|| unnamed(thread_id));
                }
                cx.notify();
            }
            "breakpoint" => {
                let Ok(changed) =
                    serde_json::from_value::<ReportedBreakpoint>(body["breakpoint"].clone())
                else {
                    return;
                };
                for (_, reported) in connection.breakpoints.values_mut().flatten() {
                    if changed.id.is_some() && reported.id == changed.id {
                        *reported = changed.clone();
                    }
                }
                cx.notify();
            }
            "output" => {
                let category = body["category"].as_str().unwrap_or("console").to_owned();
                if category != "telemetry"
                    && let Some(text) = body["output"].as_str()
                {
                    let text = text.to_owned();
                    cx.emit(SessionEvent::Output { category, text });
                }
            }
            "terminated" => self.connection_ended(id, false, cx),
            _ => {}
        }
    }

    fn stopped(&mut self, id: ConnectionId, body: &Value, cx: &mut Context<Self>) {
        let reason = body["reason"].as_str().unwrap_or_default();
        if self.passing_stops.contains(&reason) {
            return;
        }
        let Some(connection) = self.connections.get_mut(&id) else {
            return;
        };
        self.last_stop += 1;
        // 使えるようになったことを知らせないアダプタもある（js-debug でつないだとき）。
        let hit = body["hitBreakpointIds"].as_array();
        let hit: Vec<i64> = hit
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        for (_, reported) in connection.breakpoints.values_mut().flatten() {
            if reported.id.is_some_and(|id| hit.contains(&id)) {
                reported.verified = true;
                reported.message = None;
            }
        }
        let text = |key: &str| body[key].as_str().map(str::to_owned);
        let stop = Stop {
            number: self.last_stop,
            reason: text("reason").unwrap_or_default(),
            text: text("text"),
        };
        let all = body["allThreadsStopped"].as_bool() == Some(true);
        let stopped = body["threadId"].as_i64();
        if let Some(thread_id) = stopped {
            connection
                .threads
                .entry(thread_id)
                .or_insert_with(|| unnamed(thread_id))
                .stop = Some(stop.clone());
        }
        let paused = Stop {
            reason: String::new(),
            text: None,
            ..stop
        };
        if all {
            for (thread_id, thread) in &mut connection.threads {
                if Some(*thread_id) != stopped {
                    thread.stop = Some(paused.clone());
                }
            }
        }
        // 名前と、まだ知らないスレッドを尋ねる。
        let listed = connection.client.request("threads", &json!({}));
        let number = self.last_stop;
        cx.spawn(async move |this, cx| {
            let Ok(mut body) = listed.await else {
                return;
            };
            let listed: Vec<ThreadInfo> =
                serde_json::from_value(body["threads"].take()).unwrap_or_default();
            this.update(cx, |this, cx| {
                // 待つ間に動き出していれば、知らないスレッドが止まっているとはいえない。
                let still = stopped.is_none_or(|thread| {
                    let key = ThreadKey {
                        connection: id,
                        id: thread,
                    };
                    this.stop_number(key) == Some(number)
                });
                let Some(connection) = this.connections.get_mut(&id) else {
                    return;
                };
                let first = listed.first().map(|info| info.id);
                for info in listed {
                    let thread = connection.threads.entry(info.id).or_insert_with(|| Thread {
                        name: String::new(),
                        stop: (all && still).then(|| paused.clone()),
                    });
                    thread.name = info.name;
                }
                // どのスレッドかを言わずに止まるアダプタでは、最初のものを見せる。
                if stopped.is_none()
                    && let Some(thread) = first
                {
                    cx.emit(SessionEvent::Stopped(ThreadKey {
                        connection: id,
                        id: thread,
                    }));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        if let Some(thread) = stopped {
            cx.emit(SessionEvent::Stopped(ThreadKey {
                connection: id,
                id: thread,
            }));
        }
        cx.notify();
    }

    /// アダプタからの要求に答える。
    fn asked(&mut self, id: ConnectionId, request: ReverseRequest, cx: &mut Context<Self>) {
        let Some(client) = self.connections.get(&id).map(|state| state.client.clone()) else {
            return;
        };
        if request.command != "startDebugging" {
            client.respond(
                &request,
                Err(format!("{} is not supported", request.command)),
            );
            return;
        }
        let start = match request.arguments["request"].as_str() {
            Some("attach") => StartRequest::Attach,
            _ => StartRequest::Launch,
        };
        let Some(endpoint) = self.adapter.as_ref().map(Adapter::endpoint) else {
            client.respond(&request, Err("the session is ending".into()));
            return;
        };
        cx.spawn(async move |this, cx| {
            let (sender, incoming) = unbounded();
            let connected = cx
                .background_spawn(async move { endpoint.connect(sender) })
                .await;
            this.update(cx, |this, cx| match connected {
                Ok(child) => {
                    client.respond(&request, Ok(Value::Null));
                    // 親が終わりかけていれば、子を始めない。
                    if matches!(this.status, Status::Starting | Status::Active) {
                        let arguments = request.arguments["configuration"].clone();
                        this.add_connection(child, incoming, start, arguments, cx);
                    }
                }
                Err(error) => client.respond(&request, Err(error.to_string())),
            })
            .ok();
        })
        .detach();
    }

    // 終わり

    /// 接続 `id` のデバッグが終わった。最初の接続なら、全体を終える。
    fn connection_ended(&mut self, id: ConnectionId, lost: bool, cx: &mut Context<Self>) {
        if id == 0 {
            // `terminated` より先に切れたなら、アダプタが落ちている。
            let reason = lost.then(|| {
                let output = self.adapter.as_ref().map(Adapter::output);
                output.filter(|text| !text.is_empty()).unwrap_or_else(|| {
                    tr!(
                        "デバッグアダプタが終了しました",
                        "The debug adapter exited",
                        "디버그 어댑터가 종료되었습니다"
                    )
                    .to_owned()
                })
            });
            self.shut_down(reason, cx);
        } else if let Some(connection) = self.connections.remove(&id) {
            if !lost {
                let farewell = connection.client.request("disconnect", &json!({}));
                cx.spawn(async move |_, _| {
                    // 送り終えるまで、接続を持つ。
                    let _connection = connection;
                    farewell.await.ok();
                })
                .detach();
            }
            cx.notify();
        }
    }

    /// 終える。起動したプログラムも止める。
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.shut_down(None, cx);
    }

    fn shut_down(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Stopping | Status::Ended(_)) {
            return;
        }
        self.status = Status::Stopping;
        cx.notify();
        let mut connections = std::mem::take(&mut self.connections);
        let Some(adapter) = self.adapter.take() else {
            self.end(reason, cx);
            return;
        };
        let hold = shutdown::of(cx).hold();
        cx.spawn(async move |this, cx| {
            let root = connections.remove(&0);
            let children: Vec<Connection> = connections.into_values().collect();
            if root
                .as_ref()
                .is_some_and(|root| root.request == StartRequest::Attach)
            {
                let all: Vec<&Connection> = children.iter().chain(&root).collect();
                release(&all, cx).await;
            }
            disconnect(&children, cx).await;
            disconnect(root.as_slice(), cx).await;
            drop((children, root));
            cx.background_spawn(async move {
                adapter.stop();
                drop(hold);
            })
            .await;
            this.update(cx, |this, cx| this.end(reason, cx)).ok();
        })
        .detach();
    }

    fn end(&mut self, reason: Option<String>, cx: &mut Context<Self>) {
        self.status = Status::Ended(reason);
        cx.emit(SessionEvent::Ended);
        cx.notify();
    }
}

fn unnamed(id: i64) -> Thread {
    Thread {
        name: id.to_string(),
        stop: None,
    }
}

/// 接続に届いたものを、順に `session` に渡す。
async fn receive(
    session: WeakEntity<Session>,
    id: ConnectionId,
    mut incoming: UnboundedReceiver<Incoming>,
    cx: &mut AsyncApp,
) {
    while let Some(message) = incoming.next().await {
        if session
            .update(cx, |session, cx| session.received(id, message, cx))
            .is_err()
        {
            break;
        }
    }
}

/// つないだだけのプログラムを、デバッガーがなくても動き続けるようにする。
///
/// 切断しただけでは、止まったままになるアダプタや、残ったブレークポイントで後から止まるアダプタが
/// ある（`--accept-multiclient` の Delve）。
async fn release(connections: &[&Connection], cx: &AsyncApp) {
    let cleared = connections.iter().flat_map(|connection| {
        let client = &connection.client;
        let lines = connection.breakpoints.keys().map(move |path| {
            let name = path.file_name().map(|name| name.to_string_lossy());
            let source = json!({ "name": name, "path": path });
            client.request(
                "setBreakpoints",
                &json!({ "source": source, "breakpoints": [] }),
            )
        });
        let has_filters = connection
            .capabilities
            .as_ref()
            .is_some_and(|it| !it.exception_breakpoint_filters.is_empty());
        let exceptions = has_filters
            .then(|| client.request("setExceptionBreakpoints", &json!({ "filters": [] })));
        lines.chain(exceptions).collect::<Vec<_>>()
    });
    wait_briefly(cleared, cx).await;
    let resumed = connections.iter().flat_map(|connection| {
        let threads = connection.threads.iter();
        threads
            .filter(|(_, thread)| thread.stop.is_some())
            .map(|(id, _)| {
                let arguments = json!({ "threadId": id });
                connection.client.request("continue", &arguments)
            })
    });
    wait_briefly(resumed, cx).await;
}

/// まとめて切断を頼み、答えを少しだけ待つ。
async fn disconnect(connections: &[Connection], cx: &AsyncApp) {
    let answers = connections.iter().map(|connection| {
        let terminate = connection.request == StartRequest::Launch;
        connection
            .client
            .request("disconnect", &json!({ "terminateDebuggee": terminate }))
    });
    wait_briefly(answers, cx).await;
}

/// 送った要求の答えを、少しだけ待つ。
async fn wait_briefly(
    answers: impl Iterator<Item = impl Future<Output = Result<Value>> + Send>,
    cx: &AsyncApp,
) {
    // 待つものがなくても、要求はここで送られる。
    let answers = join_all(answers);
    let timeout = cx.background_executor().timer(STOP_GRACE);
    match select(answers.boxed(), timeout.boxed()).await {
        Either::Left(_) | Either::Right(_) => {}
    }
}

fn outdated() -> anyhow::Error {
    anyhow!(tr!(
        "もう止まっていません",
        "The program is no longer paused",
        "더 이상 일시 중지 상태가 아닙니다"
    ))
}

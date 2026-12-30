//! デバッグアダプタとの 1 本の接続（DAP のメッセージの送受信）。
//!
//! プロセスは持たない。1 つのアダプタに複数の接続を張るもの（子のセッション）があるため。

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;

use anyhow::{Result, anyhow};
use futures::channel::{mpsc as async_mpsc, oneshot};
use serde_json::{Value, json};

use crate::localization::{tr, tr_format};
use crate::message_transport::{read_message, write_message};

/// アダプタから届いたもの。要求への応答は、[`Client::request`] の結果になる。
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Event {
        name: String,
        body: Value,
    },
    /// アダプタからの要求。必ず [`Client::respond`] で答える。
    Request(ReverseRequest),
    /// 接続が閉じた。この後は何も届かない。
    Closed,
}

#[derive(Debug, PartialEq)]
pub struct ReverseRequest {
    seq: i64,
    pub command: String,
    pub arguments: Value,
}

type Answer = oneshot::Sender<Result<Value>>;

#[derive(Default)]
struct State {
    last_seq: i64,
    /// 応答を待っている要求。接続が閉じたら `None` にし、以後の要求をすぐに失敗させる。
    pending: Option<HashMap<i64, Answer>>,
}

/// 接続。落とすと、書く側を閉じる。
pub struct Client {
    outgoing: mpsc::Sender<Vec<u8>>,
    state: Arc<Mutex<State>>,
}

impl Client {
    pub fn new(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        incoming: async_mpsc::UnboundedSender<Incoming>,
    ) -> Result<Self> {
        let (outgoing, bodies) = mpsc::channel::<Vec<u8>>();
        let state = Arc::new(Mutex::new(State {
            last_seq: 0,
            pending: Some(HashMap::new()),
        }));
        thread::Builder::new()
            .name("dap-writer".into())
            .spawn(move || {
                let mut writer = writer;
                for body in bodies {
                    if write_message(&mut writer, &body).is_err() {
                        break;
                    }
                }
            })?;
        thread::Builder::new().name("dap-reader".into()).spawn({
            let state = state.clone();
            move || {
                let mut reader = BufReader::new(reader);
                while let Ok(Some(body)) = read_message(&mut reader) {
                    if let Ok(message) = serde_json::from_slice(&body) {
                        dispatch(message, &state, &incoming);
                    }
                }
                let pending = lock(&state).pending.take();
                for answer in pending.into_iter().flatten().map(|(_, answer)| answer) {
                    answer.send(Err(closed())).ok();
                }
                incoming.unbounded_send(Incoming::Closed).ok();
            }
        })?;
        Ok(Self { outgoing, state })
    }

    /// 要求を送る。送るのは呼んだときで、返す Future を待たなくてもよい。
    pub fn request(
        &self,
        command: &str,
        arguments: &Value,
    ) -> impl Future<Output = Result<Value>> + use<> {
        let (sender, answer) = oneshot::channel();
        // 番号の順に送るよう、送り終えるまでロックを持つ。
        let mut state = lock(&self.state);
        let seq = state.next_seq();
        // 閉じていれば `sender` がここで落ち、待つ側は閉じたことを受け取る。
        if let Some(pending) = &mut state.pending {
            pending.insert(seq, sender);
            self.send(&json!({
                "seq": seq,
                "type": "request",
                "command": command,
                "arguments": arguments,
            }));
        }
        drop(state);
        async move { answer.await.unwrap_or_else(|_| Err(closed())) }
    }

    /// アダプタからの要求に答える。
    pub fn respond(&self, request: &ReverseRequest, result: Result<Value, String>) {
        let mut state = lock(&self.state);
        let mut response = json!({
            "seq": state.next_seq(),
            "type": "response",
            "request_seq": request.seq,
            "command": request.command,
            "success": result.is_ok(),
        });
        match result {
            Ok(body) => response["body"] = body,
            Err(message) => response["message"] = message.into(),
        }
        self.send(&response);
    }

    fn send(&self, message: &Value) {
        // 書く側が終わっていれば、読む側も閉じて `Closed` が届く。
        self.outgoing.send(message.to_string().into_bytes()).ok();
    }
}

impl State {
    fn next_seq(&mut self) -> i64 {
        self.last_seq += 1;
        self.last_seq
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn closed() -> anyhow::Error {
    anyhow!(tr!(
        "デバッグアダプタとの接続が閉じました",
        "The connection to the debug adapter was closed",
        "디버그 어댑터와의 연결이 닫혔습니다"
    ))
}

fn dispatch(
    mut message: Value,
    state: &Mutex<State>,
    incoming: &async_mpsc::UnboundedSender<Incoming>,
) {
    let text = |message: &Value, key: &str| message[key].as_str().unwrap_or_default().to_owned();
    match message["type"].as_str() {
        Some("event") => {
            let name = text(&message, "event");
            let body = message["body"].take();
            incoming.unbounded_send(Incoming::Event { name, body }).ok();
        }
        Some("request") => {
            let Some(seq) = message["seq"].as_i64() else {
                return;
            };
            let request = ReverseRequest {
                seq,
                command: text(&message, "command"),
                arguments: message["arguments"].take(),
            };
            incoming.unbounded_send(Incoming::Request(request)).ok();
        }
        Some("response") => {
            let answer = message["request_seq"]
                .as_i64()
                .and_then(|seq| lock(state).pending.as_mut()?.remove(&seq));
            if let Some(answer) = answer {
                let result = if message["success"].as_bool() == Some(true) {
                    Ok(message["body"].take())
                } else {
                    Err(anyhow!(failure(&message)))
                };
                answer.send(result).ok();
            }
        }
        _ => {}
    }
}

/// 失敗した応答の理由。詳しい文（`body.error`）があれば、それを使う。
fn failure(response: &Value) -> String {
    let error = &response["body"]["error"];
    if let Some(format) = error["format"].as_str().filter(|text| !text.is_empty()) {
        let mut text = format.to_owned();
        for (name, value) in error["variables"].as_object().into_iter().flatten() {
            if let Some(value) = value.as_str() {
                text = text.replace(&format!("{{{name}}}"), value);
            }
        }
        return text;
    }
    if let Some(message) = response["message"].as_str().filter(|text| !text.is_empty()) {
        return message.to_owned();
    }
    let command = response["command"].as_str().unwrap_or_default();
    tr_format!(
        "デバッグアダプタが {command} に失敗しました",
        "The debug adapter failed to run {command}",
        "디버그 어댑터가 {command}에 실패했습니다"
    )
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;

    use futures::StreamExt as _;
    use futures::executor::block_on;
    use serde_json::{Value, json};

    use super::{Client, Incoming, async_mpsc};
    use crate::message_transport::{read_message, write_message};

    /// アダプタの側。
    struct Peer(BufReader<UnixStream>);

    impl Peer {
        fn read(&mut self) -> Value {
            serde_json::from_slice(&read_message(&mut self.0).unwrap().unwrap()).unwrap()
        }

        fn write(&mut self, message: &Value) {
            write_message(self.0.get_mut(), message.to_string().as_bytes()).unwrap();
        }
    }

    fn connect() -> (Client, Peer, async_mpsc::UnboundedReceiver<Incoming>) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (sender, incoming) = async_mpsc::unbounded();
        let client = Client::new(ours.try_clone().unwrap(), ours, sender).unwrap();
        (client, Peer(BufReader::new(theirs)), incoming)
    }

    #[test]
    fn answers_reach_their_requests_in_any_order() {
        let (client, mut peer, _incoming) = connect();
        let launch = client.request("launch", &json!({"program": "a"}));
        let threads = client.request("threads", &json!({}));
        let (first, second) = (peer.read(), peer.read());
        assert_eq!(first["command"], "launch");
        assert_eq!(first["arguments"], json!({"program": "a"}));
        for (request, body) in [(&second, json!({"threads": []})), (&first, Value::Null)] {
            peer.write(&json!({
                "seq": 1, "type": "response", "request_seq": request["seq"],
                "command": request["command"], "success": true, "body": body,
            }));
        }
        assert_eq!(block_on(threads).unwrap(), json!({"threads": []}));
        assert_eq!(block_on(launch).unwrap(), Value::Null);
    }

    #[test]
    fn a_failure_is_explained_with_the_detailed_message() {
        let (client, mut peer, _incoming) = connect();
        let mut fail = |extra: Value| {
            let answer = client.request("launch", &json!({}));
            let mut response = json!({
                "seq": 1, "type": "response", "request_seq": peer.read()["seq"],
                "command": "launch", "success": false,
            });
            for (key, value) in extra.as_object().unwrap() {
                response[key] = value.clone();
            }
            peer.write(&response);
            block_on(answer).unwrap_err().to_string()
        };
        let error = json!({"id": 1, "format": "no {path}", "variables": {"path": "/a"}});
        assert_eq!(
            fail(json!({"message": "short", "body": {"error": error}})),
            "no /a"
        );
        assert_eq!(fail(json!({"message": "short"})), "short");
        assert!(fail(json!({})).contains("launch"));
    }

    #[test]
    fn events_and_requests_from_the_adapter_are_delivered_and_answered() {
        let (client, mut peer, mut incoming) = connect();
        peer.write(&json!({"seq": 1, "type": "event", "event": "initialized"}));
        peer.write(&json!({
            "seq": 7, "type": "request", "command": "startDebugging",
            "arguments": {"request": "launch"},
        }));
        assert_eq!(
            block_on(incoming.next()),
            Some(Incoming::Event {
                name: "initialized".into(),
                body: Value::Null
            })
        );
        let Some(Incoming::Request(request)) = block_on(incoming.next()) else {
            panic!("要求が届きません");
        };
        assert_eq!(request.arguments, json!({"request": "launch"}));
        client.respond(&request, Err("unsupported".into()));
        let response = peer.read();
        assert_eq!(response["request_seq"], 7);
        assert_eq!(response["success"], false);
        assert_eq!(response["message"], "unsupported");
    }

    #[test]
    fn closing_fails_waiting_and_later_requests() {
        let (client, peer, mut incoming) = connect();
        let waiting = client.request("threads", &json!({}));
        drop(peer);
        assert!(block_on(waiting).is_err());
        assert_eq!(block_on(incoming.next()), Some(Incoming::Closed));
        assert!(block_on(client.request("threads", &json!({}))).is_err());
    }
}

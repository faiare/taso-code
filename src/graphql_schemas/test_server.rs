//! テストの中だけの、127.0.0.1 の小さな HTTP サーバー。届いた要求を覚え、決めた応答を返す。

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::test_wait::TIMEOUT;

/// 返す応答。
#[derive(Clone)]
pub struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    pub fn new(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.to_owned(),
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// `name` という型を 1 つ持つ、イントロスペクションの結果。
    pub fn schema(name: &str) -> Self {
        let body = format!(
            r#"{{"data": {{"__schema": {{"types": [{{"kind": "OBJECT", "name": "{name}"}}]}}}}}}"#
        );
        Self::new(200, &body)
    }
}

/// 届いた要求。
#[derive(Clone, Debug)]
pub struct Received {
    pub method: String,
    /// パスとクエリ。
    pub target: String,
    headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Received {
    /// `name` のヘッダーの値。大文字と小文字は区別しない。
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(own, _)| own.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Default)]
struct State {
    /// 受け付けた接続の、相手のアドレス。
    accepted: Vec<SocketAddr>,
    /// 数え終わりを確かめるために、自分で張った接続。
    probes: Vec<SocketAddr>,
    requests: Vec<Received>,
}

pub struct TestServer {
    address: SocketAddr,
    reply: Arc<Mutex<Reply>>,
    state: Arc<Mutex<State>>,
    stopped: Arc<AtomicBool>,
}

impl TestServer {
    pub fn start(reply: Reply) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).expect("nonblocking");
        let address = listener.local_addr().expect("address");
        let reply = Arc::new(Mutex::new(reply));
        let state = Arc::new(Mutex::new(State::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let shared = (reply.clone(), state.clone(), stopped.clone());
        std::thread::spawn(move || {
            let (reply, state, stopped) = shared;
            while !stopped.load(Ordering::Relaxed) {
                let Ok((stream, peer)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                };
                state.lock().unwrap().accepted.push(peer);
                let (reply, state) = (reply.clone(), state.clone());
                std::thread::spawn(move || serve(stream, &reply, &state));
            }
        });
        Self {
            address,
            reply,
            state,
            stopped,
        }
    }

    /// `path`（`/` で始まる）の URL。
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn set_reply(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    /// ここまでに来た接続の数。
    pub fn connections(&self) -> usize {
        // 接続は来た順に受け付けるので、自分の接続を受け付けたら、前のものは数え終わっている。
        let probe = TcpStream::connect(self.address).expect("connect");
        let own = probe.local_addr().expect("address");
        self.state.lock().unwrap().probes.push(own);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let state = self.state.lock().unwrap();
            if state.accepted.contains(&own) {
                let others = state.accepted.iter();
                return others.filter(|peer| !state.probes.contains(peer)).count();
            }
            drop(state);
            assert!(Instant::now() < deadline, "the connection is not accepted");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// ここまでに届いた要求。
    pub fn requests(&self) -> Vec<Received> {
        self.state.lock().unwrap().requests.clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

/// 1 つの要求を読んで、応答する。
fn serve(mut stream: TcpStream, reply: &Mutex<Reply>, state: &Mutex<State>) {
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(TIMEOUT)).ok();
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    let head = loop {
        if let Some(end) = received.windows(4).position(|it| it == b"\r\n\r\n") {
            break end;
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => received.extend_from_slice(&buffer[..read]),
        }
    };
    let text = String::from_utf8_lossy(&received[..head]).into_owned();
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let method = first.next().unwrap_or_default().to_owned();
    let target = first.next().unwrap_or_default().to_owned();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_owned(), value.trim().to_owned()))
        .collect();
    let mut request = Received {
        method,
        target,
        headers,
        body: received.split_off(head + 4),
    };
    let length = request
        .header("content-length")
        .and_then(|length| length.parse().ok())
        .unwrap_or(0);
    if request.header("expect").is_some() {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok();
    }
    while request.body.len() < length {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => request.body.extend_from_slice(&buffer[..read]),
        }
    }
    state.lock().unwrap().requests.push(request);
    let reply = reply.lock().unwrap().clone();
    let mut response = format!(
        "HTTP/1.1 {} Test\r\nContent-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reply.body.len()
    );
    for (name, value) in &reply.headers {
        let _ = write!(response, "{name}: {value}\r\n");
    }
    response.push_str("\r\n");
    response.push_str(&reply.body);
    stream.write_all(response.as_bytes()).ok();
}

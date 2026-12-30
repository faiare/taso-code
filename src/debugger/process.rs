//! デバッグアダプタのプロセスの起動と停止。
//!
//! 起動と接続は待つので、バックグラウンドで呼ぶ。

use std::io::{BufRead as _, BufReader, Read};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use futures::channel::mpsc::UnboundedSender;

use super::client::{Client, Incoming};
use crate::child_process::ProcessGroup;
use crate::localization::{tr, tr_format};
use crate::shutdown::{POLL, STOP_GRACE};

/// 待ち受けを始めるまで待つ時間。
const READY_TIMEOUT: Duration = Duration::from_secs(20);

/// 理由の表示のために残す、アダプタの出力の大きさ。
const OUTPUT_TAIL: usize = 4096;

/// アダプタとの話し方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// 標準入出力。
    Stdio,
    /// アダプタが自分で選んだポートで待ち受け、`127.0.0.1:<ポート>` を出力に書く。
    Tcp,
}

/// アダプタの起動のしかた。
#[derive(Clone, Debug)]
pub struct AdapterCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub directory: PathBuf,
    /// `PATH` にする場所。
    pub search_path: Vec<PathBuf>,
    pub transport: Transport,
}

/// 話す相手のアダプタ。
#[derive(Clone, Debug)]
pub enum AdapterSource {
    Start(AdapterCommand),
    /// もう動いていて、このマシンのポートで待ち受けているもの。終えても止めない。
    #[cfg_attr(not(test), expect(dead_code, reason = "使う言語を足すときに外す"))]
    Running {
        port: u16,
    },
}

type Tail = Arc<Mutex<String>>;

/// 話しているアダプタ。落とすと、起動したものごとすぐに止める。
pub struct Adapter {
    /// 起動したもの。動いていたアダプタにつないだなら `None`。
    group: Option<ProcessGroup>,
    address: Option<SocketAddr>,
    output: Tail,
}

/// 接続を足せる場所。アダプタを持たずに、別のスレッドから使える。
#[derive(Clone, Copy, Debug)]
pub struct Endpoint(Option<SocketAddr>);

impl Endpoint {
    pub fn connect(self, incoming: UnboundedSender<Incoming>) -> Result<Client> {
        let address = self.0.context(tr!(
            "このデバッグアダプタには、接続を足せません",
            "This debug adapter doesn't accept additional connections",
            "이 디버그 어댑터에는 연결을 추가할 수 없습니다"
        ))?;
        let stream = TcpStream::connect(address)?;
        // 小さいメッセージの往復が多いので、まとめて送るのを待たせない。
        stream.set_nodelay(true)?;
        Client::new(stream.try_clone()?, stream, incoming)
    }
}

impl Adapter {
    /// 要れば起動して、最初の接続を張る。
    pub fn open(
        source: &AdapterSource,
        incoming: UnboundedSender<Incoming>,
    ) -> Result<(Self, Client)> {
        match source {
            AdapterSource::Start(command) => Self::start(command, incoming),
            AdapterSource::Running { port } => Self::connect(*port, incoming),
        }
    }

    fn connect(port: u16, incoming: UnboundedSender<Incoming>) -> Result<(Self, Client)> {
        let adapter = Self {
            group: None,
            address: Some(SocketAddr::from(([127, 0, 0, 1], port))),
            output: Tail::default(),
        };
        let client = adapter.endpoint().connect(incoming).map_err(|error| {
            anyhow!(tr_format!(
                "ポート {port} につなげません。デバッガーが待ち受けているか確かめてください: {error}",
                "Couldn't connect to port {port}. Check that a debugger is listening there: {error}",
                "포트 {port}에 연결할 수 없습니다. 디버거가 대기 중인지 확인하세요: {error}"
            ))
        })?;
        Ok((adapter, client))
    }

    fn start(
        command: &AdapterCommand,
        incoming: UnboundedSender<Incoming>,
    ) -> Result<(Self, Client)> {
        let mut group = ProcessGroup::new()?;
        let child = group
            .spawn(
                Command::new(&command.program)
                    .args(&command.args)
                    .env("PATH", std::env::join_paths(&command.search_path)?)
                    .current_dir(&command.directory)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped()),
            )
            .map_err(|error| {
                let program = command.program.display();
                anyhow!(tr_format!(
                    "{program} を起動できません: {error}",
                    "Couldn't start {program}: {error}",
                    "{program}을(를) 시작할 수 없습니다: {error}"
                ))
            })?;
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let output = Tail::default();
        match command.transport {
            Transport::Stdio => {
                follow(stderr, output.clone(), None)?;
                let client = Client::new(stdout, stdin, incoming)?;
                let adapter = Self {
                    group: Some(group),
                    address: None,
                    output,
                };
                Ok((adapter, client))
            }
            Transport::Tcp => {
                let (found, address) = mpsc::channel();
                follow(stdout, output.clone(), Some(found.clone()))?;
                follow(stderr, output.clone(), Some(found))?;
                // 出力が両方とも閉じれば、時間を待たずに失敗する。
                let address = address.recv_timeout(READY_TIMEOUT).map_err(|_| {
                    let output = tail(&output);
                    anyhow!(tr_format!(
                        "デバッグアダプタが待ち受けを始めませんでした: {output}",
                        "The debug adapter didn't start listening: {output}",
                        "디버그 어댑터가 수신 대기를 시작하지 않았습니다: {output}"
                    ))
                })?;
                let adapter = Self {
                    group: Some(group),
                    address: Some(address),
                    output,
                };
                let client = adapter.endpoint().connect(incoming)?;
                Ok((adapter, client))
            }
        }
    }

    /// 子のセッションのための接続を張る先。
    pub fn endpoint(&self) -> Endpoint {
        Endpoint(self.address)
    }

    /// アダプタが書いた出力の、最後の部分。
    pub fn output(&self) -> String {
        tail(&self.output)
    }

    /// 切断した後に、自分で終わるのを少し待ってから止める。
    pub fn stop(mut self) {
        // 待ち受けるものは、切断しても次の接続を待ち続ける。
        if self.address.is_none()
            && let Some(group) = &mut self.group
        {
            let deadline = Instant::now() + STOP_GRACE;
            while Instant::now() < deadline && matches!(group.try_wait(), Ok(None)) {
                thread::sleep(POLL);
            }
        }
    }
}

fn tail(output: &Tail) -> String {
    let output = output.lock().unwrap_or_else(PoisonError::into_inner);
    output.trim().to_owned()
}

/// 出力を最後まで読み、終わりの部分を `tail` に残す。待ち受けている場所が書かれたら `found` に送る。
fn follow(
    output: impl Read + Send + 'static,
    tail: Tail,
    found: Option<mpsc::Sender<SocketAddr>>,
) -> Result<()> {
    thread::Builder::new()
        .name("dap-output".into())
        .spawn(move || {
            let mut output = BufReader::new(output);
            let mut found = found;
            let mut line = Vec::new();
            loop {
                line.clear();
                // 改行のない出力でためこまないよう、1 度に読む量を限る。
                let read = output
                    .by_ref()
                    .take(OUTPUT_TAIL as u64)
                    .read_until(b'\n', &mut line);
                if !matches!(read, Ok(1..)) {
                    break;
                }
                let text = String::from_utf8_lossy(&line);
                if let Some(address) = listening_address(&text)
                    && let Some(found) = found.take()
                {
                    found.send(address).ok();
                }
                let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
                tail.push_str(&text);
                if tail.len() > OUTPUT_TAIL {
                    let cut = tail.ceil_char_boundary(tail.len() - OUTPUT_TAIL);
                    tail.drain(..cut);
                }
            }
        })?;
    Ok(())
}

/// 行の中の `127.0.0.1:<ポート>`。
fn listening_address(line: &str) -> Option<SocketAddr> {
    let start = line.find("127.0.0.1:")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | ':'))
        .unwrap_or(rest.len());
    rest[..end].trim_end_matches(['.', ':']).parse().ok()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Instant;

    use futures::channel::mpsc::unbounded;
    use futures::executor::block_on;
    use serde_json::json;

    use super::{
        Adapter, AdapterCommand, AdapterSource, READY_TIMEOUT, Transport, listening_address,
    };

    fn shell(script: &str, transport: Transport) -> AdapterCommand {
        AdapterCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            directory: std::env::temp_dir(),
            search_path: vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")],
            transport,
        }
    }

    #[test]
    fn finds_the_address_adapters_print() {
        for line in [
            "Debug server listening at 127.0.0.1:8123\n",
            "DAP server listening at: 127.0.0.1:8123\n",
            "DEBUGGER: Debugger can attach via TCP/IP (127.0.0.1:8123)\n",
            "listening on 127.0.0.1:8123.",
        ] {
            assert_eq!(listening_address(line).unwrap().port(), 8123, "{line}");
        }
        assert_eq!(listening_address("starting on 127.0.0.1"), None);
    }

    #[test]
    fn talks_over_the_standard_streams() {
        let script = r#"
            read -r header; read -r blank
            body='{"seq":1,"type":"response","request_seq":1,"command":"initialize","success":true,"body":{"a":1}}'
            printf 'Content-Length: %d\r\n\r\n%s' "${#body}" "$body"
            cat > /dev/null
        "#;
        let (sender, _incoming) = unbounded();
        let (adapter, client) = Adapter::start(&shell(script, Transport::Stdio), sender).unwrap();
        let answer = block_on(client.request("initialize", &json!({}))).unwrap();
        assert_eq!(answer, json!({"a": 1}));
        drop(client);
        adapter.stop();
    }

    #[test]
    fn a_port_nobody_listens_on_is_named() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let (sender, _incoming) = unbounded();
        let error = Adapter::open(&AdapterSource::Running { port }, sender)
            .err()
            .unwrap();
        assert!(error.to_string().contains(&port.to_string()), "{error}");
    }

    #[test]
    fn an_adapter_that_ends_before_listening_reports_its_output() {
        let started = Instant::now();
        let (sender, _incoming) = unbounded();
        let command = shell("echo 'no such option' >&2; exit 1", Transport::Tcp);
        let error = Adapter::start(&command, sender).err().unwrap();
        assert!(error.to_string().contains("no such option"), "{error}");
        assert!(started.elapsed() < READY_TIMEOUT);
    }
}

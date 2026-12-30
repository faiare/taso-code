//! 本物のアダプタを通す、どの言語にも同じことを確かめるテスト。
//!
//! 道具は `TASO_DEBUG_TOOLS`（なければ `~/.cache/taso-debug-tools`）から探す。
//! `cargo test debugger::session_tests -- --ignored` で実行する。

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use gpui_kit::{AppContext as _, Context, Entity, Task, TestAppContext};

use super::adapters::{self, Setup};
use super::protocol::SourceBreakpoint;
use super::session::{Plan, Session, SessionEvent, Status, Step, ThreadKey};
use crate::test_wait::wait_until;

fn tools() -> PathBuf {
    std::env::var_os("TASO_DEBUG_TOOLS").map_or_else(
        || {
            crate::app_data::home_dir()
                .unwrap()
                .join(".cache/taso-debug-tools")
        },
        PathBuf::from,
    )
}

fn search_path() -> Vec<PathBuf> {
    crate::lsp::servers::search_path(
        std::env::var_os("PATH").as_deref(),
        crate::app_data::home_dir().as_deref(),
    )
}

/// 3 行目で足し、4 行目で返すプログラム。
struct Case {
    plan: Plan,
    source: PathBuf,
    /// 止まった所で見える名前と値（足す前の引数）。
    argument: (&'static str, &'static str),
    /// 足した後の名前と値。
    sum: (&'static str, &'static str),
    /// アダプタを始めてから動かすもの。
    after_start: Option<Command>,
}

struct Running {
    session: Entity<Session>,
    stops: Rc<RefCell<Vec<ThreadKey>>>,
}

impl Running {
    fn ask<T: 'static>(
        &self,
        cx: &mut TestAppContext,
        ask: impl FnOnce(&mut Session, &mut Context<Session>) -> Task<anyhow::Result<T>>,
    ) -> T {
        let answer = Rc::new(RefCell::new(None));
        cx.update(|cx| {
            let task = self.session.update(cx, ask);
            let answer = answer.clone();
            cx.spawn(async move |_| *answer.borrow_mut() = Some(task.await))
                .detach();
        });
        wait_until(cx, |_| answer.borrow().is_some());
        answer.take().unwrap().unwrap()
    }

    fn wait_stop(&self, cx: &mut TestAppContext, count: usize) -> ThreadKey {
        wait_until(cx, |cx| {
            let status = self
                .session
                .read_with(cx, |session, _| session.status().clone());
            assert!(!matches!(status, Status::Ended(_)), "{status:?}");
            self.stops.borrow().len() >= count
        });
        self.stops.borrow()[count - 1]
    }

    /// 止まっている行と、最初のまとまりの変数。
    fn look(&self, cx: &mut TestAppContext, key: ThreadKey) -> (u32, Vec<(String, String)>) {
        let frames = self.ask(cx, |session, cx| session.frames(key, 0, 5, cx));
        let frame = &frames[0];
        let id = frame.id;
        let scopes = self.ask(cx, |session, cx| session.scopes(key, id, cx));
        let reference = scopes[0].variables_reference;
        let variables = self.ask(cx, |session, cx| session.variables(key, reference, cx));
        let variables = variables.into_iter().map(|item| (item.name, item.value));
        (frame.line, variables.collect())
    }
}

fn has(variables: &[(String, String)], (name, value): (&str, &str)) -> bool {
    variables.iter().any(|(n, v)| n == name && v == value)
}

/// `marker` をコマンドラインに含むプロセス。
fn processes(marker: &str) -> Vec<String> {
    let output = Command::new("ps")
        .args(["-axo", "pid,command"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains(marker) && !line.contains("<defunct>"))
        .map(str::to_owned)
        .collect()
}

/// 止まる・変数を読む・進む・終わる・プロセスが残らないことを確かめる。
fn conforms(cx: &mut TestAppContext, mut case: Case) {
    cx.executor().allow_parking();
    let breakpoint = SourceBreakpoint {
        line: 3,
        ..Default::default()
    };
    let breakpoints = [(case.source.clone(), vec![breakpoint])].into();
    let session = cx.update(|cx| cx.new(|cx| Session::start(case.plan, breakpoints, cx)));
    let stops = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let stops = stops.clone();
        cx.subscribe(&session, move |_, event: &SessionEvent, _| {
            if let SessionEvent::Stopped(key) = event {
                stops.borrow_mut().push(*key);
            }
        })
        .detach();
    });
    let running = Running { session, stops };
    let mut started = case.after_start.as_mut().map(|command| {
        wait_until(cx, |cx| {
            running
                .session
                .read_with(cx, |session, _| *session.status() == Status::Active)
        });
        command.spawn().unwrap()
    });

    let key = running.wait_stop(cx, 1);
    let (line, variables) = running.look(cx, key);
    assert_eq!(line, 3);
    assert!(has(&variables, case.argument), "{variables:?}");
    wait_until(cx, |cx| {
        running.session.read_with(cx, |session, _| {
            session
                .reported_breakpoint(&case.source, 3)
                .is_some_and(|reported| reported.verified)
        })
    });

    running.ask(cx, |session, cx| session.step(key, Step::Over, cx));
    let key = running.wait_stop(cx, 2);
    let (line, variables) = running.look(cx, key);
    assert_eq!(line, 4);
    assert!(has(&variables, case.sum), "{variables:?}");

    // 止めたまま終えても、起動したものを残さない。
    let marker = case.source.parent().unwrap().to_str().unwrap().to_owned();
    cx.update(|cx| running.session.update(cx, Session::stop));
    wait_until(cx, |cx| {
        running
            .session
            .read_with(cx, |session, _| *session.status() == Status::Ended(None))
    });
    if let Some(started) = &mut started {
        started.wait().unwrap();
    }
    wait_until(cx, |_| processes(&marker).is_empty());
}

fn project(name: &str, text: &str) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().canonicalize().unwrap().join(name);
    fs::write(&source, text).unwrap();
    (temp, source)
}

/// `language` の構成に `values` を入れて始める。ダウンロードするものは、`tools` の `installed` を使う。
fn plan(language: &str, source: &Path, installed: Option<&str>, values: &[(&str, &str)]) -> Plan {
    let setup = Setup {
        directory: source.parent().unwrap().to_path_buf(),
        environment: vec![("TASO_TEST".into(), "1".into())],
        values: values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        search_path: search_path(),
        installed: installed.map(|dir| tools().join(dir)),
    };
    let language = adapters::language(language).unwrap();
    assert_eq!(language.artifact().is_some(), installed.is_some());
    if let (Some(artifact), Some(dir)) = (language.artifact(), &setup.installed) {
        assert!(dir.join(artifact.marker).is_file(), "{}", artifact.marker);
    }
    language.prepare(&setup).unwrap()
}

#[gpui_kit::test]
#[ignore = "Cargo と Xcode の lldb-dap を使う"]
fn rust(cx: &mut TestAppContext) {
    let (temp, source) = project(
        "main.rs",
        r#"#[inline(never)]
fn add(a: i32, b: i32) -> i32 {
    let sum = a + b;
    std::hint::black_box(sum)
}
fn main() {
    println!("{}", add(1, 2));
}
"#,
    );
    let manifest = r#"[package]
name = "sample"
version = "0.1.0"
edition = "2024"
[[bin]]
name = "sample"
path = "main.rs"
[workspace]
"#;
    fs::write(temp.path().join("Cargo.toml"), manifest).unwrap();
    let case = Case {
        plan: plan("rust", &source, None, &[]),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

const JAVASCRIPT: &str = "
function add(a, b) {
  const sum = a + b;
  return sum;
}
console.log(add(1, 2));
";
const JS_DEBUG: Option<&str> = Some("js-debug/files");

#[gpui_kit::test]
#[ignore = "js-debug と Node.js を使う"]
fn node_file(cx: &mut TestAppContext) {
    let typed = JAVASCRIPT.replace("(a, b)", "(a: number, b: number)");
    let (_temp, source) = project("main.ts", &typed);
    let case = Case {
        plan: plan("node", &source, JS_DEBUG, &[("program", "main.ts")]),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

#[gpui_kit::test]
#[ignore = "js-debug と Node.js を使う"]
fn node_command(cx: &mut TestAppContext) {
    let (temp, source) = project("main.js", JAVASCRIPT);
    let manifest = r#"{"scripts": {"dev": "node ./main.js"}}"#;
    fs::write(temp.path().join("package.json"), manifest).unwrap();
    let values = [("mode", "command"), ("command", "npm run dev")];
    let case = Case {
        plan: plan("node", &source, JS_DEBUG, &values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

const PHP: &str = r"<?php
function add(int $a, int $b): int {
    $sum = $a + $b;
    return $sum;
}
echo add(1, 2);
";
const PHP_DEBUG: Option<&str> = Some("php-debug/files");

/// Xdebug を入れた PHP のコマンド。
fn php_command() -> Vec<String> {
    let php = std::env::var("TASO_DEBUG_PHP")
        .unwrap_or_else(|_| "/opt/homebrew/opt/php@8.5/bin/php".into());
    let xdebug = tools().join("xdebug/php85/xdebug-3.5.3/modules/xdebug.so");
    let extension = format!("-dzend_extension={}", xdebug.display());
    vec![php, "-n".into(), extension]
}

#[gpui_kit::test]
#[ignore = "php-debug・Xdebug・PHP・Node.js を使う"]
fn php_script(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.php", PHP);
    let command = php_command().join(" ");
    let values = [
        ("mode", "script"),
        ("program", "main.php"),
        ("php", &command),
    ];
    let case = Case {
        plan: plan("php", &source, PHP_DEBUG, &values),
        source,
        argument: ("$a", "1"),
        sum: ("$sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

/// コンテナの中のように、PHP から見たパスが違うプロジェクトにつなぐ。
#[gpui_kit::test]
#[ignore = "php-debug・Xdebug・PHP・Node.js を使う"]
fn php_listening_with_mapped_paths(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.php", PHP);
    let (_remote, remote) = project("main.php", PHP);
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port()
        .to_string();
    let mapping = format!("{}=.", remote.parent().unwrap().display());
    let values = [("port", &*port), ("mappings", &*mapping)];
    let words = php_command();
    let mut command = Command::new(&words[0]);
    command
        .args(&words[1..])
        .args(["-dxdebug.mode=debug", "-dxdebug.start_with_request=yes"])
        .arg(format!("-dxdebug.client_port={port}"))
        .arg(&remote);
    let case = Case {
        plan: plan("php", &source, PHP_DEBUG, &values),
        source,
        argument: ("$a", "1"),
        sum: ("$sum", "3"),
        after_start: Some(command),
    };
    conforms(cx, case);
}

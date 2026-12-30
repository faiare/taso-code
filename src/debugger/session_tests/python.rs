use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gpui_kit::{AppContext as _, TestAppContext};

use super::{Case, conforms, plan, project, search_path, tools};
use crate::child_process::tests::{wait_for, wait_for_pids, wait_until_gone};
use crate::debugger::session::{Session, Status};
use crate::lsp::servers::find_executable;
use crate::test_wait::wait_until;

const PYTHON: &str = "
def add(a, b):
    sum = a + b
    return sum
print(add(1, 2))
";
const DEBUGPY: Option<&str> = Some("debugpy-pure/files");

/// debugpy の動く Python。
fn interpreter() -> PathBuf {
    std::env::var_os("TASO_DEBUG_PYTHON").map_or_else(
        || {
            // PATH の `python3` は、Xcode の古いものかもしれない。
            ["python3.15", "python3.14", "python3.13", "python3"]
                .iter()
                .find_map(|name| find_executable(name, &search_path()))
                .unwrap()
        },
        PathBuf::from,
    )
}

fn case(source: PathBuf, values: &[(&str, &str)]) -> Case {
    Case {
        plan: plan("python", &source, DEBUGPY, values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    }
}

#[gpui_kit::test]
#[ignore = "debugpy と Python を使う"]
fn file(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.py", PYTHON);
    let python = interpreter();
    let values = [("program", "main.py"), ("python", python.to_str().unwrap())];
    conforms(cx, case(source, &values));
}

/// プロジェクトの仮想環境で、モジュールを動かす。
#[gpui_kit::test]
#[ignore = "debugpy と Python を使う"]
fn module_in_a_virtual_environment(cx: &mut TestAppContext) {
    let checked = "import sys\ndef add(a, b):\n    sum = a + b\n    return sum\n\
        assert sys.prefix.endswith('.venv') and sys.argv[1:] == ['x y']\nadd(1, 2)\n";
    let (temp, source) = project("tool.py", checked);
    let made = Command::new(interpreter())
        .args(["-m", "venv", "--without-pip"])
        .arg(temp.path().join(".venv"))
        .status()
        .unwrap();
    assert!(made.success());
    let values = [("mode", "module"), ("module", "tool 'x y'")];
    conforms(cx, case(source, &values));
}

/// `debugpy --listen` で動かしたプログラム。空いているポートで待つ。
fn listening(program: &Path) -> (std::process::Child, String) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .unwrap()
        .port()
        .to_string();
    let child = Command::new(interpreter())
        .args(["-X", "frozen_modules=off"])
        .arg(tools().join("debugpy-pure/files/debugpy"))
        .args(["--listen", &port, "--wait-for-client"])
        .arg(program)
        .spawn()
        .unwrap();
    // 接続を試すと、次の接続に答えなくなるので、待ち受けているかは `lsof` で見る。
    wait_for("待ち受け", || {
        let listed = Command::new("/usr/sbin/lsof")
            .args(["-nP", "-sTCP:LISTEN", "-t"])
            .arg(format!("-iTCP:{port}"))
            .output()
            .unwrap();
        (!listed.stdout.is_empty()).then_some(())
    });
    (child, port)
}

/// コンテナの中のように、Python から見たパスが違うプロジェクトにつなぐ。終えても、つないだ先は動き続ける。
#[gpui_kit::test]
#[ignore = "debugpy と Python を使う"]
fn attaching_with_mapped_paths(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.py", PYTHON);
    let (_remote, remote) = project("main.py", PYTHON);
    let (mut target, port) = listening(&remote);
    let mapping = format!("{}=.", remote.parent().unwrap().display());
    let values = [
        ("mode", "attach"),
        ("port", &*port),
        ("mappings", &*mapping),
    ];
    conforms(cx, case(source, &values));
    assert!(target.wait().unwrap().success());
}

/// 自動で読み直すサーバーのように、つないだ先の子プロセスで動くプログラムも止められる。
#[gpui_kit::test]
#[ignore = "debugpy と Python を使う"]
fn attaching_follows_child_processes(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.py", PYTHON);
    let (_parent, parent) = project(
        "parent.py",
        &format!(
            "import subprocess, sys\nsubprocess.run([sys.executable, {:?}], check=True)\n",
            source.to_str().unwrap()
        ),
    );
    let (mut target, port) = listening(&parent);
    conforms(cx, case(source, &[("mode", "attach"), ("port", &*port)]));
    assert!(target.wait().unwrap().success());
}

#[gpui_kit::test]
#[ignore = "本物のアダプタのテストと一緒に流す"]
fn attaching_to_nothing_is_explained(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_temp, source) = project("main.py", PYTHON);
    let values = [("mode", "attach"), ("port", "1")];
    let plan = plan("python", &source, None, &values);
    let session = cx.update(|cx| cx.new(|cx| Session::start(plan, [].into(), cx)));
    wait_until(cx, |cx| {
        session.read_with(cx, |session, _| {
            matches!(session.status(), Status::Ended(_))
        })
    });
    session.read_with(cx, |session, _| {
        let Status::Ended(Some(reason)) = session.status() else {
            panic!("{:?}", session.status());
        };
        assert!(reason.contains("ポート 1 につなげません"), "{reason}");
    });
}

/// アプリが落ちたときのように、切断せずにアダプタだけが止まっても、プログラムとその子を残さない。
#[gpui_kit::test]
#[ignore = "debugpy と Python を使う"]
fn nothing_is_left_when_the_adapter_is_killed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (temp, source) = project(
        "main.py",
        "import os, subprocess, time
child = subprocess.Popen(['/bin/sleep', '60'])
with open('pids.new', 'w') as file:
    print(os.getpid(), child.pid, file=file)
os.rename('pids.new', 'pids')
time.sleep(60)
",
    );
    let python = interpreter();
    let values = [("program", "main.py"), ("python", python.to_str().unwrap())];
    let plan = plan("python", &source, DEBUGPY, &values);
    let session = cx.update(|cx| cx.new(|cx| Session::start(plan, [].into(), cx)));
    let pids = temp.path().join("pids");
    wait_until(cx, |_| fs::exists(&pids).unwrap());
    let pids = wait_for_pids(&pids);
    assert_eq!(pids.len(), 2);
    // `Session` を落とすと、切断せずにアダプタのグループを止める。
    cx.update(|_| drop(session));
    wait_until_gone(&pids);
}

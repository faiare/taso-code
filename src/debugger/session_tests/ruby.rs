use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use rustix::process::{Pid, Signal, kill_process};

use super::{Case, conforms, plan, project, search_path};
use crate::child_process::tests::{wait_for, wait_for_pids, wait_until_gone};
use crate::debugger::session::{Session, SessionEvent, Status};
use crate::lsp::ruby;
use crate::lsp::servers::find_executable;
use crate::test_wait::wait_until;

const RUBY: &str = "
def add(a, b)
  sum = a + b
  sum
end
puts add(1, 2)
";

fn case(source: PathBuf, values: &[(&str, &str)]) -> Case {
    Case {
        plan: plan("ruby", &source, None, values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    }
}

/// アプリが使うのと同じ Ruby を使うコマンド。
fn command(name: &str) -> Command {
    let home = crate::app_data::home_dir();
    let dirs = ruby::search_path(&search_path(), home.as_deref());
    let mut command = Command::new(find_executable(name, &dirs).unwrap());
    command.env("PATH", std::env::join_paths(dirs).unwrap());
    command
}

#[gpui_kit::test]
#[ignore = "Ruby と debug を使う"]
fn file(cx: &mut TestAppContext) {
    let (_temp, source) = project("main.rb", RUBY);
    conforms(cx, case(source, &[("program", "main.rb")]));
}

/// プロジェクトの gem の `debug` で、Bundler を通したコマンドを動かす。
#[gpui_kit::test]
#[ignore = "Ruby と debug と rake を使う"]
fn command_in_a_bundle(cx: &mut TestAppContext) {
    let (temp, source) = project("tasks.rb", RUBY);
    let gemfile = "source 'https://rubygems.org'\ngem 'debug'\ngem 'rake'\n";
    fs::write(temp.path().join("Gemfile"), gemfile).unwrap();
    let rakefile = "task(:default) { load 'tasks.rb' }\n";
    fs::write(temp.path().join("Rakefile"), rakefile).unwrap();
    let installed = command("bundle")
        .args(["install", "--local", "--quiet"])
        .current_dir(temp.path())
        .status()
        .unwrap();
    assert!(installed.success());
    let values = [("mode", "command"), ("command", "bundle exec rake")];
    conforms(cx, case(source, &values));
}

/// `rdbg` で動かしたプログラムと、そのポート。
fn listening(source: &Path) -> (Child, String) {
    let directory = source.parent().unwrap();
    let port = directory.join("port");
    let child = command("rdbg")
        .args(["--nonstop", "--open", "--host", "127.0.0.1", "--port"])
        .arg(format!("0:{}", port.display()))
        .arg(source)
        .current_dir(directory)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let port = wait_for("待ち受け", || {
        let text = fs::read_to_string(&port).ok()?;
        text.ends_with('\n').then(|| text.trim().to_owned())
    });
    (child, port)
}

/// コンテナの中のように、Ruby から見たパスが違うプロジェクトにつなぐ。終えても、つないだ先は動き続ける。
#[gpui_kit::test]
#[ignore = "Ruby と debug を使う"]
fn attaching_with_mapped_paths(cx: &mut TestAppContext) {
    let waiting = RUBY.replace("puts", "sleep 0.01 until File.exist?('go')\nputs");
    let (_temp, source) = project("main.rb", &waiting);
    let (_remote, remote) = project("main.rb", &waiting);
    let (mut target, port) = listening(&remote);
    let directory = remote.parent().unwrap();
    let mapping = format!("{}=.", directory.display());
    let values = [
        ("mode", "attach"),
        ("port", &*port),
        ("mappings", &*mapping),
    ];
    // 設定を送り終える前に止まると、rdbg は、送り終えたときに停止をもう 1 度知らせる。
    let mut go = Command::new("/bin/sh");
    go.args(["-c", "sleep 1; touch go"]).current_dir(directory);
    let mut case = case(source, &values);
    case.after_start = Some(go);
    conforms(cx, case);
    assert!(target.wait().unwrap().success());
}

/// 始めて、終わるまでの出力を集める。
fn run(cx: &mut TestAppContext, values: &[(&str, &str)], text: &str) -> (Status, String) {
    cx.executor().allow_parking();
    let (_temp, source) = project("main.rb", text);
    let plan = plan("ruby", &source, None, values);
    let session = cx.update(|cx| cx.new(|cx| Session::start(plan, [].into(), cx)));
    let printed = Rc::new(RefCell::new(String::new()));
    cx.update(|cx| {
        let printed = printed.clone();
        cx.subscribe(&session, move |_, event: &SessionEvent, _| {
            if let SessionEvent::Output { category, text } = event {
                *printed.borrow_mut() += &[category, ":", text].concat();
            }
        })
        .detach();
    });
    wait_until(cx, |cx| {
        session.read_with(cx, |session, _| {
            matches!(session.status(), Status::Ended(_))
        })
    });
    let status = session.read_with(cx, |session, _| session.status().clone());
    (status, printed.take())
}

/// 環境変数が届き、終わる間際までの出力が、案内などを混ぜずに出る。
#[gpui_kit::test]
#[ignore = "Ruby と debug を使う"]
fn output_and_environment(cx: &mut TestAppContext) {
    let text = "puts \"値 #{ENV['TASO_TEST']} #{ARGV}\"\nat_exit { system('echo last') }\n";
    let values = [("program", "main.rb"), ("args", "'x y'")];
    let (status, printed) = run(cx, &values, text);
    assert_eq!(status, Status::Ended(None));
    let printed: Vec<_> = printed
        .lines()
        .filter(|line| line.starts_with("stdout:") || line.starts_with("console:"))
        .collect();
    assert_eq!(printed, ["stdout:値 1 [\"x y\"]", "stdout:last"]);
}

#[gpui_kit::test]
#[ignore = "Ruby と debug を使う"]
fn a_program_that_never_starts_the_debugger_is_explained(cx: &mut TestAppContext) {
    for (values, text, output) in [
        (
            &[("mode", "command"), ("command", "echo hi")][..],
            "",
            "stdout:hi",
        ),
        (&[("program", "main.rb")], "def (\n", "SyntaxError"),
    ] {
        let (status, printed) = run(cx, values, text);
        let Status::Ended(Some(reason)) = status else {
            panic!("{status:?}");
        };
        assert!(reason.contains("デバッガーが始まる前に"), "{reason}");
        assert!(printed.contains(output), "{printed}");
    }
}

/// rdbg は、スレッドの始まりを知らせない。
#[gpui_kit::test]
#[ignore = "Ruby と debug を使う"]
fn a_program_that_never_stopped_can_be_paused(cx: &mut TestAppContext) {
    let (_temp, session, _pids) = start_with_child(cx);
    let answer = session.update(cx, |session, cx| session.pause(None, cx));
    cx.foreground_executor().block_test(answer).unwrap();
    wait_until(cx, |cx| {
        session.read_with(cx, |session, _| {
            session.threads().any(|(_, thread)| thread.stop.is_some())
        })
    });
    session.update(cx, Session::stop);
    wait_until(cx, |cx| {
        session.read_with(cx, |session, _| {
            matches!(session.status(), Status::Ended(_))
        })
    });
}

/// 間に入るスクリプト・プログラム・その子の番号を書いて、待ち続けるプログラムを始める。
fn start_with_child(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Session>, Vec<Pid>) {
    cx.executor().allow_parking();
    let (temp, source) = project(
        "main.rb",
        "child = spawn('/bin/sleep', '60')
File.write('pids.new', [Process.ppid, Process.pid, child].join(' '))
File.rename('pids.new', 'pids')
sleep 60
",
    );
    let plan = plan("ruby", &source, None, &[("program", "main.rb")]);
    let session = cx.update(|cx| cx.new(|cx| Session::start(plan, [].into(), cx)));
    let pids = temp.path().join("pids");
    wait_until(cx, |_| fs::exists(&pids).unwrap());
    let pids = wait_for_pids(&pids);
    assert_eq!(pids.len(), 3);
    (temp, session, pids)
}

/// アプリが落ちたときのように、切断せずに止まっても、プログラムとその子を残さない。
#[gpui_kit::test]
#[ignore = "Ruby と debug を使う"]
fn nothing_is_left_when_the_session_is_dropped(cx: &mut TestAppContext) {
    let (_temp, session, pids) = start_with_child(cx);
    // `Session` を落とすと、切断せずにアダプタのグループを止める。
    cx.update(|_| drop(session));
    wait_until_gone(&pids);
}

#[gpui_kit::test]
#[ignore = "Ruby と debug を使う"]
fn nothing_is_left_when_the_adapter_is_killed(cx: &mut TestAppContext) {
    let (_temp, session, pids) = start_with_child(cx);
    kill_process(pids[0], Signal::KILL).unwrap();
    wait_until(cx, |cx| {
        session.read_with(cx, |session, _| {
            matches!(session.status(), Status::Ended(Some(_)))
        })
    });
    wait_until_gone(&pids);
}

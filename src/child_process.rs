//! アプリがどう終わっても残さない子プロセス。
//!
//! 言語サーバー・フォーマッタ・ダウンロードのコマンドと、`git grep` は [`ProcessGroup`] で起動し、
//! アプリが終わるときに止める。途中で止めると壊れるもの（リポジトリを変える `git` と `gh`）は
//! [`run_to_end`] で起動し、自分で終わるのを待つ。シェルは `terminal::pty` が起動する。

use std::io::{self, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command, ExitStatus, Output, Stdio};

use anyhow::{Result, anyhow};
use rustix::process::{Pid, Signal, kill_process_group};

use crate::localization::{tr, tr_format};
use crate::shutdown::Shutdown;

/// プログラムと、それが起動したプロセスをまとめて止めるためのプロセスグループ。落とすと止める。
///
/// 標準入力が閉じても終わらないプログラムや、プログラムだけを止めると残る子プロセスが
/// ある。アプリが強制終了されたときは `Drop` も動かないので、グループのリーダーに見張りを置く。
/// 見張りはアプリとつないだパイプが閉じるのを待ち、閉じたら（アプリがどう終わっても、OS が
/// 閉じる）自分のグループごと止める。
pub struct ProcessGroup {
    watchdog: Child,
    program: Option<Child>,
}

impl ProcessGroup {
    pub fn new() -> Result<Self> {
        let watchdog = Command::new("/bin/sh")
            .args(["-c", "read -r _; kill -KILL 0"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|error| {
                anyhow!(tr_format!(
                    "子プロセスの見張りを起動できません: {error}",
                    "Couldn't start the child process watchdog: {error}",
                    "자식 프로세스 감시를 시작할 수 없습니다: {error}"
                ))
            })?;
        Ok(Self {
            watchdog,
            program: None,
        })
    }

    /// `command` をこのグループで起動する。
    pub fn spawn(&mut self, command: &mut Command) -> Result<&mut Child> {
        let program = self.start(command)?;
        Ok(self.program.insert(program))
    }

    /// `command` を新しいグループで起動し、終わるまで待って出力を返す。標準入力は渡さない。
    pub fn output(command: &mut Command) -> Result<Output> {
        let group = Self::new()?;
        let program = group.start(
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
        )?;
        Ok(program.wait_with_output()?)
    }

    fn start(&self, command: &mut Command) -> Result<Child> {
        let group = i32::try_from(self.watchdog.id())?;
        Ok(command.process_group(group).spawn()?)
    }

    /// 起動したプログラムが終わっていれば、その結果。
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>> {
        let program = self.program.as_mut().ok_or_else(not_started)?;
        Ok(program.try_wait()?)
    }

    /// 起動したプログラムが終わるのを待つ。
    pub fn wait(&mut self) -> Result<ExitStatus> {
        let program = self.program.as_mut().ok_or_else(not_started)?;
        Ok(program.wait()?)
    }

    /// グループごと、すぐに止める。
    pub fn kill(&self) {
        // 見張りはまだ回収していないので、この番号がほかのグループに使い回されることはない。
        kill_process_group(Pid::from_child(&self.watchdog), Signal::KILL).ok();
    }
}

fn not_started() -> anyhow::Error {
    anyhow!(tr!(
        "プログラムを起動していません",
        "The program has not been started",
        "프로그램을 시작하지 않았습니다"
    ))
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.kill();
        if let Some(program) = &mut self.program {
            program.wait().ok();
        }
        self.watchdog.wait().ok();
    }
}

/// アプリを終えるときに、長引いているコマンドをどうするか。
#[derive(Clone, Copy, Debug)]
pub enum Overdue {
    /// コマンドが起動したものごと、SIGTERM で止める。後始末をしてから終わるもの（`git`）に使う。
    Terminate,
    /// 自分で終わるのに任せる。SIGTERM でも、書きかけのまま終わるもの（`gh`）に使う。
    Leave,
}

/// 途中で強制終了すると壊れる `command` を、`input` を標準入力に渡して実行する。
///
/// アプリの終了を待たせ、長引いたら `overdue` に従う。
pub fn run_to_end(
    command: &mut Command,
    input: Option<&str>,
    shutdown: &Shutdown,
    overdue: Overdue,
) -> io::Result<Output> {
    // 新しいセッションの先頭にして、制御端末を持たせない。端末から起動したアプリの別のプロセス
    // グループのままだと、フックや `ssh` が `/dev/tty` を読んだときに SIGTTIN で止まり続ける。
    // セッションの先頭はプロセスグループの先頭でもあるので、`Shutdown` はまとめて止められる。
    #[expect(
        unsafe_code,
        reason = "fork と exec の間で、制御端末から切り離す（標準ライブラリに方法がない）"
    )]
    // SAFETY: `pre_exec` の中では、async-signal-safe な setsid だけを呼ぶ。メモリの確保も
    // ロックもしない。
    unsafe {
        command.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }
    output_with_input(command, input, |child| match overdue {
        Overdue::Terminate => shutdown.hold_command(Pid::from_child(child)),
        Overdue::Leave => shutdown.hold(),
    })
}

/// `input` を標準入力に渡して実行する。`started` の返したものは、終わるまで持つ。
pub fn output_with_input<T>(
    command: &mut Command,
    input: Option<&str>,
    started: impl FnOnce(&Child) -> T,
) -> io::Result<Output> {
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let _held = started(&child);
    let stdin = child.stdin.take();
    // 出力がたまっている間は入力を読まないプログラムがあるので、書くのと読むのを並行させる。
    std::thread::scope(|scope| {
        if let Some((mut stdin, input)) = stdin.zip(input) {
            scope.spawn(move || {
                // 読まずに終わったときの理由は、プログラムの出力で分かる。
                stdin.write_all(input.as_bytes()).ok();
            });
        }
        child.wait_with_output()
    })
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use rustix::process::{Pid, Signal, test_kill_process};

    use super::ProcessGroup;

    /// `ready` が値を返すまで待つ。
    #[track_caller]
    pub fn wait_for<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + crate::test_wait::TIMEOUT;
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(Instant::now() < deadline, "{what}を待ちきれません");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// 子プロセスが `file` に書く、空白で区切ったプロセスの番号を待って読む。書きかけを
    /// 読まないよう、別名で書いてから移すこと。
    #[track_caller]
    pub fn wait_for_pids(file: &Path) -> Vec<Pid> {
        wait_for("番号の書き出し", || {
            std::fs::read_to_string(file).ok()
        })
        .split_whitespace()
        .map(|pid| Pid::from_raw(pid.parse().unwrap()).unwrap())
        .collect()
    }

    pub fn is_running(pid: Pid) -> bool {
        test_kill_process(pid).is_ok()
    }

    #[track_caller]
    pub fn wait_until_gone(pids: &[Pid]) {
        wait_for("プロセスの終了", || {
            pids.iter().all(|&pid| !is_running(pid)).then_some(())
        });
    }

    #[test]
    fn the_program_is_stopped_when_the_pipe_to_the_app_closes_without_drop() {
        let mut group = ProcessGroup::new().unwrap();
        group.spawn(Command::new("/bin/sleep").arg("60")).unwrap();

        // アプリが強制終了されると、OS がパイプのアプリ側を閉じる。
        drop(group.watchdog.stdin.take());

        let status = wait_for("プログラムの終了", || group.try_wait().unwrap());
        assert_eq!(status.signal(), Some(Signal::KILL.as_raw()));
    }

    #[test]
    fn output_returns_what_the_command_printed_and_stops_what_it_left() {
        let dir = tempfile::tempdir().unwrap();
        // 出力をつかまないものだけを残す（つかんだままだと、読み終わらない）。
        let script = "sleep 60 >/dev/null 2>&1 & echo $! > pids; echo out; echo err >&2; exit 3";
        let output = ProcessGroup::output(
            Command::new("/bin/sh")
                .args(["-c", script])
                .current_dir(dir.path()),
        )
        .unwrap();

        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
        assert_eq!(output.status.code(), Some(3));
        wait_until_gone(&wait_for_pids(&dir.path().join("pids")));
    }
}

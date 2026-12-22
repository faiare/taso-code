//! 計測するアプリの起動と操作（gpui-kit の driver）、使ったメモリと CPU の読み取り。

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// 落ち着いたかどうかを見る間隔。
const POLL: Duration = Duration::from_millis(50);

/// この回数だけ続けて静かなら、落ち着いたとみなす。ファイルの変更をまとめる待ち（200 ms）より
/// 長く見る。
const QUIET_POLLS: u32 = 8;

/// 静かとみなす、1 秒あたりの命令数（100 万）。
const QUIET_MIPS: f64 = 60.;

/// 落ち着くのや、操作の結果が出るのを待つ上限。
const LIMIT: Duration = Duration::from_secs(60);

/// `done` が真になるまで待つ。
pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < LIMIT, "timed out: {what}");
        std::thread::sleep(POLL);
    }
}

/// ある時点までにアプリが使った資源。
#[derive(Clone, Copy, Debug)]
pub struct Usage {
    /// 実行した命令の数。時間と違い、ほかのプロセスの負荷やクロックの影響をほとんど受けない。
    pub instructions: u64,
    pub resident_bytes: u64,
}

/// driver で操作できるように起動したアプリ。落とすとプロセスも終える。
pub struct App {
    child: Child,
    commands: ChildStdin,
    replies: BufReader<ChildStdout>,
}

impl App {
    /// 利用者のデータ・設定・道具を使わずに起動し、最初のウィンドウが落ち着くまで待つ。
    pub fn launch(home: &Path, project: Option<&Path>) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_taso-code"))
            .args(project)
            .env_clear()
            .env("HOME", home)
            .env("TMPDIR", std::env::temp_dir())
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("SHELL", "/bin/sh")
            .env("LANG", "ja_JP.UTF-8")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GPUI_KIT_DRIVER", "stdin")
            .env("GPUI_KIT_DRIVER_SIZE", "1200x800")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("launch the app");
        let commands = child.stdin.take().expect("stdin");
        let replies = BufReader::new(child.stdout.take().expect("stdout"));
        let mut app = Self {
            child,
            commands,
            replies,
        };
        app.run("windows");
        app.settle();
        app
    }

    /// driver のコマンドを 1 つ実行して、返事を受け取る。
    pub fn run(&mut self, command: &str) -> Value {
        writeln!(self.commands, "{command}").expect("send a command to the app");
        let mut line = String::new();
        self.replies.read_line(&mut line).expect("read the reply");
        let reply: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("{command}: {error}: {line:?}"));
        assert_eq!(reply["ok"], true, "{command}: {reply}");
        reply
    }

    /// 同じコマンドを `count` 回実行する。
    pub fn repeat(&mut self, count: usize, command: &str) {
        for _ in 0..count {
            self.run(command);
        }
    }

    /// `selector` の要素が現れるまで待つ。
    pub fn wait_for(&mut self, selector: &str) {
        wait_until(selector, || {
            self.run(&format!("find {selector}"))["count"] != 0
        });
    }

    /// ウィンドウが画面に見えているか。隠れている間は、OS が描画を求めない。
    pub fn is_visible(&mut self) -> bool {
        self.run("windows")["windows"][0]["visible"] == true
    }

    pub fn usage(&self) -> Usage {
        let pid = self.child.id().try_into().expect("pid");
        // SAFETY: 整数と、整数の配列だけの構造体なので、すべて 0 でも正しい値になる。
        #[expect(unsafe_code)]
        let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        // SAFETY: `RUSAGE_INFO_V4` に対応する大きさの、書き込める領域を渡している。
        #[expect(unsafe_code)]
        let result =
            unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&raw mut info).cast()) };
        assert_eq!(result, 0, "the app has exited");
        Usage {
            instructions: info.ri_instructions,
            resident_bytes: info.ri_resident_size,
        }
    }

    /// 処理が終わって静かになるまで待つ。
    pub fn settle(&mut self) {
        let started = Instant::now();
        let mut quiet = 0;
        let mut last = (Instant::now(), self.usage().instructions);
        while quiet < QUIET_POLLS {
            assert!(
                started.elapsed() < LIMIT,
                "the app did not become quiet in {LIMIT:?}"
            );
            std::thread::sleep(POLL);
            let now = (Instant::now(), self.usage().instructions);
            #[expect(clippy::cast_precision_loss)]
            let mips = (now.1 - last.1) as f64 / 1e6 / (now.0 - last.0).as_secs_f64();
            quiet = if mips < QUIET_MIPS { quiet + 1 } else { 0 };
            last = now;
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

//! 疑似端末（PTY）を開いてシェルを起動し、その入出力をつなぐ。
//!
//! 読み書きは子プロセスを待って止まりうるので、それぞれ専用のスレッドで行う。読んだ出力は
//! 有限のチャネルで渡し、受け手が追いつかなければ読むのを待つ（`yes` などでメモリを食わない）。

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::Instant;

use futures::channel::{mpsc as async_mpsc, oneshot};
use futures::{SinkExt as _, StreamExt as _};
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, kill_process_group, test_kill_process_group, waitid,
};
use rustix::pty::OpenptFlags;
use rustix::termios::Winsize;

use crate::shutdown::{POLL, STOP_GRACE, Shutdown};

/// 一度に読む大きさ。
const READ_CHUNK: usize = 64 * 1024;
/// 受け手に渡していない出力を、いくつまで溜めるか。
const PENDING_CHUNKS: usize = 16;

/// ターミナルの大きさ。行・列の数と、画面のピクセル数（画像を扱うプログラムが使う）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
    pub width_px: u16,
    pub height_px: u16,
}

impl From<PtySize> for Winsize {
    fn from(size: PtySize) -> Self {
        Self {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.width_px,
            ws_ypixel: size.height_px,
        }
    }
}

/// 起動するプログラム。環境変数に秘密が入りうるので、`Debug` は付けない。
#[derive(Clone)]
pub struct Program {
    pub path: PathBuf,
    /// プログラムに見せる自分の名前（`argv[0]`）。`-` で始めるとシェルはログインシェルになる。
    pub arg0: OsString,
    pub args: Vec<OsString>,
    /// アプリから引き継ぐものに足す（同じ名前なら置き換える）環境変数。
    pub env: Vec<(String, String)>,
}

impl Program {
    /// 利用者のログインシェル。`$SHELL`（GUI から起動しても launchd が入れる）がなければ、
    /// OS の既定のシェル。
    pub fn login_shell() -> Self {
        let path = std::env::var_os("SHELL")
            .filter(|shell| !shell.is_empty())
            .map_or_else(|| PathBuf::from(default_shell()), PathBuf::from);
        let name = path
            .file_name()
            .map_or_else(|| OsString::from("sh"), ToOwned::to_owned);
        let mut arg0 = OsString::from("-");
        arg0.push(name);
        Self {
            path,
            arg0,
            args: Vec::new(),
            env: Vec::new(),
        }
    }

    /// このシェルで `command` の 1 行を動かして終わるプログラム。
    ///
    /// `PATH` などを `.zshrc` のような対話的なシェルの設定で変えていても、ターミナルで打ったときと
    /// 同じになるよう、対話的なシェルとして動かす。`command` は 1 つの引数としてそのまま渡し、
    /// 解釈はシェルに任せる。
    ///
    /// `&` で裏に回したものも [`Pty::stop`] でまとめて止まるよう、ジョブ制御を切って同じプロセス
    /// グループに置く。書き方の違うシェル（fish など）では切らない。
    pub fn running(&self, command: &str, env: Vec<(String, String)>) -> Self {
        let is_posix = self
            .path
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| matches!(name, "zsh" | "bash" | "sh" | "dash" | "ksh"));
        let command = if is_posix {
            format!("set +m; {command}")
        } else {
            command.to_owned()
        };
        let mut program = self.clone();
        program
            .args
            .extend(["-i", "-c", &command].map(OsString::from));
        program.env.extend(env);
        program
    }
}

fn default_shell() -> &'static str {
    if cfg!(target_os = "macos") {
        "/bin/zsh"
    } else {
        "/bin/sh"
    }
}

/// 起動したプログラムと、その PTY。落とすと、プログラムに SIGHUP を送り、終わらなければ止める。
pub struct Pty {
    master: File,
    /// 回収（`wait`）は、ロックを持って行う。
    child: Arc<Mutex<Child>>,
    /// プログラムの番号。セッションのリーダーなので、プログラム自身のプロセスグループの番号でもある。
    pid: Pid,
    shutdown: Shutdown,
    /// 書き込みのスレッドへ渡す。落とすとスレッドが終わる。
    input: mpsc::Sender<Vec<u8>>,
    /// プログラムが終わると、終了コードが届く。
    exit: Option<oneshot::Receiver<ExitStatus>>,
}

impl Pty {
    /// `program` を `cwd` で、`size` の PTY につないで起動する。返す受け手には、プログラムの
    /// 出力が届く。プログラムが終わる（PTY の相手側がすべて閉じる）と、受け手は終わる。
    /// アプリの終了は、`shutdown` でプログラムが止まるまで待たせる。
    pub fn spawn(
        program: &Program,
        cwd: &Path,
        size: PtySize,
        shutdown: Shutdown,
    ) -> io::Result<(Self, async_mpsc::Receiver<Vec<u8>>)> {
        let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        rustix::pty::grantpt(&master)?;
        rustix::pty::unlockpt(&master)?;
        let name = rustix::pty::ptsname(&master, Vec::new())?;
        // 親の手元に残す fd は、子に引き継がせない。
        set_cloexec(&master)?;
        let slave = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        // macOS では、相手側を開く前のマスターには大きさを設定できない。
        rustix::termios::tcsetwinsize(&slave, size.into())?;

        let mut command = Command::new(&program.path);
        command
            .arg0(&program.arg0)
            .args(&program.args)
            .current_dir(cwd)
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        set_environment(&mut command);
        command.envs(program.env.iter().map(|(name, value)| (name, value)));
        // 子を新しいセッションのリーダーにし、PTY をその制御端末にする。これがないと、シェルの
        // ジョブ制御（Ctrl+C・Ctrl+Z）が効かない。
        // シグナルの扱いも既定に戻す。アプリがシグナルを無視する状態で起動されると（`nohup` や、
        // 対話的でないシェルの `&`）、シェルもその中のコマンドもそれを引き継ぎ、Ctrl+C や、
        // タブを閉じたときの SIGHUP で終わらなくなる。
        #[expect(
            unsafe_code,
            reason = "fork と exec の間で、シグナルと制御端末を整える（標準ライブラリに方法がない）"
        )]
        // SAFETY: `pre_exec` の中では、async-signal-safe なもの（signal・setsid・ioctl）
        // だけを呼ぶ。メモリの確保もロックもしない。
        unsafe {
            command.pre_exec(|| {
                for signal in [
                    libc::SIGHUP,
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGTERM,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                ] {
                    if libc::signal(signal, libc::SIG_DFL) == libc::SIG_ERR {
                        return Err(io::Error::last_os_error());
                    }
                }
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        // `Command` が持っていた子の側の fd は、ここで閉じる（`command` を落とす）。開いたままだと、
        // 子が終わっても読み手が終わりに気づかない。
        drop(command);
        let pid = Pid::from_child(&child);
        let child = Arc::new(Mutex::new(child));

        let master = File::from(master);
        let (output_tx, output_rx) = async_mpsc::channel(PENDING_CHUNKS);
        let (exit_tx, exit_rx) = oneshot::channel();
        let reader = master.try_clone()?;
        thread::Builder::new().name("pty-reader".into()).spawn({
            let child = child.clone();
            move || {
                read_output(reader, output_tx);
                // 終わった子を回収する（ゾンビを残さない）。止める側が確かめられるよう、
                // ロックを持たずに終わるのを待ってから回収する。
                let exited = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
                rustix::io::retry_on_intr(|| waitid(WaitId::Pid(pid), exited)).ok();
                if let Ok(status) = lock(&child).wait() {
                    exit_tx.send(status).ok();
                }
            }
        })?;

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        let mut writer = master.try_clone()?;
        thread::Builder::new()
            .name("pty-writer".into())
            .spawn(move || {
                for bytes in input_rx {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                }
            })?;

        Ok((
            Self {
                master,
                child,
                pid,
                shutdown,
                input: input_tx,
                exit: Some(exit_rx),
            },
            output_rx,
        ))
    }

    /// プログラムに入力を送る。待たずに返る。
    pub fn write(&self, bytes: &[u8]) {
        if !bytes.is_empty() {
            // 書き込みのスレッドが終わっているのは、プログラムが終わったとき。送れなくてよい。
            self.input.send(bytes.to_vec()).ok();
        }
    }

    /// 大きさを変える。プログラムには SIGWINCH が届く。
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        rustix::termios::tcsetwinsize(&self.master, size.into())?;
        Ok(())
    }

    /// プログラムのいまの作業ディレクトリを調べる処理。別のスレッドで呼べる。終わっていれば `None`
    /// を返す。
    pub fn working_directory(&self) -> impl FnOnce() -> Option<PathBuf> + Send + 'static {
        let child = self.child.clone();
        let pid = self.pid;
        move || {
            // 回収した後の番号は、ほかのプロセスに使われうる。調べ終わるまで、回収させない。
            let mut child = lock(&child);
            matches!(child.try_wait(), Ok(None)).then(|| working_directory(pid))?
        }
    }

    /// プログラム（シェル）が、前面でほかのコマンドを動かしているか。
    pub fn has_foreground_job(&self) -> bool {
        rustix::termios::tcgetpgrp(&self.master).is_ok_and(|foreground| foreground != self.pid)
    }

    /// プログラムが終わるのを待って、終了コードを返す。分からなければ `None`。待てるのは 1 度だけ。
    pub fn wait(&mut self) -> impl Future<Output = Option<ExitStatus>> + use<> {
        let exit = self.exit.take();
        async move { exit?.await.ok() }
    }

    /// プログラムに SIGHUP を送り、終わらなければ止める。待たずに返り、止め終わると、返した受け手が
    /// 終わる。出力は最後まで読める。
    pub fn stop(&self) -> oneshot::Receiver<()> {
        let (stopped_tx, stopped_rx) = oneshot::channel();
        if has_exited(&self.child) {
            return stopped_rx;
        }
        // シェルは終わるときに、自分のジョブにも SIGHUP を送る。フォアグラウンドのジョブには、
        // シェルが送れない場合に備えて、こちらからも送る。バックグラウンドのジョブはシェルに任せ、
        // 残っても追わない（`nohup` や `disown` で切り離したものと見分けられない）。
        let mut groups = vec![self.pid];
        if let Ok(foreground) = rustix::termios::tcgetpgrp(&self.master)
            && foreground != self.pid
        {
            groups.push(foreground);
        }
        for group in &groups {
            kill_process_group(*group, Signal::HUP).ok();
        }
        let child = self.child.clone();
        let hold = self.shutdown.hold();
        // スレッドを作れなければ、SIGHUP だけで済ませる。
        thread::Builder::new()
            .name("pty-stop".into())
            .spawn(move || {
                let _hold = hold;
                kill_after_grace(&child, groups);
                stopped_tx.send(()).ok();
            })
            .ok();
        stopped_rx
    }
}

/// `program` を画面に出さずに動かし、終わるのを待つ。分からなければ `None`。待つのをやめると止める。
///
/// 対話的なシェルは制御端末がないと止まることがあるので、ターミナルと同じように PTY で動かす。
pub async fn run_hidden(
    program: &Program,
    cwd: &Path,
    shutdown: Shutdown,
) -> io::Result<Option<ExitStatus>> {
    let size = PtySize {
        cols: 80,
        rows: 24,
        width_px: 0,
        height_px: 0,
    };
    let (mut pty, mut output) = Pty::spawn(program, cwd, size, shutdown)?;
    while output.next().await.is_some() {}
    Ok(pty.wait().await)
}

#[cfg(target_os = "linux")]
fn working_directory(pid: Pid) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{}/cwd", pid.as_raw_nonzero())).ok()
}

#[cfg(target_os = "macos")]
fn working_directory(pid: Pid) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;

    let size = libc::c_int::try_from(size_of::<libc::proc_vnodepathinfo>()).ok()?;
    #[expect(
        unsafe_code,
        reason = "ほかのプロセスの作業ディレクトリを尋ねる方法が、標準ライブラリにない"
    )]
    // SAFETY: `proc_vnodepathinfo` は数値と配列だけからなり、すべて 0 でも正しい値。
    // `proc_pidinfo` には、その大きさを渡しているので、外に書かれることはない。
    let info = unsafe {
        let mut info: libc::proc_vnodepathinfo = std::mem::zeroed();
        let written = libc::proc_pidinfo(
            pid.as_raw_nonzero().get(),
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        );
        (written == size).then_some(info)?
    };
    let path: Vec<u8> = info
        .pvi_cdir
        .vip_path
        .as_flattened()
        .iter()
        .map(|c| c.cast_unsigned())
        .take_while(|c| *c != 0)
        .collect();
    (!path.is_empty()).then(|| PathBuf::from(OsString::from_vec(path)))
}

impl Drop for Pty {
    fn drop(&mut self) {
        drop(self.stop());
    }
}

/// `groups` のプロセスが終わるのを待ち、猶予の後も残っていれば止める。`child` は、`groups` の
/// 先頭のリーダー。
fn kill_after_grace(child: &Mutex<Child>, mut groups: Vec<Pid>) {
    let deadline = Instant::now() + STOP_GRACE;
    loop {
        // 回収するまでは、終わっていてもグループが残っているように見える。
        has_exited(child);
        // macOS では、終わって回収を待つプロセスだけのグループは EPERM になる。回収されて
        // なくなるまで待つ。
        groups.retain(|group| test_kill_process_group(*group) != Err(Errno::SRCH));
        if groups.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(POLL);
    }
    for group in groups {
        kill_process_group(group, Signal::KILL).ok();
    }
    lock(child).wait().ok();
}

fn lock(child: &Mutex<Child>) -> MutexGuard<'_, Child> {
    child.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `child` が終わったか。終わっていれば回収する。
fn has_exited(child: &Mutex<Child>) -> bool {
    !matches!(lock(child).try_wait(), Ok(None))
}

fn set_cloexec(fd: &OwnedFd) -> io::Result<()> {
    let flags = rustix::io::fcntl_getfd(fd)?;
    rustix::io::fcntl_setfd(fd, flags | rustix::io::FdFlags::CLOEXEC)?;
    Ok(())
}

/// ターミナルの種類を知らせる。GUI から起動すると文字コードの設定（ロケール）がないことが
/// あり、そのままだとシェルが日本語を扱えないので、そのときだけ UTF-8 を指定する。
fn set_environment(command: &mut Command) {
    command
        .env("TERM", super::TERM)
        .env("COLORTERM", "truecolor")
        .env("TERM_PROGRAM", env!("CARGO_PKG_NAME"))
        .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if !has_locale {
        let ctype = if cfg!(target_os = "macos") {
            "UTF-8"
        } else {
            "C.UTF-8"
        };
        command.env("LC_CTYPE", ctype);
    }
}

/// PTY の出力を、終わるまで読んで `output` に渡す。受け手がいなくなっても終わる。
fn read_output(mut master: File, mut output: async_mpsc::Sender<Vec<u8>>) {
    let mut buffer = vec![0; READ_CHUNK];
    loop {
        match master.read(&mut buffer) {
            // 子の側がすべて閉じると、Linux は EIO を、macOS は 0 を返す。
            Ok(0) => break,
            Ok(len) => {
                if futures::executor::block_on(output.send(buffer[..len].to_vec())).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;
    use std::path::Path;
    use std::time::Instant;

    use futures::channel::mpsc as async_mpsc;
    use rustix::process::{Pid, Signal};

    use super::{Program, Pty, PtySize};
    use crate::child_process::tests::{is_running, wait_for, wait_for_pids, wait_until_gone};
    use crate::shutdown::Shutdown;

    const SIZE: PtySize = PtySize {
        cols: 80,
        rows: 24,
        width_px: 640,
        height_px: 384,
    };

    fn sh(script: &str) -> Program {
        Program {
            path: "/bin/sh".into(),
            arg0: "sh".into(),
            args: vec!["-c".into(), script.into()],
            env: Vec::new(),
        }
    }

    #[test]
    fn the_working_directory_follows_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("日本語 a")).unwrap();
        let program = sh("cd '日本語 a'; echo moved; read line");
        let (pty, mut output) = Pty::spawn(&program, &root, SIZE, Shutdown::default()).unwrap();
        futures::executor::block_on(output.next()).unwrap();
        assert_eq!(pty.working_directory()(), Some(root.join("日本語 a")));

        pty.write(b"\n");
        while futures::executor::block_on(output.next()).is_some() {}
        let deadline = Instant::now() + crate::test_wait::TIMEOUT;
        while pty.working_directory()().is_some() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    /// プログラムが終わるまでの出力。
    fn output_of(program: &Program, input: &[u8]) -> String {
        let cwd = tempfile::tempdir().unwrap();
        let (pty, mut output) = Pty::spawn(program, cwd.path(), SIZE, Shutdown::default()).unwrap();
        pty.write(input);
        let deadline = Instant::now() + crate::test_wait::TIMEOUT;
        let mut bytes = Vec::new();
        futures::executor::block_on(async {
            while let Some(chunk) = output.next().await {
                bytes.extend(chunk);
                assert!(Instant::now() < deadline, "the program did not finish");
            }
        });
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn runs_the_program_in_the_directory_with_a_terminal() {
        let output = output_of(&sh("pwd -P; echo \"$TERM\"; test -t 0 && echo tty"), b"");
        let lines: Vec<&str> = output.lines().map(str::trim_end).collect();
        assert!(lines[0].starts_with('/'), "{output:?}");
        assert_eq!(lines[1..], [super::super::TERM, "tty"], "{output:?}");
    }

    #[test]
    fn the_terminal_is_the_controlling_terminal_of_a_new_session() {
        // 制御端末がなければ `/dev/tty` を開けない。
        let output = output_of(&sh("echo ok > /dev/tty"), b"");
        assert_eq!(output.trim_end(), "ok");
    }

    #[test]
    fn input_reaches_the_program() {
        let output = output_of(&sh("read line; echo \"got:$line\""), b"hello\n");
        assert!(output.contains("got:hello"), "{output:?}");
    }

    #[test]
    fn a_command_reaches_the_shell_untouched_and_its_environment_stays_out_of_it() {
        let shell = Program {
            args: Vec::new(),
            ..sh("")
        };
        let program = shell.running(
            r#"printf '<%s>' "a  b" '$HOME' "$SECRET"; echo; exit 3"#,
            vec![("SECRET".into(), "it's \"x\" $(id) ;".into())],
        );
        assert!(!format!("{:?}", program.args).contains("id"));

        let output = output_of(&program, b"");

        assert!(
            output.contains(r#"<a  b><$HOME><it's "x" $(id) ;>"#),
            "{output:?}"
        );
    }

    #[test]
    fn the_exit_status_arrives_after_the_output() {
        let cwd = tempfile::tempdir().unwrap();
        let program = sh("echo bye; exit 7");
        let (mut pty, mut output) =
            Pty::spawn(&program, cwd.path(), SIZE, Shutdown::default()).unwrap();
        let status = futures::executor::block_on(async {
            while output.next().await.is_some() {}
            pty.wait().await
        });
        assert_eq!(status.and_then(|status| status.code()), Some(7));
    }

    #[test]
    fn stopping_a_command_ends_what_it_left_in_the_background() {
        for path in ["/bin/sh", "/bin/zsh"].map(Path::new) {
            if !path.exists() {
                continue;
            }
            let cwd = tempfile::tempdir().unwrap();
            let shell = Program {
                path: path.into(),
                args: Vec::new(),
                ..sh("")
            };
            // 最後のコマンドは、シェル自身と入れ替わることがある。
            let program = shell.running(
                r#"sh -c 'echo "$PPID $$" > tmp; mv tmp pids; sleep 60; true' & sleep 60"#,
                // 利用者のシェルの設定を読まない。
                vec![("ZDOTDIR".into(), cwd.path().display().to_string())],
            );
            let (pty, mut output) =
                Pty::spawn(&program, cwd.path(), SIZE, Shutdown::default()).unwrap();
            let pids = wait_for_pids(&cwd.path().join("pids"));

            let stopped = pty.stop();
            let reader = std::thread::spawn(move || {
                futures::executor::block_on(async { while output.next().await.is_some() {} });
            });
            futures::executor::block_on(stopped).unwrap();

            wait_until_gone(&pids);
            reader.join().unwrap();
        }
    }

    #[test]
    fn stopping_ends_after_every_process_is_gone() {
        let cwd = tempfile::tempdir().unwrap();
        // シェルが先に終わっても、SIGHUP を受けてから後始末をするジョブが終わるのを待つ。
        let (mut pty, mut output, pids) = type_in_shell(
            cwd.path(),
            r#"sh -c 'trap "sleep 0.2; exit" HUP; echo "$PPID $$" > tmp; mv tmp pids; while :; do sleep 0.05; done'"#,
        );
        wait_for("フォアグラウンドになるの", || {
            (rustix::termios::tcgetpgrp(&pty.master) == Ok(pids[1])).then_some(())
        });

        let stopped = pty.stop();
        let reader = std::thread::spawn(move || {
            futures::executor::block_on(async { while output.next().await.is_some() {} });
        });
        futures::executor::block_on(stopped).unwrap();

        assert!(pids.iter().all(|&pid| !is_running(pid)));
        assert!(futures::executor::block_on(pty.wait()).is_some());
        reader.join().unwrap();
    }

    #[test]
    fn reports_the_size() {
        let output = output_of(&sh("stty size"), b"");
        assert_eq!(output.trim_end(), "24 80");
    }

    #[test]
    fn resizing_reaches_the_program() {
        let cwd = tempfile::tempdir().unwrap();
        let (pty, mut output) = Pty::spawn(
            &sh("echo ready; read line; stty size"),
            cwd.path(),
            SIZE,
            Shutdown::default(),
        )
        .unwrap();
        let mut bytes = Vec::new();
        futures::executor::block_on(async {
            bytes.extend(output.next().await.unwrap());
            pty.resize(PtySize {
                cols: 100,
                rows: 30,
                ..SIZE
            })
            .unwrap();
            pty.write(b"\n");
            while let Some(chunk) = output.next().await {
                bytes.extend(chunk);
            }
        });
        let output = String::from_utf8(bytes).unwrap();
        assert!(output.trim_end().ends_with("30 100"), "{output:?}");
    }

    #[test]
    fn dropping_the_pty_hangs_up_the_program() {
        let cwd = tempfile::tempdir().unwrap();
        let (pty, mut output) = Pty::spawn(
            &sh("echo ready; sleep 120"),
            cwd.path(),
            SIZE,
            Shutdown::default(),
        )
        .unwrap();
        let started = Instant::now();
        futures::executor::block_on(async {
            assert!(output.next().await.is_some());
            drop(pty);
            // 子が終わると、出力の受け手も終わる。
            while output.next().await.is_some() {}
        });
        assert!(started.elapsed() < crate::test_wait::TIMEOUT);
    }

    #[test]
    fn ctrl_c_stops_the_program_even_if_the_app_ignores_signals() {
        // テストのプロセスのシグナルの扱いは並列のほかのテストに及ぶので、SIGINT・SIGHUP を
        // 無視する状態で自分自身を起動し直し、その中で確かめる。
        const IGNORING: &str = "TASO_CODE_PTY_TEST_IGNORING_SIGNALS";
        if std::env::var_os(IGNORING).is_none() {
            let result = std::process::Command::new("/bin/sh")
                .args(["-c", r#"trap "" INT HUP; exec "$0" "$@""#])
                .arg(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "terminal::pty::tests::ctrl_c_stops_the_program_even_if_the_app_ignores_signals",
                    "--nocapture",
                ])
                .env(IGNORING, "1")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&result.stdout);
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{stdout}\n{stderr}");
            // テスト名が合わず 1 件も動かなくても成功になるので、動いたことも確かめる。
            assert!(stdout.contains("1 passed"), "{stdout}\n{stderr}");
            return;
        }

        let cwd = tempfile::tempdir().unwrap();
        let (pty, mut output) = Pty::spawn(
            &sh("echo ready; exec sleep 60"),
            cwd.path(),
            SIZE,
            Shutdown::default(),
        )
        .unwrap();
        futures::executor::block_on(async {
            let mut bytes = Vec::new();
            while !String::from_utf8_lossy(&bytes).contains("ready") {
                bytes.extend(output.next().await.expect("the program ended early"));
            }
            let started = Instant::now();
            pty.write(b"\x03");
            // Ctrl+C が効けば、`sleep` が終わるのを待たずに出力の受け手が終わる。
            while output.next().await.is_some() {}
            assert!(started.elapsed() < crate::test_wait::TIMEOUT);
        });
    }

    /// 対話的なシェル（ジョブ制御が効く）で `line` を打ち、`pids` に書かれた番号を待つ。
    fn type_in_shell(cwd: &Path, line: &str) -> (Pty, async_mpsc::Receiver<Vec<u8>>, Vec<Pid>) {
        let shell = Program {
            path: "/bin/sh".into(),
            arg0: "sh".into(),
            args: vec!["-i".into()],
            env: Vec::new(),
        };
        let (pty, output) = Pty::spawn(&shell, cwd, SIZE, Shutdown::default()).unwrap();
        // 利用者のホームに履歴を書かない。
        pty.write(format!("unset HISTFILE; {line}\n").as_bytes());
        let pids = wait_for_pids(&cwd.join("pids"));
        (pty, output, pids)
    }

    #[test]
    fn a_foreground_job_that_survives_the_hangup_is_killed() {
        let cwd = tempfile::tempdir().unwrap();
        // 失敗しても残り続けないよう、60 秒で終わる。
        let (pty, output, pids) = type_in_shell(
            cwd.path(),
            r#"sh -c 'trap "" HUP; echo "$PPID $$" > tmp; mv tmp pids; sleep 60; true'"#,
        );
        assert_eq!(pids.len(), 2);
        // ジョブ制御が効いていて、シェルと別のグループにある。
        wait_for("フォアグラウンドになるの", || {
            (rustix::termios::tcgetpgrp(&pty.master) == Ok(pids[1])).then_some(())
        });

        // 受け手が残っていると、macOS ではシェルが出力を読み終えられるのを待って終わらない。
        drop((pty, output));

        wait_until_gone(&pids);
    }

    #[test]
    fn a_job_detached_with_nohup_outlives_the_terminal() {
        let cwd = tempfile::tempdir().unwrap();
        let (pty, output, pids) = type_in_shell(
            cwd.path(),
            r"nohup sleep 60 >/dev/null 2>&1 & echo $! > tmp; echo $$ > shell; mv tmp pids",
        );
        let shell = wait_for_pids(&cwd.path().join("shell"));
        let shutdown = pty.shutdown.clone();
        // `nohup` が SIGHUP を無視する設定を終えて、`sleep` に替わるのを待つ。
        wait_for("sleep の起動", || {
            let ps = std::process::Command::new("ps")
                .args(["-o", "comm=", "-p", &pids[0].as_raw_nonzero().to_string()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&ps.stdout)
                .trim()
                .ends_with("sleep")
                .then_some(())
        });

        drop((pty, output));
        wait_until_gone(&shell);
        wait_for("止める処理の終わり", || {
            shutdown.is_idle().then_some(())
        });

        let survived = is_running(pids[0]);
        rustix::process::kill_process(pids[0], Signal::KILL).ok();
        assert!(survived);
    }

    #[test]
    fn the_shell_ends_when_the_app_is_killed() {
        // アプリの代わりに自分自身を起動し直し、シェルを開いたところで強制終了する。
        const DIR: &str = "TASO_CODE_PTY_TEST_KILLED_APP";
        if let Some(cwd) = std::env::var_os(DIR) {
            let (_pty, _output, _) =
                type_in_shell(Path::new(&cwd), "echo $$ > tmp; mv tmp pids; sleep 60");
            std::thread::sleep(crate::test_wait::TIMEOUT);
            return;
        }
        let cwd = tempfile::tempdir().unwrap();
        let mut app = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "terminal::pty::tests::the_shell_ends_when_the_app_is_killed",
            ])
            .env(DIR, cwd.path())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let shell = wait_for_pids(&cwd.path().join("pids"));
        assert!(is_running(shell[0]));

        app.kill().unwrap();
        app.wait().unwrap();

        wait_until_gone(&shell);
    }
}

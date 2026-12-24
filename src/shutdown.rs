//! アプリの終了を、途中で切れると困る処理が片付くまで少しだけ待たせる。
//!
//! 待たせる処理は [`Shutdown::hold`] の印を持つ。言語サーバーとシェルを止める処理、ファイルへの
//! 書き込み、リポジトリを変える `git` が使う。片付かなくても [`LIMIT`] が過ぎれば終える。

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gpui_kit::{App, Global};
use rustix::process::{Pid, Signal, kill_process_group};

/// 終了を待たせる上限。
const LIMIT: Duration = Duration::from_secs(1);

/// `git` が自分で終わるのを待つ時間。過ぎたら SIGTERM を送り、残りの時間で後始末をさせる。
const COMMAND_GRACE: Duration = Duration::from_millis(700);

/// 言語サーバーやシェルに終わるよう頼んでから、強制的に止めるまでの時間。止め終わるのを
/// 見届けられるよう、[`LIMIT`] より短くする。
pub const STOP_GRACE: Duration = Duration::from_millis(500);

/// 頼んだプロセスが終わったかを確かめる間隔。
pub const POLL: Duration = Duration::from_millis(5);

/// 終わるのを待つものの一覧。複製は同じ一覧を指す。
#[derive(Clone, Debug, Default)]
pub struct Shutdown(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    state: Mutex<State>,
    released: Condvar,
}

#[derive(Debug, Default)]
struct State {
    held: usize,
    /// 実行中の `git` のプロセスグループ。
    commands: Vec<Pid>,
}

impl Global for Shutdown {}

/// 終了を待たせる印。落とすと待たせなくなる。
#[must_use]
pub struct Hold {
    shutdown: Shutdown,
    command: Option<Pid>,
}

/// 終了するときに、残っている処理を待つようにする。
pub fn init(cx: &mut App) {
    let shutdown = Shutdown::default();
    cx.set_global(shutdown.clone());
    // GPUI が `on_app_quit` の Future を待つのは 200 ミリ秒までなので、最初に進められたときに
    // 自分で止まって待つ。ウィンドウを片付けた後に進められるので、そこで落とされた言語サーバーと
    // シェルも待てる。
    cx.on_app_quit(move |_| {
        let shutdown = shutdown.clone();
        async move { shutdown.finish() }
    })
    .detach();
}

/// アプリの終了を待たせる一覧。[`init`] を呼んでいなければ、どこからも待たれないもの。
pub fn of(cx: &App) -> Shutdown {
    cx.try_global::<Shutdown>().cloned().unwrap_or_default()
}

impl Shutdown {
    /// 返した印を落とすまで、終了を待たせる。
    pub fn hold(&self) -> Hold {
        self.lock().held += 1;
        Hold {
            shutdown: self.clone(),
            command: None,
        }
    }

    /// [`hold`](Self::hold) に加えて、長引けばプロセスグループ `group` に SIGTERM を送る。
    pub fn hold_command(&self, group: Pid) -> Hold {
        let mut state = self.lock();
        state.held += 1;
        state.commands.push(group);
        drop(state);
        Hold {
            shutdown: self.clone(),
            command: Some(group),
        }
    }

    /// 印がすべて落ちるか、[`LIMIT`] が過ぎるまで待つ。
    pub fn finish(&self) {
        let started = Instant::now();
        if self.wait_until(started + COMMAND_GRACE) {
            return;
        }
        // SIGKILL は送らない。`git` は SIGTERM を受けるとロックや作りかけのクローンを消すが、
        // SIGKILL では残り、次の操作ができなくなる。
        for group in &self.lock().commands {
            kill_process_group(*group, Signal::TERM).ok();
        }
        self.wait_until(started + LIMIT);
    }

    /// 印がすべて落ちたかを返す。
    fn wait_until(&self, deadline: Instant) -> bool {
        let timeout = deadline.saturating_duration_since(Instant::now());
        let (state, _) = self
            .0
            .released
            .wait_timeout_while(self.lock(), timeout, |state| state.held > 0)
            .unwrap_or_else(PoisonError::into_inner);
        state.held == 0
    }

    /// 終了を待たせているものがないか。
    #[cfg(test)]
    pub fn is_idle(&self) -> bool {
        self.lock().held == 0
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut state = self.shutdown.lock();
        state.held -= 1;
        if let Some(command) = self.command
            && let Some(ix) = state.commands.iter().position(|group| *group == command)
        {
            state.commands.swap_remove(ix);
        }
        drop(state);
        self.shutdown.0.released.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Instant;

    use super::{LIMIT, Shutdown};

    #[test]
    fn finishing_waits_for_what_is_held() {
        let shutdown = Shutdown::default();
        let done = Arc::new(AtomicBool::new(false));
        let (go, wait) = mpsc::channel::<()>();
        let worker = thread::spawn({
            let (hold, done) = (shutdown.hold(), done.clone());
            move || {
                let _hold = hold;
                wait.recv().unwrap();
                done.store(true, Ordering::SeqCst);
            }
        });
        go.send(()).unwrap();

        shutdown.finish();

        assert!(done.load(Ordering::SeqCst));
        worker.join().unwrap();
    }

    #[test]
    fn finishing_gives_up_on_what_never_ends() {
        let shutdown = Shutdown::default();
        let _hold = shutdown.hold();
        let started = Instant::now();

        shutdown.finish();

        assert!(started.elapsed() >= LIMIT);
    }
}

//! GPUI の外のスレッドやプロセスから届く結果を、テストで待つ道具。

use std::time::{Duration, Instant};

use gpui_kit::TestAppContext;

/// 条件を待つ上限。負荷の高い環境でも失敗しないように長くする（満たせばすぐ先へ進む）。
pub const TIMEOUT: Duration = Duration::from_secs(30);

/// `done` が成り立つまで、バックグラウンドの処理を進めながら待つ。待ちきれなければ、
/// 呼び出した場所を示して失敗する。
#[track_caller]
pub fn wait_until(cx: &mut TestAppContext, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    cx.executor().allow_parking();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        cx.run_until_parked();
        if done(cx) {
            break;
        }
        assert!(Instant::now() < deadline, "条件を待ちきれません");
        std::thread::sleep(Duration::from_millis(10));
    }
    // 失敗の通知など、後始末を済ませる。
    cx.run_until_parked();
}

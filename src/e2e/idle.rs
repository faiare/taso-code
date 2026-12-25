//! 何もしていないときに、アプリが自分から動き続けないこと。
//!
//! 起動したアプリの CPU を測るテスト（`tests/perf`）は、ウィンドウが隠れていると描き直しを
//! 見逃す。ここでは、繰り返すタイマーと、次のフレームを待つ処理が残っていないことを確かめる。
//! 例外は、フォーカスのあるエディタのカーソルの点滅だけ。

use gpui_kit::{TestAppContext, VisualTestContext, Window};

use super::{Dir, Win, open_file, open_trusted, secondary, start};

/// これだけタイマーとフレームを進めても終わらなければ、繰り返しているとみなす。
/// 保存の待ちや、動きの終わりのような一度きりのものは、この間に終わる。
const ROUNDS: usize = 100;

/// 次のフレームを待つ処理と、次のタイマーまでの時計を 1 回ぶん進める。どちらもなければ `false`。
fn step(cx: &mut TestAppContext) -> bool {
    cx.run_until_parked();
    let mut callbacks = 0;
    for handle in cx.windows() {
        callbacks += Win(handle).frame(cx, Window::simulate_next_frame);
    }
    cx.run_until_parked();
    let timer = cx
        .executor()
        .dispatcher()
        .as_test()
        .expect("test dispatcher")
        .advance_clock_to_next_timer();
    callbacks > 0 || timer
}

/// タイマーと次のフレームを待つ処理をすべて進め、尽きるかどうかを返す。
fn becomes_idle(cx: &mut TestAppContext) -> bool {
    (0..ROUNDS).any(|_| !step(cx))
}

#[gpui_kit::test]
fn nothing_keeps_running_while_the_project_is_left_alone(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("note.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    // フォーカスを失った知らせは、アクティブなウィンドウにしか届かない。テストのウィンドウは
    // 自分からはアクティブにならないので、利用者が使っているときと同じにする。
    window.frame(cx, |window, _| window.activate_window());
    window.wait_label(cx, "branch", "main");
    window.wait_for_label(cx, "Add files");
    assert!(becomes_idle(cx), "開いただけのプロジェクト");
    // フォーカスのあるエディタは、カーソルを点滅させる。
    open_file(cx, window, &project, "note.txt");
    assert!(!becomes_idle(cx), "点滅を見つけられない");

    // フォーカスを移せば、タブが残っていても止まる。
    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    assert!(becomes_idle(cx), "ターミナルに移った後");

    VisualTestContext::from_window(window.0, cx).deactivate_window();
    assert!(becomes_idle(cx), "アクティブでないプロジェクト");

    window.frame(cx, |window, _| window.activate_window());
    assert!(becomes_idle(cx), "アクティブに戻したプロジェクト");

    window.click(cx, &project.tab("note.txt"));
    window.wait_gone(cx, &project.tab("note.txt"));
    window.press(cx, &secondary("w"));
    super::wait_for(cx, "ウェルカム画面", |cx| {
        super::welcome_window(cx).is_some()
    });
    assert!(becomes_idle(cx), "ウェルカム画面");
}

#[gpui_kit::test]
fn nothing_keeps_running_while_the_settings_are_open(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = super::open_welcome(cx);
    welcome.press(cx, &secondary(","));
    super::wait_for(cx, "設定のウィンドウ", |cx| cx.windows().len() == 2);
    assert!(becomes_idle(cx), "設定の画面");
}

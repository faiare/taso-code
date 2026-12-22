//! 未保存の変更があるまま、ウィンドウを閉じる・終了する流れ。

use gpui_kit::TestAppContext;

use super::{
    Dir, Win, open_file, open_trusted, secondary, start, wait_for, wait_for_project_window,
    welcome_window,
};

#[gpui_kit::test]
fn closing_a_window_with_unsaved_changes_can_cancel_save_or_discard(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("note.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "note.txt");
    window.input(cx, "two ");

    assert!(!window.request_close(cx));
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "save");
    assert!(window.is_open(cx));
    assert_eq!(project.read("note.txt"), "one\n");

    // 取り消した後も、未保存のままなのでもう一度尋ねる。
    assert!(!window.request_close(cx));
    window.click(cx, "save");

    wait_for(cx, "保存して閉じるの", |cx| {
        !window.is_open(cx) && welcome_window(cx).is_some()
    });
    assert_eq!(project.read("note.txt"), "two one\n");

    // ウェルカム画面から開き直して、今度は保存せずに閉じる。
    let welcome = welcome_window(cx).expect("welcome window");
    let before = cx.windows();
    welcome.click(cx, &project.path.display().to_string());
    let window = wait_for_project_window(cx, &before);
    open_file(cx, window, &project, "note.txt");
    window.input(cx, "three ");

    assert!(!window.request_close(cx));
    window.click(cx, "discard");

    wait_for(cx, "保存せずに閉じるの", |cx| {
        !window.is_open(cx) && welcome_window(cx).is_some()
    });
    assert_eq!(project.read("note.txt"), "two one\n");
}

/// 終了の確認を出しているウィンドウ。
#[track_caller]
fn asking_window(cx: &mut TestAppContext) -> Win {
    wait_for(cx, "終了の確認", |cx| {
        cx.windows().into_iter().any(|w| Win(w).has(cx, "save"))
    });
    let asking = cx.windows().into_iter().find(|w| Win(*w).has(cx, "save"));
    Win(asking.expect("asking window"))
}

#[gpui_kit::test]
fn quitting_with_unsaved_changes_asks_and_saves_every_window(cx: &mut TestAppContext) {
    let alpha = Dir::with_files(&[("note.txt", "alpha\n")]);
    let beta = Dir::with_files(&[("note.txt", "beta\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let first = open_trusted(cx, &alpha.path);
    open_file(cx, first, &alpha, "note.txt");
    first.input(cx, "1 ");

    // 未保存のウィンドウが 1 つでも、キーを打ったそのウィンドウで尋ねる。
    first.press(cx, &secondary("q"));
    first.click(cx, "cancel");
    first.wait_dialog_closed(cx, "save");

    let second = open_trusted(cx, &beta.path);
    open_file(cx, second, &beta, "note.txt");
    second.input(cx, "2 ");

    second.press(cx, &secondary("q"));
    let asking = asking_window(cx);
    asking.click(cx, "cancel");
    asking.wait_dialog_closed(cx, "save");
    assert_eq!(alpha.read("note.txt"), "alpha\n");
    assert_eq!(beta.read("note.txt"), "beta\n");

    second.press(cx, &secondary("q"));
    asking_window(cx).click(cx, "save");

    wait_for(cx, "すべて保存するの", |_| {
        alpha.read("note.txt") == "1 alpha\n" && beta.read("note.txt") == "2 beta\n"
    });
    // テストの環境は終了しても動き続けるので、終了が決まったことは、最後のウィンドウを閉じても
    // ウェルカム画面に戻らないことで確かめる。
    for window in [first, second] {
        assert!(window.request_close(cx));
        window.frame(cx, |window, _| window.remove_window());
        cx.run_until_parked();
    }
    assert_eq!(cx.windows(), []);
}

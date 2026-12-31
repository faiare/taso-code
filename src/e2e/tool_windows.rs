//! ツールウィンドウのアイコンを、右クリックのメニューで隠す・移すことと、「…」から戻すこと。

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{Bounds, MouseButton, Pixels, TestAppContext};

use super::splits::act;
use super::{
    Dir, Win, element_id, open_file, open_trusted, start, wait_for, wait_for_project_window,
};
use crate::windows::{self, ToggleProject};

/// `strip` の列にある、ツールウィンドウ `key` のアイコンの場所。
fn icon(
    cx: &mut TestAppContext,
    window: Win,
    strip: &'static str,
    key: &'static str,
) -> Option<Bounds<Pixels>> {
    window.frame(cx, |window, _| {
        // `within` は、ない範囲を指すと失敗するので、要素の道筋で探す。
        let path = [element_id(strip), element_id(key), element_id("toggle")];
        window
            .elements()
            .iter()
            .find(|element| path.iter().all(|id| element.path().contains(id)))
            .map(gpui_kit::test::ElementSnapshot::bounds)
    })
}

/// ツールウィンドウ `key` のアイコンが、どちらかの列に出るまで待つ。
#[track_caller]
fn wait_icon(cx: &mut TestAppContext, window: Win, key: &'static str) {
    wait_for(cx, &format!("「{key}」のアイコン"), |cx| {
        !is_hidden(cx, window, key)
    });
}

/// どちらの列にも、ツールウィンドウ `key` のアイコンがないか。
fn is_hidden(cx: &mut TestAppContext, window: Win, key: &'static str) -> bool {
    icon(cx, window, "left-strip", key).is_none() && icon(cx, window, "right-strip", key).is_none()
}

/// ツールウィンドウ `key` のアイコンを右クリックして、メニューの `item` を選ぶ。
#[track_caller]
fn choose(cx: &mut TestAppContext, window: Win, key: &'static str, item: &str) {
    wait_icon(cx, window, key);
    window.frame(cx, |window, cx| {
        let at = window.within(key).find("toggle").bounds().center();
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    });
    cx.run_until_parked();
    choose_in_menu(cx, window, item);
}

/// 開いているメニューの `item` を押す。
#[track_caller]
fn choose_in_menu(cx: &mut TestAppContext, window: Win, item: &str) {
    wait_for(cx, &format!("メニューの「{item}」"), |cx| {
        window.frame(cx, |window, _| {
            window.try_find(element_id("popup-menu")).is_some()
                && !window
                    .within("popup-menu")
                    .find_all_by_label(item)
                    .is_empty()
        })
    });
    window.frame(cx, |window, cx| {
        let position = window
            .within("popup-menu")
            .find_by_label(item)
            .bounds()
            .center();
        window.pointer_down(position, MouseButton::Left, cx);
        window.pointer_up(position, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

/// 「…」のメニューから、`name` のツールウィンドウを戻す。
#[track_caller]
fn show_again(cx: &mut TestAppContext, window: Win, name: &str) {
    window.click(cx, "hidden-tools");
    choose_in_menu(cx, window, name);
}

#[gpui_kit::test]
fn icons_are_hidden_from_their_menu_and_come_back_from_the_overflow_button(
    cx: &mut TestAppContext,
) {
    let project = Dir::with_files(&[("a.txt", "aaa\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait(cx, &project.row("a.txt"));
    assert!(!window.has(cx, "hidden-tools"));
    let problems = icon(cx, window, "left-strip", "problems").expect("問題のアイコン");

    // 開いているものは閉じる。
    assert!(window.tool_open(cx, "project"));
    choose(cx, window, "project", "非表示");
    wait_for(cx, "ツリーが閉じるの", |cx| {
        is_hidden(cx, window, "project") && !window.has(cx, &project.row("a.txt"))
    });
    window.wait(cx, "hidden-tools");

    // 右の列や下パネルのものも、同じ「…」に入る。
    choose(cx, window, "notifications", "非表示");
    choose(cx, window, "problems", "非表示");
    wait_for(cx, "アイコンが消えるの", |cx| {
        is_hidden(cx, window, "notifications") && is_hidden(cx, window, "problems")
    });

    // 戻すと元の位置に出る。開閉は変えない。
    show_again(cx, window, "問題");
    wait_for(cx, "問題のアイコンが戻るの", |cx| {
        icon(cx, window, "left-strip", "problems") == Some(problems)
    });
    assert!(!window.tool_open(cx, "problems"));
    assert!(window.has(cx, "hidden-tools"));

    // 隠していても開ける。アイコンは隠れたまま。
    act(cx, window, ToggleProject);
    window.wait(cx, &project.row("a.txt"));
    assert!(is_hidden(cx, window, "project"));

    // 開いているものを戻しても、開いたまま。
    show_again(cx, window, "プロジェクト");
    wait_icon(cx, window, "project");
    assert!(window.tool_open(cx, "project"));
    assert!(window.has(cx, &project.row("a.txt")));

    show_again(cx, window, "通知");
    wait_for(cx, "通知が右の列に戻るの", |cx| {
        icon(cx, window, "right-strip", "notifications").is_some()
    });
    assert!(!window.tool_open(cx, "notifications"));
    window.wait_gone(cx, "hidden-tools");
}

#[gpui_kit::test]
fn icons_are_moved_to_the_end_of_another_side_from_their_menu(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "aaa\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait(cx, &project.row("a.txt"));

    // 今ある辺の項目は無効。効くと、同じ辺の末尾へ並び替わる。
    let before = icon(cx, window, "left-strip", "project");
    choose(cx, window, "project", "左へ移動");
    window.press(cx, "escape");
    wait_for(cx, "メニューが閉じるの", |cx| {
        !window.has(cx, "popup-menu")
    });
    assert_eq!(icon(cx, window, "left-strip", "project"), before);

    // 開いていたものは、移した先でも開いたまま。
    choose(cx, window, "project", "右へ移動");
    wait_for(cx, "右の列の末尾に並ぶの", |cx| {
        let notifications = icon(cx, window, "right-strip", "notifications");
        let moved = icon(cx, window, "right-strip", "project");
        notifications
            .zip(moved)
            .is_some_and(|(above, below)| above.bottom() <= below.top())
    });
    assert!(icon(cx, window, "left-strip", "project").is_none());
    assert!(window.tool_open(cx, "project"));
    assert!(window.has(cx, &project.row("a.txt")));

    // 下パネルのアイコンは、左の列の下側にある。左へ移すと、上の区画の末尾に並ぶ。
    choose(cx, window, "problems", "左へ移動");
    wait_for(cx, "左の区画の末尾に並ぶの", |cx| {
        let bookmarks = icon(cx, window, "left-strip", "bookmarks");
        let moved = icon(cx, window, "left-strip", "problems");
        let git = icon(cx, window, "left-strip", "git");
        bookmarks
            .zip(moved)
            .zip(git)
            .is_some_and(|((above, moved), below)| {
                above.bottom() <= moved.top() && moved.bottom() < below.top()
            })
    });
    assert!(!window.tool_open(cx, "problems"));

    choose(cx, window, "problems", "下へ移動");
    wait_for(cx, "下の区画の末尾に並ぶの", |cx| {
        let todo = icon(cx, window, "left-strip", "todo");
        let moved = icon(cx, window, "left-strip", "problems");
        todo.zip(moved)
            .is_some_and(|(above, below)| above.bottom() <= below.top())
    });
}

#[gpui_kit::test]
fn hiding_the_focused_tool_window_returns_the_keys_to_the_editor(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "aaa\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    // ツリーにフォーカスを移す。
    window.click(cx, &project.row("a.txt"));
    assert_eq!(window.editor_text(cx), None);

    choose(cx, window, "project", "非表示");
    window.wait_gone(cx, &project.row("a.txt"));
    window.wait_editor(cx, "aaa\n");
    window.input(cx, "x");
    window.wait_editor(cx, "xaaa\n");
}

#[gpui_kit::test]
fn hidden_and_moved_icons_are_restored_when_the_project_is_reopened(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let project = Dir::with_files(&[("a.txt", "aaa\n")]);
    let data = Dir::empty();
    start(first, &data.path);
    let window = open_trusted(first, &project.path);
    window.wait(first, &project.row("a.txt"));
    choose(first, window, "problems", "非表示");
    choose(first, window, "commit", "右へ移動");
    choose(first, window, "project", "非表示");
    window.wait_gone(first, &project.row("a.txt"));
    // 隠したまま開いたものは、開いた状態も残る。
    act(first, window, ToggleProject);
    window.wait(first, &project.row("a.txt"));
    first.quit();

    start(second, &data.path);
    second
        .update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(second, &[]);
    window.wait(second, &project.row("a.txt"));
    window.wait(second, "hidden-tools");
    assert!(is_hidden(second, window, "problems"));
    assert!(is_hidden(second, window, "project"));
    assert!(icon(second, window, "right-strip", "commit").is_some());

    show_again(second, window, "問題");
    wait_for(second, "問題のアイコンが戻るの", |cx| {
        icon(cx, window, "left-strip", "problems").is_some()
    });
}

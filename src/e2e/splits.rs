//! エディタを左右・上下に分割して、別々のファイルを並べて編集する流れ。

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{Action, Bounds, MouseButton, Pixels, Point, TestAppContext, point, px};

use super::settings::open_settings;
use super::{
    Dir, Win, element_id, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window, wait_for_watcher,
};
use crate::editor_tabs::{MoveTabToNextSplit, SplitDown, SplitRight};
use crate::settings::Settings;
use crate::windows::{self, CloseProject};

const FILES: &[(&str, &str)] = &[("a.txt", "aaa\n"), ("b.txt", "bbb\n"), ("c.txt", "ccc\n")];

pub(super) fn act(cx: &mut TestAppContext, window: Win, action: impl Action) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(action), cx);
    });
    cx.run_until_parked();
}

/// `name` のタブの、閉じるボタンの場所。
#[track_caller]
pub(super) fn tab(cx: &mut TestAppContext, window: Win, dir: &Dir, name: &str) -> Bounds<Pixels> {
    let id = dir.tab(name);
    window.wait(cx, &id);
    window.frame(cx, |window, _| window.find(element_id(&id)).bounds())
}

/// `from` で押し、`to` まで動かして離す。
pub(super) fn drag(cx: &mut TestAppContext, window: Win, from: Point<Pixels>, to: Point<Pixels>) {
    window.frame(cx, |window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
    });
    // ドラッグは、少し動かしたところで始まる。
    for at in [
        from + point(px(12.), px(0.)),
        to - point(px(1.), px(0.)),
        to,
    ] {
        window.frame(cx, |window, cx| {
            window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at,
                    pressed_button: Some(MouseButton::Left),
                    ..Default::default()
                }),
                cx,
            );
        });
    }
    window.frame(cx, |window, cx| {
        window.pointer_up(to, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

/// `files` のあるプロジェクトを開き、`a.txt` の右に `b.txt` を並べる。
fn side_by_side(cx: &mut TestAppContext) -> (Dir, Dir, Win) {
    let project = Dir::with_files(FILES);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    act(cx, window, SplitRight);
    open_file(cx, window, &project, "b.txt");
    (project, data, window)
}

#[gpui_kit::test]
fn files_are_edited_side_by_side_and_the_split_closes_with_its_last_tab(cx: &mut TestAppContext) {
    let (project, _data, window) = side_by_side(cx);
    let (a, b) = (
        tab(cx, window, &project, "a.txt"),
        tab(cx, window, &project, "b.txt"),
    );
    assert_eq!(a.top(), b.top());
    assert!(a.right() < b.left(), "{a:?} {b:?}");

    window.input(cx, "B");
    window.press(cx, "alt-tab");
    window.wait_editor(cx, "aaa\n");
    window.input(cx, "A");
    // どちらも、自分のファイルに保存される。
    wait_for(cx, "自動保存", |_| {
        project.read("a.txt") == "Aaaa\n" && project.read("b.txt") == "Bbbb\n"
    });

    // 新しいファイルは、最後に使った左に開く。
    open_file(cx, window, &project, "c.txt");
    let c = tab(cx, window, &project, "c.txt");
    let b = tab(cx, window, &project, "b.txt");
    assert!(c.right() < b.left(), "{c:?} {b:?}");

    window.press(cx, &secondary("w"));
    window.wait_editor(cx, "Aaaa\n");
    window.press(cx, &secondary("w"));
    // 左の最後のタブを閉じると、右だけが残って広がる。
    window.wait_editor(cx, "Bbbb\n");
    let b = tab(cx, window, &project, "b.txt");
    assert_eq!(b.top(), a.top());
    assert!(b.left() < a.right() + px(1.), "{b:?} {a:?}");
    window.press(cx, "alt-tab");
    window.wait_editor(cx, "Bbbb\n");
    window.press(cx, &secondary("w"));
    window.wait_gone(cx, &project.tab("b.txt"));
    assert!(window.is_open(cx));
}

#[gpui_kit::test]
fn a_file_open_in_the_other_split_is_shown_there_with_a_single_content(cx: &mut TestAppContext) {
    let (project, _data, window) = side_by_side(cx);
    window.press(cx, "alt-shift-tab");
    window.wait_editor(cx, "aaa\n");
    window.input(cx, "1");
    window.press(cx, "alt-tab");
    window.wait_editor(cx, "bbb\n");

    // 右を使っているときに `a.txt` を開くと、右にもう 1 つ開かずに、左へ移る。
    window.double_click(cx, &project.row("a.txt"));
    window.wait_editor(cx, "1aaa\n");
    // 同じ ID が 2 つあれば、探すところで失敗する。
    assert!(window.has(cx, &project.tab("a.txt")));
    window.input(cx, "2");
    window.wait_editor(cx, "12aaa\n");
    wait_for(cx, "自動保存", |_| project.read("a.txt") == "12aaa\n");
    // 取り消しの履歴も 1 つ。
    let undo = secondary("z");
    wait_for(cx, "すべて取り消すの", |cx| {
        window.press(cx, &undo);
        window.editor_text(cx).as_deref() == Some("aaa\n")
    });
    assert!(window.has(cx, &project.tab("b.txt")));
}

#[gpui_kit::test]
fn clicking_a_split_decides_where_files_open(cx: &mut TestAppContext) {
    let (project, _data, window) = side_by_side(cx);
    let a = tab(cx, window, &project, "a.txt");
    // 左のエディタの中を押す。
    let inside = point(a.left(), a.bottom() + px(60.));
    window.frame(cx, |window, cx| {
        window.pointer_down(inside, MouseButton::Left, cx);
        window.pointer_up(inside, MouseButton::Left, cx);
    });
    cx.run_until_parked();
    window.wait_editor(cx, "aaa\n");
    // ツリーのクリックは、フォーカスを移さずに左へ開く。
    window.click(cx, &project.row("c.txt"));
    let c = tab(cx, window, &project, "c.txt");
    let b = tab(cx, window, &project, "b.txt");
    assert!(c.right() < b.left(), "{c:?} {b:?}");
}

#[gpui_kit::test]
fn tabs_move_to_the_other_split_by_action_and_by_drag(cx: &mut TestAppContext) {
    let (project, _data, window) = side_by_side(cx);
    window.press(cx, "alt-tab");
    open_file(cx, window, &project, "c.txt");
    act(cx, window, MoveTabToNextSplit);
    window.wait_editor(cx, "ccc\n");
    let b = tab(cx, window, &project, "b.txt");
    let c = tab(cx, window, &project, "c.txt");
    assert!(b.right() < c.left(), "{b:?} {c:?}");

    // `c.txt` を、左の `a.txt` の前に落とす（閉じるボタンの左が、タブの名前）。
    let a = tab(cx, window, &project, "a.txt");
    let name = |tab: Bounds<Pixels>| point(tab.left() - px(16.), tab.center().y);
    drag(cx, window, name(c), name(a) - point(px(16.), px(0.)));
    window.wait_editor(cx, "ccc\n");
    let (a, b, c) = (
        tab(cx, window, &project, "a.txt"),
        tab(cx, window, &project, "b.txt"),
        tab(cx, window, &project, "c.txt"),
    );
    assert!(c.right() < a.left(), "{c:?} {a:?}");
    assert!(a.right() < b.left(), "{a:?} {b:?}");

    // 残った 1 つも移すと、分割が閉じる。
    drag(cx, window, name(b), name(a));
    let b = tab(cx, window, &project, "b.txt");
    window.press(cx, "alt-tab");
    window.wait_editor(cx, "bbb\n");
    assert!((b.left() - a.left()).abs() < px(200.), "{a:?} {b:?}");
}

#[gpui_kit::test]
fn the_split_its_divider_and_its_tabs_are_restored(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let (project, data, window) = side_by_side(first);
    act(first, window, SplitDown);
    open_file(first, window, &project, "c.txt");
    let c = tab(first, window, &project, "c.txt");
    let b = tab(first, window, &project, "b.txt");
    assert!(b.bottom() < c.top(), "{b:?} {c:?}");

    // 左右の境界を、左へ動かす。
    let divider = window.frame(first, |window, _| {
        // 番号は復元のたびに変わるので、いちばん左の分割を探す。
        let panes = (0_u64..20).filter_map(|id| window.try_find(("editor-pane", id)));
        let pane = panes
            .map(|pane| pane.bounds())
            .min_by(|a, b| a.left().as_f32().total_cmp(&b.left().as_f32()))
            .expect("分割");
        point(pane.right() - px(1.), pane.center().y)
    });
    drag(first, window, divider, divider - point(px(120.), px(0.)));
    let moved = tab(first, window, &project, "b.txt");
    assert!(moved.left() < b.left() - px(60.), "{b:?} {moved:?}");
    window.press(first, "alt-tab");
    window.wait_editor(first, "aaa\n");
    first.quit();

    start(second, &data.path);
    second
        .update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(second, &[]);
    let restored: Vec<_> = ["a.txt", "b.txt", "c.txt"]
        .into_iter()
        .map(|name| tab(second, window, &project, name))
        .collect();
    assert!(restored[0].right() < restored[1].left(), "{restored:?}");
    assert!(restored[1].bottom() < restored[2].top(), "{restored:?}");
    assert!(
        (restored[1].left() - moved.left()).abs() < px(2.),
        "{moved:?} {restored:?}"
    );
    // 見えているものは、どれも読んである。使っていたのは左。
    open_file(second, window, &project, "a.txt");
    window.press(second, "alt-tab");
    window.wait_editor(second, "bbb\n");
    window.press(second, "alt-tab");
    window.wait_editor(second, "ccc\n");
}

#[gpui_kit::test]
fn unsaved_changes_in_every_split_are_kept_when_closing(cx: &mut TestAppContext) {
    let (project, _data, window) = side_by_side(cx);
    window.input(cx, "B");
    window.press(cx, "alt-tab");
    window.input(cx, "A");
    // 外で書き換えられたので、自動では保存できない。
    project.write("b.txt", "outside\n");

    assert!(!window.request_close(cx));
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "save");
    assert_eq!(project.read("a.txt"), "Aaaa\n");
    assert_eq!(project.read("b.txt"), "outside\n");
    assert!(window.is_open(cx));

    // もう一方の分割にあっても、保存を選べば残る。
    act(cx, window, CloseProject);
    window.click(cx, "save");
    wait_for(cx, "ウィンドウが閉じるの", |cx| {
        !window.is_open(cx)
    });
    assert_eq!(project.read("b.txt"), "Bbbb\n");
}

#[gpui_kit::test]
fn changes_outside_reach_the_file_in_the_unused_split(cx: &mut TestAppContext) {
    let (project, _data, window) = side_by_side(cx);
    wait_for_watcher(cx, window, &project);
    project.write("a.txt", "outside\n");
    // 右を使ったまま、左が読み直される。
    window.wait_editor(cx, "bbb\n");
    wait_for(cx, "読み直すの", |cx| {
        window.press(cx, "alt-tab");
        window.editor_text(cx).as_deref() == Some("outside\n")
    });
}

#[gpui_kit::test]
fn each_split_has_its_own_preview_tab(cx: &mut TestAppContext) {
    let (project, _data, window) = side_by_side(cx);
    let settings = open_settings(cx, window);
    settings.click(cx, "preview-tabs");
    cx.update(|cx| assert!(Settings::opens_preview_tabs(cx)));
    project.write("d.txt", "ddd\n");
    window.wait(cx, &project.row("d.txt"));

    window.click(cx, &project.row("c.txt"));
    window.wait_for_label(cx, "c.txt、仮のタブ");
    let a = tab(cx, window, &project, "a.txt");
    let inside = point(a.left(), a.bottom() + px(60.));
    window.frame(cx, |window, cx| {
        window.pointer_down(inside, MouseButton::Left, cx);
        window.pointer_up(inside, MouseButton::Left, cx);
    });
    cx.run_until_parked();
    window.click(cx, &project.row("d.txt"));
    window.wait_for_label(cx, "d.txt、仮のタブ");
    // 左の仮のタブは、右の仮のタブを置き換えない。
    assert!(window.has_label(cx, "c.txt、仮のタブ"));
}

#[gpui_kit::test]
fn an_empty_split_is_closed_by_the_close_key(cx: &mut TestAppContext) {
    let project = Dir::with_files(FILES);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    act(cx, window, SplitRight);
    window.wait_for_label(cx, "a.txt");
    assert_eq!(window.editor_text(cx), None);

    window.press(cx, &secondary("w"));
    window.wait_editor(cx, "aaa\n");
    assert!(window.has(cx, &project.tab("a.txt")));
}

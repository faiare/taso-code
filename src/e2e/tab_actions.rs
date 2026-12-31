//! タブの操作（切り替えのキー・右クリックのメニュー・ドラッグによる分割と移動）。

use std::fs;

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{Bounds, MouseButton, Pixels, Point, TestAppContext, point, px};

use super::files::open_single;
use super::splits::{act, drag, tab};
use super::{
    Dir, Win, element_id, open_file, open_trusted, start, wait_for, wait_for_project_window,
};
use crate::editor_tabs::SplitRight;
use crate::windows;

const FILES: &[(&str, &str)] = &[
    ("a.txt", "aaa\n"),
    ("b.txt", "bbb\n"),
    ("c.txt", "ccc\n"),
    ("d.txt", "ddd\n"),
];

/// 次のタブと前のタブの、OS ごとのキー（Ctrl+Tab のほか）。
fn os_keys() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") {
        ("cmd-shift-]", "cmd-shift-[")
    } else {
        ("ctrl-pagedown", "ctrl-pageup")
    }
}

/// `names` を順に開いたプロジェクト。最後のものが前面。
fn project_with_tabs(cx: &mut TestAppContext, names: &[&str]) -> (Dir, Dir, Win) {
    let project = Dir::with_files(FILES);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    for name in names {
        open_file(cx, window, &project, name);
    }
    (project, data, window)
}

/// タブの名前のところ（閉じるボタンの左）。
fn name_of(tab: Bounds<Pixels>) -> Point<Pixels> {
    point(tab.left() - px(16.), tab.center().y)
}

/// `name` のタブを右クリックして、メニューの `item` を選ぶ。
#[track_caller]
fn choose(cx: &mut TestAppContext, window: Win, dir: &Dir, name: &str, item: &str) {
    let at = name_of(tab(cx, window, dir, name));
    window.frame(cx, |window, cx| {
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    });
    cx.run_until_parked();
    // 同じ名前のボタン（タブの閉じるなど）があるので、メニューの中を探す。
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

/// `names` のタブだけが、この順に左から並ぶのを待つ。
#[track_caller]
fn wait_tabs(cx: &mut TestAppContext, window: Win, dir: &Dir, names: &[&str]) {
    wait_for(cx, &format!("タブが {names:?} になるの"), |cx| {
        let mut shown: Vec<_> = FILES
            .iter()
            .filter_map(|(name, _)| {
                let id = dir.tab(name);
                window.frame(cx, |window, _| {
                    let bounds = window.try_find(element_id(&id))?.bounds();
                    Some((bounds.left(), *name))
                })
            })
            .collect();
        shown.sort_by(|a, b| a.0.as_f32().total_cmp(&b.0.as_f32()));
        shown
            .iter()
            .map(|(_, name)| *name)
            .eq(names.iter().copied())
    });
}

/// 分割の場所。分割していなければ空。
fn panes(cx: &mut TestAppContext, window: Win) -> Vec<Bounds<Pixels>> {
    window.frame(cx, |window, _| {
        (0_u64..40)
            .filter_map(|id| window.try_find(("editor-pane", id)))
            .map(|pane| pane.bounds())
            .collect()
    })
}

/// `name` のタブをドラッグし、分割の中身（左から、同じ左端なら上から）を見て決めた所に離す。
#[track_caller]
fn drag_into(
    cx: &mut TestAppContext,
    window: Win,
    dir: &Dir,
    name: &str,
    to: impl FnOnce(&[Bounds<Pixels>]) -> Point<Pixels>,
) {
    let from = name_of(tab(cx, window, dir, name));
    window.frame(cx, |window, cx| {
        window.pointer_down(from, MouseButton::Left, cx);
    });
    let move_to = |cx: &mut TestAppContext, at: Point<Pixels>| {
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
    };
    move_to(cx, from + point(px(12.), px(0.)));
    // 中身の受け口は、ドラッグの間だけある。
    let mut zones: Vec<Bounds<Pixels>> = window.frame(cx, |window, _| {
        (0_u64..40)
            .filter_map(|id| window.try_find(("pane-drop", id)))
            .map(|zone| zone.bounds())
            .collect()
    });
    zones.sort_by(|a, b| {
        (a.left().as_f32(), a.top().as_f32())
            .partial_cmp(&(b.left().as_f32(), b.top().as_f32()))
            .expect("座標")
    });
    let to = to(&zones);
    move_to(cx, to - point(px(1.), px(0.)));
    move_to(cx, to);
    window.frame(cx, |window, cx| {
        window.pointer_up(to, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

/// `bounds` の中の、左上から幅と高さの割合で指す点。
fn within(bounds: Bounds<Pixels>, x: f32, y: f32) -> Point<Pixels> {
    bounds.origin + point(bounds.size.width * x, bounds.size.height * y)
}

#[gpui_kit::test]
fn the_tab_keys_go_around_the_tabs_from_the_editor_and_from_the_tree(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt", "b.txt", "c.txt"]);
    let (next, previous) = os_keys();
    for (next, previous) in [("ctrl-tab", "ctrl-shift-tab"), (next, previous)] {
        // 右端の次は左端、左端の前は右端。
        window.press(cx, next);
        window.wait_editor(cx, "aaa\n");
        window.press(cx, previous);
        window.wait_editor(cx, "ccc\n");
        window.press(cx, previous);
        window.wait_editor(cx, "bbb\n");
        window.press(cx, next);
        window.wait_editor(cx, "ccc\n");
    }

    for (key, expected) in [("ctrl-tab", "aaa\n"), ("ctrl-shift-tab", "bbb\n")] {
        // エディタにフォーカスがあるときのツリーのクリックは、`c.txt` を前面にして、ツリーに移る。
        window.click(cx, &project.row("c.txt"));
        assert_eq!(window.editor_text(cx), None);
        window.press(cx, key);
        window.wait_editor(cx, expected);
    }
}

#[gpui_kit::test]
fn control_tab_in_a_running_terminal_leaves_the_editor_tabs_alone(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt", "b.txt"]);
    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    window.input(cx, "unset HISTFILE; : > ready; cat > typed; mv typed done");
    window.press(cx, "enter");
    wait_for(cx, "読む用意", |_| project.join("ready").exists());

    window.press(cx, "ctrl-tab");
    window.input(cx, "x");
    window.press(cx, "enter");
    window.press(cx, "ctrl-d");
    // 打った文字はターミナルに届き続ける。
    wait_for(cx, "プログラムが読み終わるの", |_| {
        project.join("done").exists()
    });
    assert!(fs::read(project.join("done")).unwrap().ends_with(b"x\n"));

    window.press(cx, "alt-f12");
    window.wait_gone(cx, "new-terminal");
    window.wait_editor(cx, "bbb\n");
}

#[gpui_kit::test]
fn the_tab_keys_work_in_a_window_of_single_files(cx: &mut TestAppContext) {
    let files = Dir::with_files(FILES);
    let data = Dir::empty();
    start(cx, &data.path);
    open_single(cx, &files, "a.txt");
    let window = open_single(cx, &files, "b.txt");
    let (next, previous) = os_keys();
    for (next, previous) in [("ctrl-tab", "ctrl-shift-tab"), (next, previous)] {
        window.press(cx, next);
        window.wait_editor(cx, "aaa\n");
        window.press(cx, previous);
        window.wait_editor(cx, "bbb\n");
    }
}

#[gpui_kit::test]
fn the_tab_menu_closes_tabs_relative_to_the_right_clicked_one(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt", "b.txt", "c.txt", "d.txt"]);

    // 前面でないタブを閉じても、前面は変わらない。
    choose(cx, window, &project, "b.txt", "閉じる");
    wait_tabs(cx, window, &project, &["a.txt", "c.txt", "d.txt"]);
    window.wait_editor(cx, "ddd\n");

    choose(cx, window, &project, "c.txt", "右側を閉じる");
    wait_tabs(cx, window, &project, &["a.txt", "c.txt"]);
    window.wait_editor(cx, "ccc\n");

    open_file(cx, window, &project, "d.txt");
    choose(cx, window, &project, "c.txt", "ほかを閉じる");
    wait_tabs(cx, window, &project, &["c.txt"]);
    window.wait_editor(cx, "ccc\n");

    // 前面でないタブを残すと、それが前面になる。
    open_file(cx, window, &project, "a.txt");
    open_file(cx, window, &project, "b.txt");
    choose(cx, window, &project, "a.txt", "ほかを閉じる");
    wait_tabs(cx, window, &project, &["a.txt"]);
    window.wait_editor(cx, "aaa\n");

    // 左に `a.txt`、右に `b.txt`・`c.txt`。閉じるのは、同じ分割のタブだけ。
    act(cx, window, SplitRight);
    open_file(cx, window, &project, "b.txt");
    open_file(cx, window, &project, "c.txt");
    choose(cx, window, &project, "b.txt", "ほかを閉じる");
    wait_tabs(cx, window, &project, &["a.txt", "b.txt"]);
    open_file(cx, window, &project, "c.txt");
    choose(cx, window, &project, "b.txt", "すべて閉じる");
    wait_tabs(cx, window, &project, &["a.txt"]);
    window.wait_editor(cx, "aaa\n");
    wait_for(cx, "分割が閉じるの", |cx| {
        panes(cx, window).is_empty()
    });
}

#[gpui_kit::test]
fn closing_from_the_tab_menu_keeps_unsaved_changes(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt", "b.txt"]);
    window.input(cx, "B");
    // 時計を進めずに閉じるので、自動保存はまだ起きていない。
    assert_eq!(project.read("b.txt"), "bbb\n");
    choose(cx, window, &project, "b.txt", "閉じる");
    wait_tabs(cx, window, &project, &["a.txt"]);
    assert_eq!(project.read("b.txt"), "Bbbb\n");

    open_file(cx, window, &project, "b.txt");
    window.input(cx, "2");
    // 外で書き換えられたので、自動では保存できない。
    project.write("b.txt", "outside\n");
    choose(cx, window, &project, "a.txt", "すべて閉じる");
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "save");
    wait_tabs(cx, window, &project, &["b.txt"]);
    assert_eq!(project.read("b.txt"), "outside\n");

    choose(cx, window, &project, "b.txt", "閉じる");
    window.click(cx, "save");
    wait_tabs(cx, window, &project, &[]);
    assert_eq!(project.read("b.txt"), "2Bbbb\n");
}

#[gpui_kit::test]
fn every_tab_that_cannot_be_saved_is_asked_about_when_closing_all(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt", "b.txt"]);
    window.input(cx, "B");
    window.press(cx, "ctrl-tab");
    window.wait_editor(cx, "aaa\n");
    window.input(cx, "A");
    project.write("a.txt", "outside a\n");
    project.write("b.txt", "outside b\n");

    choose(cx, window, &project, "a.txt", "すべて閉じる");
    // 確認は 2 つ重なる。上のものから答える。
    wait_for(cx, "2 つ目の確認", |cx| {
        window.frame(cx, |window, _| {
            window.try_find(element_id("dialog-2")).is_some()
        })
    });
    window.frame(cx, |window, cx| window.within("dialog-2").click("save", cx));
    cx.run_until_parked();
    wait_for(cx, "上の確認が閉じるの", |cx| {
        !window.has(cx, "dialog-2")
    });
    window.click(cx, "save");
    wait_tabs(cx, window, &project, &[]);
    assert_eq!(project.read("a.txt"), "Aaaa\n");
    assert_eq!(project.read("b.txt"), "Bbbb\n");
}

#[gpui_kit::test]
fn the_tab_menu_copies_paths_and_shows_the_file_in_the_tree(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("sub/deep.txt", "deep\n"), ("a.txt", "aaa\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.click(cx, &project.row("sub"));
    open_file(cx, window, &project, "sub/deep.txt");
    window.click(cx, &project.row("sub"));
    window.wait_gone(cx, &project.row("sub/deep.txt"));
    open_file(cx, window, &project, "a.txt");
    let clipboard = |cx: &mut TestAppContext| cx.read_from_clipboard().and_then(|item| item.text());

    // 前面の `a.txt` でなく、右クリックしたタブのパス。
    choose(cx, window, &project, "sub/deep.txt", "パスをコピー");
    assert_eq!(clipboard(cx), Some(project.row("sub/deep.txt")));
    choose(cx, window, &project, "sub/deep.txt", "相対パスをコピー");
    assert_eq!(clipboard(cx).as_deref(), Some("sub/deep.txt"));

    choose(cx, window, &project, "sub/deep.txt", "ツリーで表示");
    let row = project.row("sub/deep.txt");
    wait_for(cx, "ツリーで選ばれるの", |cx| {
        window.frame(cx, |window, _| {
            window
                .try_find(element_id(&row))
                .is_some_and(|row| row.selected() == Some(true))
        })
    });
}

#[gpui_kit::test]
fn the_tab_menu_splits_and_moves_the_right_clicked_tab(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt", "b.txt", "c.txt"]);

    choose(cx, window, &project, "a.txt", "右に分割");
    window.wait_editor(cx, "aaa\n");
    let a = tab(cx, window, &project, "a.txt");
    let c = tab(cx, window, &project, "c.txt");
    assert!(c.right() < a.left(), "{c:?} {a:?}");

    choose(cx, window, &project, "b.txt", "下に分割");
    window.wait_editor(cx, "bbb\n");
    let b = tab(cx, window, &project, "b.txt");
    let c = tab(cx, window, &project, "c.txt");
    assert!(c.bottom() < b.top(), "{c:?} {b:?}");

    // 左下 → 次の分割（右）。
    choose(cx, window, &project, "b.txt", "次の分割へ移す");
    window.wait_editor(cx, "bbb\n");
    let a = tab(cx, window, &project, "a.txt");
    let b = tab(cx, window, &project, "b.txt");
    assert_eq!(b.top(), a.top());
    assert!(a.right() < b.left(), "{a:?} {b:?}");
    assert_eq!(panes(cx, window).len(), 2);
}

#[gpui_kit::test]
fn dropping_a_tab_near_an_edge_splits_on_that_side(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt", "b.txt"]);
    // 端から 25% より内側は、分割しない。
    for (x, y) in [(0.3, 0.5), (0.5, 0.5), (0.5, 0.7)] {
        drag_into(cx, window, &project, "b.txt", |zones| {
            within(zones[0], x, y)
        });
        assert_eq!(panes(cx, window).len(), 0, "{x} {y}");
        wait_tabs(cx, window, &project, &["a.txt", "b.txt"]);
    }

    // 端の近くに落とした側。`own` は、新しい分割の順番（左か上から数える）。
    for (side, x, y, own) in [
        ("左", 0.2, 0.5, 0),
        ("右", 0.8, 0.5, 1),
        ("上", 0.5, 0.2, 0),
        ("下", 0.5, 0.8, 1),
    ] {
        drag_into(cx, window, &project, "b.txt", |zones| {
            within(zones[0], x, y)
        });
        window.wait_editor(cx, "bbb\n");
        let a = tab(cx, window, &project, "a.txt");
        let b = tab(cx, window, &project, "b.txt");
        assert_eq!(panes(cx, window).len(), 2, "{side}");
        let is_placed = match side {
            "左" => b.right() < a.left(),
            "右" => a.right() < b.left(),
            "上" => b.bottom() < a.top(),
            _ => a.bottom() < b.top(),
        };
        assert!(is_placed, "{side}: {a:?} {b:?}");

        // 分割の中で 1 つだけのタブは、その分割の端に落としても変わらない。
        let before = panes(cx, window);
        drag_into(cx, window, &project, "b.txt", |zones| {
            within(zones[own], 0.1, 0.5)
        });
        assert_eq!(panes(cx, window), before, "{side}");
        assert_eq!(tab(cx, window, &project, "b.txt"), b, "{side}");

        // ほかの分割の中ほどに落とすと移り、空になった分割は閉じる。
        drag_into(cx, window, &project, "b.txt", |zones| {
            within(zones[1 - own], 0.5, 0.5)
        });
        assert_eq!(panes(cx, window).len(), 0, "{side}");
        wait_tabs(cx, window, &project, &["a.txt", "b.txt"]);
        window.wait_editor(cx, "bbb\n");
    }
}

#[gpui_kit::test]
fn a_drop_that_changes_nothing_leaves_the_editor_ready_for_typing(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt"]);
    let before = tab(cx, window, &project, "a.txt");

    // 分割していない画面の、ただ 1 つのタブを端に落とす。
    drag_into(cx, window, &project, "a.txt", |zones| {
        within(zones[0], 0.9, 0.5)
    });

    assert_eq!(panes(cx, window).len(), 0);
    assert_eq!(tab(cx, window, &project, "a.txt"), before);
    // エディタにフォーカスが残り、続けて打てる。
    window.wait_editor(cx, "aaa\n");
}

#[gpui_kit::test]
fn tabs_are_dropped_into_empty_splits_and_reordered_in_the_tab_bar(cx: &mut TestAppContext) {
    let (project, _data, window) = project_with_tabs(cx, &["a.txt"]);
    act(cx, window, SplitRight);
    wait_for(cx, "空の分割", |cx| panes(cx, window).len() == 2);

    drag_into(cx, window, &project, "a.txt", |zones| {
        within(zones[1], 0.5, 0.5)
    });
    window.wait_editor(cx, "aaa\n");
    wait_for(cx, "元の分割が閉じるの", |cx| {
        panes(cx, window).is_empty()
    });

    open_file(cx, window, &project, "b.txt");
    open_file(cx, window, &project, "c.txt");
    let c = tab(cx, window, &project, "c.txt");
    let a = tab(cx, window, &project, "a.txt");
    // 左半分に落とせば前、右半分なら後。
    drag(cx, window, name_of(c), name_of(a) - point(px(16.), px(0.)));
    wait_tabs(cx, window, &project, &["c.txt", "a.txt", "b.txt"]);
    let c = tab(cx, window, &project, "c.txt");
    let b = tab(cx, window, &project, "b.txt");
    drag(
        cx,
        window,
        name_of(c),
        point(b.right() - px(2.), b.center().y),
    );
    wait_tabs(cx, window, &project, &["a.txt", "b.txt", "c.txt"]);
    assert_eq!(panes(cx, window).len(), 0);
}

#[gpui_kit::test]
fn splits_made_on_the_left_and_above_are_restored(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let (project, data, window) = project_with_tabs(first, &["a.txt", "b.txt", "c.txt"]);
    drag_into(first, window, &project, "b.txt", |zones| {
        within(zones[0], 0.1, 0.5)
    });
    // 右の分割の上に。
    drag_into(first, window, &project, "c.txt", |zones| {
        within(zones[1], 0.5, 0.1)
    });
    window.wait_editor(first, "ccc\n");
    first.quit();

    start(second, &data.path);
    second
        .update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(second, &[]);
    let a = tab(second, window, &project, "a.txt");
    let b = tab(second, window, &project, "b.txt");
    let c = tab(second, window, &project, "c.txt");
    assert!(b.right() < c.left(), "{b:?} {c:?}");
    assert!(c.bottom() < a.top(), "{c:?} {a:?}");
}

//! 設定で入にした仮のタブを、ツリー・検索の結果・タブのクリックで開き、置き換え、残す流れ。

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, TestAppContext, point, px};

use super::settings::open_settings;
use super::shortcuts::macos_key;
use super::{Dir, Win, element_id, open_trusted, start, wait_for, wait_for_project_window};
use crate::settings::Settings;
use crate::windows::{self, FindInFiles};

/// 仮のタブの名前。
fn tentative(name: &str) -> String {
    format!("{name}、仮のタブ")
}

/// タブの名前のところを、`count` 回続けて押す。
#[track_caller]
fn press_tab(cx: &mut TestAppContext, window: Win, dir: &Dir, name: &str, count: usize) {
    let close = dir.tab(name);
    window.frame(cx, |window, cx| {
        // 閉じるボタンの左が、タブの名前。
        let bounds = window.find(element_id(&close)).bounds();
        let at = point(bounds.left() - px(16.), bounds.center().y);
        for click_count in 1..=count {
            window.dispatch_event(
                gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    click_count,
                    ..Default::default()
                }),
                cx,
            );
            window.pointer_up(at, MouseButton::Left, cx);
        }
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn files_clicked_in_the_tree_share_one_tab_until_one_is_kept(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let names = ["a.txt", "b.txt", "c.txt"];
    let project = Dir::with_files(&names.map(|name| (name, name)));
    let data = Dir::empty();
    start(first, &data.path);
    let window = open_trusted(first, &project.path);
    let settings = open_settings(first, window);
    settings.click(first, "preview-tabs");
    first.update(|cx| assert!(Settings::opens_preview_tabs(cx)));

    window.click(first, &project.row("a.txt"));
    window.wait_for_label(first, &tentative("a.txt"));
    window.click(first, &project.row("b.txt"));
    window.wait_for_label(first, &tentative("b.txt"));
    assert!(!window.has(first, &project.tab("a.txt")));
    // フォーカスはツリーに残る。
    assert_eq!(window.editor_text(first), None);

    // タブは、1 度押しただけでは残らない。
    press_tab(first, window, &project, "b.txt", 1);
    assert!(window.has_label(first, &tentative("b.txt")));
    press_tab(first, window, &project, "b.txt", 2);
    assert!(!window.has_label(first, &tentative("b.txt")));

    window.click(first, &project.row("c.txt"));
    window.wait_for_label(first, &tentative("c.txt"));
    assert!(window.has(first, &project.tab("b.txt")));
    first.quit();

    start(second, &data.path);
    second
        .update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(second, &[]);
    window.wait_for_label(second, &tentative("c.txt"));
    assert!(window.has(second, &project.tab("b.txt")));
    // ツリーのダブルクリックでも残る。
    window.double_click(second, &project.row("c.txt"));
    window.wait_editor(second, "c.txt");
    assert!(!window.has_label(second, &tentative("c.txt")));
    assert!(window.has(second, &project.tab("c.txt")));
}

#[gpui_kit::test]
fn lines_clicked_in_the_search_results_share_one_tab(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "needle a\n"), ("b.txt", "needle b\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| Settings::set_opens_preview_tabs(true, cx));
    let window = open_trusted(cx, &project.path);
    macos_key(cx, window, "cmd-shift-f", FindInFiles);
    window.input(cx, "needle");
    window.wait_label(cx, "text-search-status", "2 行（2 ファイル）");

    window.click(cx, "match:1");
    window.wait_editor(cx, "needle a\n");
    window.click(cx, "match:3");
    window.wait_editor(cx, "needle b\n");
    assert!(!window.has(cx, &project.tab("a.txt")));
    assert!(window.has_label(cx, &tentative("b.txt")));

    window.double_click(cx, "match:1");
    wait_for(cx, "残るタブ", |cx| {
        window.has(cx, &project.tab("a.txt")) && !window.has_label(cx, &tentative("a.txt"))
    });
    assert!(window.has_label(cx, &tentative("b.txt")));
}

//! マークダウンのプレビューを、画面から出し入れする流れ。

use gpui_kit::TestAppContext;

use super::shortcuts::{double_shift, wait_first_result};
use super::{Dir, Win, keep_restricted, open_file, start, wait_for_project_window, welcome_window};
use crate::windows;

const COMMAND: &str = "マークダウンのエディタとプレビューの切り替え";

/// どこでも検索から、切り替えの操作を実行する。
#[track_caller]
fn toggle_from_search(cx: &mut TestAppContext, window: Win) {
    double_shift(cx, window);
    window.wait(cx, "command");
    window.input(cx, COMMAND);
    wait_first_result(cx, window, COMMAND);
    window.press(cx, "enter");
    window.wait_gone(cx, "command");
}

#[gpui_kit::test]
fn the_preview_is_toggled_from_search_everywhere_in_restricted_mode(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("README.md", "# Title\n\nbody\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    assert!(welcome_window(cx).is_none());
    let before = cx.windows();
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "README.md");

    toggle_from_search(cx, window);
    window.wait(cx, "markdown-preview");
    assert!(window.editor_text(cx).is_none());
    assert!(window.has(cx, "trust"));

    toggle_from_search(cx, window);
    window.wait_gone(cx, "markdown-preview");
    window.wait_editor(cx, "# Title\n\nbody\n");
}

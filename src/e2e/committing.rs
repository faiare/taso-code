//! コミットのツールウィンドウを、アプリ全体で使うシナリオ。

use gpui_kit::TestAppContext;

use super::{
    Dir, keep_restricted, open_trusted, secondary, start, wait_for, wait_for_project_window,
};
use crate::git::test_repo::git;
use crate::windows;
use crate::workbench::{OpenCommitPanel, ShowStashes};

#[gpui_kit::test]
fn a_change_is_checked_compared_and_committed_from_the_panel(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = Dir::repository(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    dir.write("a.txt", "changed\n");
    dir.write("b.txt", "changed\n");
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, "branch");
    // 同じ変更の並ぶ Git のツールウィンドウは、閉じておく。
    if window.tool_open(cx, "git") {
        window.toggle_tool(cx, "git");
    }

    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(OpenCommitPanel), cx);
    });
    window.wait(cx, "change:unstaged:a.txt");
    window.input(cx, "Change a");
    window.double_click(cx, "change:unstaged:a.txt");
    window.wait(cx, "close:diff:Unstaged:a.txt");

    window.click(cx, "check:change:unstaged:a.txt");
    window.wait(cx, "change:staged:a.txt");
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(OpenCommitPanel), cx);
    });
    window.press(cx, &secondary("enter"));

    wait_for(cx, "コミット", |_| {
        git(&dir.path, &["log", "-1", "--format=%s"]).trim() == "Change a"
    });
    window.wait_gone(cx, "change:staged:a.txt");
    assert!(window.has(cx, "change:unstaged:b.txt"));

    // ⌘W は、フォーカスのあるパネルだけを閉じる。
    window.press(cx, &secondary("w"));
    assert!(!window.tool_open(cx, "commit"));
    assert!(window.is_open(cx));
}

#[gpui_kit::test]
fn the_panel_does_not_use_git_in_restricted_mode(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = Dir::repository(&[("a.txt", "a\n")]);
    dir.write("a.txt", "changed\n");
    cx.update(|cx| windows::open_project(&dir.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);

    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(ShowStashes), cx);
    });

    assert!(window.tool_open(cx, "commit"));
    assert!(!window.has(cx, "commit"));
}

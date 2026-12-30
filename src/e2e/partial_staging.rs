//! 1 つのファイルの変更を、塊や行に分けてコミットする流れ。

use gpui_kit::TestAppContext;

use super::{Dir, Win, open_trusted, refactoring::wait_notice, start, wait_for};
use crate::git::test_repo::git;
use crate::workbench::OpenCommitPanel;
use crate::workbench::git_actions::ToggleLinesStaged;

const OLD: &str = "a\nb\nc\nd\ne\n";
const WORK: &str = "A\nb\nc\nD\nX\ne\n";

fn act(cx: &mut TestAppContext, window: Win, action: impl gpui_kit::Action) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(action), cx);
    });
    cx.run_until_parked();
}

/// `a.txt` を変え、コミットのパネルから未ステージの比較を開いたウィンドウ。
fn open_comparison(cx: &mut TestAppContext, dir: &Dir) -> Win {
    dir.write("a.txt", WORK);
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, "branch");
    if window.tool_open(cx, "git") {
        window.toggle_tool(cx, "git");
    }
    act(cx, window, OpenCommitPanel);
    window.double_click(cx, "change:unstaged:a.txt");
    window.wait(cx, "toggle-block:new:1");
    window
}

#[track_caller]
fn wait_index(cx: &mut TestAppContext, dir: &Dir, expected: &str) {
    wait_for(
        cx,
        &format!("ステージの中身が {expected:?} になるの"),
        |_| git(&dir.path, &["show", ":a.txt"]) == expected,
    );
}

/// 前面の比較で、新しい版の `lines` を選ぶ。
fn select_lines(cx: &mut TestAppContext, window: Win, first: usize, last: usize) {
    let label = |line| format!("変更済み {line} 行目を選択");
    window.wait_for_label(cx, &label(first));
    window.frame(cx, |window, cx| {
        use gpui_kit::MouseButton;
        use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
        let from = window.find_by_label(&label(first)).bounds().center();
        let to = window.find_by_label(&label(last)).bounds().center();
        window.pointer_down(from, MouseButton::Left, cx);
        window.pointer_move(to, Some(MouseButton::Left), cx);
        window.pointer_up(to, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_block_and_then_a_line_are_staged_and_committed_alone(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let dir = Dir::repository(&[("a.txt", OLD), ("b.txt", "b\n")]);
    dir.write("b.txt", "changed\n");
    let window = open_comparison(cx, &dir);

    window.click(cx, "toggle-block:new:1");
    wait_index(cx, &dir, "A\nb\nc\nd\ne\n");
    // パネルでは、一部だけを入れるファイルと分かる。
    window.wait_label(cx, "change:staged:a.txt", "a.txt, 一部だけステージ済み");
    window.wait_gone(cx, "toggle-block:new:1");

    // 見出しでまとめてステージしても、残りは入らない。
    window.click(cx, "check:unstaged");
    window.wait(cx, "change:staged:b.txt");
    wait_index(cx, &dir, "A\nb\nc\nd\ne\n");

    window.wait(cx, "toggle-block:new:4");
    select_lines(cx, window, 5, 5);
    act(cx, window, ToggleLinesStaged);
    wait_index(cx, &dir, "A\nb\nc\nd\nX\ne\n");

    act(cx, window, OpenCommitPanel);
    window.input(cx, "Part");
    window.press(cx, &super::secondary("enter"));
    wait_for(cx, "コミット", |_| {
        git(&dir.path, &["log", "-1", "--format=%s"]).trim() == "Part"
    });
    assert_eq!(
        git(&dir.path, &["show", "HEAD:a.txt"]),
        "A\nb\nc\nd\nX\ne\n"
    );
    assert_eq!(dir.read("a.txt"), WORK);
    window.wait_gone(cx, "change:staged:a.txt");
    assert!(window.has(cx, "change:unstaged:a.txt"));
}

#[gpui_kit::test]
fn staged_lines_are_unstaged_from_the_staged_comparison(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let dir = Dir::repository(&[("a.txt", OLD)]);
    let window = open_comparison(cx, &dir);
    // 行を選ぶ前は、理由を知らせるだけ。
    act(cx, window, ToggleLinesStaged);
    wait_notice(cx, window, "行番号をクリックかドラッグして");
    assert_eq!(git(&dir.path, &["show", ":a.txt"]), OLD);

    act(cx, window, OpenCommitPanel);
    window.click(cx, "check:change:unstaged:a.txt");
    window.double_click(cx, "change:staged:a.txt");
    window.wait(cx, "close:diff:Staged:a.txt");
    window.wait(cx, "toggle-block:new:4");
    select_lines(cx, window, 4, 5);
    window.click(cx, "toggle-picked-lines");

    wait_index(cx, &dir, "A\nb\nc\nd\ne\n");
    assert_eq!(dir.read("a.txt"), WORK);
}

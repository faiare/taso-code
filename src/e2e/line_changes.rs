//! HEAD から変わった行を、エディタの中で見て、移って、元に戻す流れ。

use gpui_kit::test::TestEventExt as _;
use gpui_kit::{Action, MouseButton, TestAppContext, point, px};

use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window, wait_for_watcher,
};
use crate::editor_tabs::{NextChange, RevertChange};
use crate::git::test_repo::git;
use crate::windows;

const TITLE: &str = "change-title";

fn act(cx: &mut TestAppContext, window: Win, action: impl Action) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(action), cx);
    });
    cx.run_until_parked();
}

/// 次の変更へ移るキーを、小窓が `title` を出すまで押し直す（Git を読み終えるのを待つ）。
#[track_caller]
fn next_change(cx: &mut TestAppContext, window: Win, title: &str) {
    wait_for(cx, &format!("「{title}」"), |cx| {
        window.press(cx, "ctrl-alt-shift-down");
        window.label(cx, TITLE).as_deref() == Some(title)
    });
}

#[gpui_kit::test]
fn changes_follow_edits_commits_and_branches(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("a.txt", "one\ntwo\nthree\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);
    window.wait_label(cx, "branch", "main");
    open_file(cx, window, &project, "a.txt");

    window.input(cx, "new\n");
    next_change(cx, window, "1 行を追加");
    // 元に戻し、1 度で取り消す。
    window.click(cx, "revert-change");
    window.wait_editor(cx, "one\ntwo\nthree\n");
    window.wait_gone(cx, TITLE);
    window.press(cx, &secondary("z"));
    window.wait_editor(cx, "new\none\ntwo\nthree\n");
    wait_for(cx, "自動保存", |_| {
        project.read("a.txt") == "new\none\ntwo\nthree\n"
    });

    // 外でコミットすると、変更はなくなる。
    git(&project.path, &["commit", "-qam", "New line"]);
    wait_for(cx, "変更がなくなるの", |cx| {
        window.press(cx, "escape");
        window.press(cx, "ctrl-alt-shift-down");
        !window.has(cx, TITLE)
    });
    window.input(cx, "x");
    next_change(cx, window, "1 行を 1 行に変更");
    window.press(cx, "escape");
    window.wait_gone(cx, TITLE);
    act(cx, window, RevertChange);
    window.wait_editor(cx, "new\none\ntwo\nthree\n");
    // 未保存のままブランチを替えると、読み直されない。
    window.press(cx, &secondary("s"));

    // 前のコミットのブランチでは、そのブランチの本文と比べる。
    git(&project.path, &["switch", "-qc", "old", "HEAD~1"]);
    window.wait_label(cx, "branch", "old");
    window.wait_editor(cx, "one\ntwo\nthree\n");
    window.input(cx, "x");
    next_change(cx, window, "1 行を 1 行に変更");
}

#[gpui_kit::test]
fn restricted_mode_shows_no_changes_until_trusted(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("a.txt", "one\n")]);
    project.write("a.txt", "changed\n");
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "a.txt");
    act(cx, window, NextChange);
    assert!(!window.has(cx, TITLE));
    super::refactoring::wait_notice(
        cx,
        window,
        "このファイルでは、HEAD からの変更を調べられません。調べられるのは、信頼した Git の\
         プロジェクトの、コミットしたことのあるファイルだけです。大きすぎるファイルも調べません。",
    );

    window.click(cx, "trust");
    // 通知のツールウィンドウから、エディタにフォーカスを戻す。
    window.frame(cx, |window, cx| {
        let at = point(window.viewport_size().width / 2., px(150.));
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });
    next_change(cx, window, "1 行を 1 行に変更");
}

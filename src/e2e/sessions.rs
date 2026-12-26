//! プロジェクトとブランチごとに覚える、開いているファイルとファイルツリーの開閉。

use std::fs;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};

use super::shortcuts::{macos_key, results};
use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, open_welcome, start, wait_for,
    wait_for_project_window, wait_for_watcher, welcome_window,
};
use crate::git::test_repo::git;
use crate::windows::{self, CloseProject, RecentFiles};

const LINES: &str = "one\ntwo\nthree\n";

/// カーソルを 2 行目の 2 文字目の後ろに動かしてから、`Z` を打った後の中身。
const TYPED: &str = "one\ntwZo\nthree\n";

/// `open_file` で開いた直後の、先頭にあるカーソルを 2 行目の 2 文字目の後ろに動かす。
fn move_cursor(cx: &mut TestAppContext, window: Win) {
    for key in ["down", "right", "right"] {
        window.press(cx, key);
    }
}

/// 開いているタブを前面に出して打ち、カーソルが戻っていることを確かめる。
#[track_caller]
fn assert_cursor_restored(cx: &mut TestAppContext, window: Win, dir: &Dir, name: &str) {
    window.double_click(cx, &dir.row(name));
    window.wait_editor(cx, LINES);
    window.input(cx, "Z");
    window.wait_editor(cx, TYPED);
}

fn notification_count(cx: &mut TestAppContext, window: Win) -> usize {
    window.frame(cx, |window, cx| window.notifications(cx).len())
}

/// プロジェクトを閉じて、ウェルカム画面に戻るのを待つ。
#[track_caller]
fn close_project(cx: &mut TestAppContext, window: Win) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(CloseProject), cx);
    });
    wait_for(cx, "ウェルカム画面に戻るの", |cx| {
        !window.is_open(cx) && welcome_window(cx).is_some()
    });
}

/// 信頼しているプロジェクトを開き直す。
#[track_caller]
fn reopen(cx: &mut TestAppContext, project: &Dir) -> Win {
    let before: Vec<AnyWindowHandle> = cx.windows();
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    wait_for_project_window(cx, &before)
}

#[gpui_kit::test]
fn restarting_restores_open_files_and_directories_without_the_missing_ones(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let project = Dir::with_files(&[
        ("a.txt", LINES),
        ("gone.txt", LINES),
        ("src/x.txt", LINES),
        ("gone-dir/y.txt", LINES),
    ]);
    let data = Dir::empty();

    start(first, &data.path);
    let window = open_trusted(first, &project.path);
    window.click(first, &project.row("src"));
    window.click(first, &project.row("gone-dir"));
    window.wait(first, &project.row("gone-dir/y.txt"));
    open_file(first, window, &project, "a.txt");
    open_file(first, window, &project, "gone.txt");
    open_file(first, window, &project, "src/x.txt");
    // カーソルを動かすだけでは知らせが出ないので、終了時に覚えられることを確かめる。
    move_cursor(first, window);
    first.quit();

    fs::remove_file(project.join("gone.txt")).expect("remove file");
    fs::remove_dir_all(project.join("gone-dir")).expect("remove dir");

    start(second, &data.path);
    let welcome = open_welcome(second);
    let before = second.windows();
    welcome.click(second, &project.path.display().to_string());
    let window = wait_for_project_window(second, &before);

    window.wait(second, &project.row("src/x.txt"));
    window.wait(second, &project.tab("a.txt"));
    window.wait(second, &project.tab("src/x.txt"));
    assert!(!window.has(second, &project.tab("gone.txt")));
    assert!(!window.has(second, &project.row("gone-dir")));
    assert_eq!(notification_count(second, window), 0);
    // 戻しただけでは、エディタにフォーカスを移さない。
    assert_eq!(window.editor_text(second), None);
    // 前面だったタブが前面に戻っていれば、閉じるキーはそれを閉じる。
    assert_cursor_restored(second, window, &project, "src/x.txt");
}

#[gpui_kit::test]
fn checking_out_outside_switches_between_the_sessions_of_the_branches(cx: &mut TestAppContext) {
    let project = Dir::repository(&[
        ("a.txt", LINES),
        ("shared.txt", LINES),
        ("src/x.txt", LINES),
    ]);
    git(&project.path, &["checkout", "-q", "-b", "other"]);
    git(&project.path, &["rm", "-q", "-r", "src"]);
    git(&project.path, &["commit", "-q", "-m", "Remove src"]);
    git(&project.path, &["checkout", "-q", "main"]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");
    wait_for_watcher(cx, window, &project);
    window.click(cx, &project.row("src"));
    open_file(cx, window, &project, "a.txt");
    open_file(cx, window, &project, "src/x.txt");

    // 覚えていないブランチ: いまの状態を引き継ぐ。なくなったファイルは閉じる。
    git(&project.path, &["checkout", "-q", "other"]);
    window.wait_label(cx, "branch", "other");
    window.wait_gone(cx, &project.tab("src/x.txt"));
    window.wait_gone(cx, &project.row("src"));
    assert!(window.has(cx, &project.tab("a.txt")));
    open_file(cx, window, &project, "shared.txt");

    git(&project.path, &["checkout", "-q", "main"]);
    window.wait_label(cx, "branch", "main");
    window.wait(cx, &project.tab("src/x.txt"));
    window.wait(cx, &project.row("src/x.txt"));
    // `main` で開いていなかったファイルは閉じる。
    window.wait_gone(cx, &project.tab("shared.txt"));
    assert!(window.has(cx, &project.tab("a.txt")));

    git(&project.path, &["checkout", "-q", "other"]);
    window.wait_label(cx, "branch", "other");
    window.wait(cx, &project.tab("shared.txt"));
    window.wait_gone(cx, &project.tab("src/x.txt"));
    assert!(window.has(cx, &project.tab("a.txt")));
    assert_eq!(notification_count(cx, window), 0);
}

#[gpui_kit::test]
fn a_branch_without_a_session_takes_over_the_last_one_and_the_original_is_kept(
    cx: &mut TestAppContext,
) {
    let project = Dir::repository(&[("a.txt", LINES), ("src/x.txt", LINES)]);
    git(&project.path, &["checkout", "-q", "-b", "other"]);
    git(&project.path, &["rm", "-q", "-r", "src"]);
    git(&project.path, &["commit", "-q", "-m", "Remove src"]);
    git(&project.path, &["checkout", "-q", "main"]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");
    window.click(cx, &project.row("src"));
    open_file(cx, window, &project, "src/x.txt");
    open_file(cx, window, &project, "a.txt");
    move_cursor(cx, window);
    close_project(cx, window);

    // 閉じている間にブランチが替わる。
    git(&project.path, &["checkout", "-q", "other"]);
    let window = reopen(cx, &project);
    window.wait_label(cx, "branch", "other");
    window.wait(cx, &project.tab("a.txt"));
    assert!(!window.has(cx, &project.tab("src/x.txt")));
    assert!(!window.has(cx, &project.row("src")));
    assert_eq!(notification_count(cx, window), 0);
    assert_cursor_restored(cx, window, &project, "a.txt");
    close_project(cx, window);

    // 自動保存した変更は、ブランチを移る前に戻す。
    git(&project.path, &["checkout", "-q", "--", "a.txt"]);
    git(&project.path, &["checkout", "-q", "main"]);
    let window = reopen(cx, &project);
    window.wait_label(cx, "branch", "main");
    window.wait(cx, &project.tab("a.txt"));
    window.wait(cx, &project.tab("src/x.txt"));
    window.wait(cx, &project.row("src/x.txt"));
}

#[gpui_kit::test]
fn restricted_mode_restores_files_and_directories_without_a_branch(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("src/x.txt", LINES)]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    window.click(cx, &project.row("src"));
    open_file(cx, window, &project, "src/x.txt");
    move_cursor(cx, window);
    close_project(cx, window);
    wait_for(cx, "開いていた状態の保存", |_| {
        data.read("sessions").contains(r#""branch":null"#)
    });

    let window = reopen(cx, &project);
    keep_restricted(cx, window);

    window.wait(cx, &project.tab("src/x.txt"));
    assert_cursor_restored(cx, window, &project, "src/x.txt");
    assert!(window.has(cx, "trust"));
}

/// 最近のファイルの一覧を開いて名前を読み、閉じる。
#[track_caller]
fn recent_files(cx: &mut TestAppContext, window: Win) -> Vec<String> {
    macos_key(cx, window, "cmd-e", RecentFiles);
    window.wait(cx, "command");
    let names = results(cx, window);
    window.press(cx, "escape");
    window.wait_gone(cx, "command");
    names
}

#[gpui_kit::test]
fn restarting_keeps_the_order_of_recent_files(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let names = ["a.txt", "b.txt", "c.txt", "d.txt"];
    let project = Dir::with_files(&names.map(|name| (name, LINES)));
    let data = Dir::empty();
    start(first, &data.path);
    let window = open_trusted(first, &project.path);
    for name in ["c.txt", "a.txt", "d.txt", "b.txt"] {
        open_file(first, window, &project, name);
    }
    for name in ["a.txt", "c.txt"] {
        window.click(first, &project.tab(name));
        window.wait_gone(first, &project.tab(name));
    }
    open_file(first, window, &project, "b.txt");
    let expected = recent_files(first, window);
    assert_eq!(expected.len(), 3);
    first.quit();

    // 消えている間は出さないが、忘れない。
    fs::remove_file(project.join("d.txt")).expect("remove file");
    start(second, &data.path);
    let window = reopen(second, &project);
    window.wait(second, &project.tab("b.txt"));
    let without_missing: Vec<_> = expected
        .iter()
        .filter(|name| *name != "d.txt")
        .cloned()
        .collect();
    assert_eq!(recent_files(second, window), without_missing);
    project.write("d.txt", LINES);
    assert_eq!(recent_files(second, window), expected);
}

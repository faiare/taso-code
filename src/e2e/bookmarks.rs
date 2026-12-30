//! 行にブックマークを付け、編集・移動・再起動・外での変更の後も、同じ所へ戻る流れ。

use std::fs;

use gpui_kit::TestAppContext;

use super::shortcuts::macos_key;
use super::{
    Dir, Win, open_file, open_trusted, secondary, start, wait_for, wait_for_project_window,
    wait_for_watcher,
};
use crate::editor_tabs::ToggleBookmark;
use crate::windows::{self, CloseProject};
use crate::workbench::bookmarks::ShowBookmarks;

const TEXT: &str = "one\ntwo\n  three\nfour\n";

fn toggle(cx: &mut TestAppContext, window: Win) {
    macos_key(cx, window, "f3", ToggleBookmark);
}

/// 閉じて、覚えたものから開き直す。
fn reopen(cx: &mut TestAppContext, window: Win, project: &Dir, change: impl FnOnce()) -> Win {
    let others: Vec<_> = cx
        .windows()
        .into_iter()
        .filter(|it| Win(*it) != window)
        .collect();
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(CloseProject), cx);
    });
    wait_for(cx, "閉じるの", |cx| !window.is_open(cx));
    change();
    let mut before = cx.windows();
    before.extend(others);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    wait_for_project_window(cx, &before)
}

#[gpui_kit::test]
fn a_bookmark_points_at_the_same_line_after_edits_and_reopening(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", TEXT), ("b.txt", "b\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);
    macos_key(cx, window, "cmd-f3", ShowBookmarks);
    window.wait(cx, "bookmarks-message");
    window.toggle_tool(cx, "project");
    open_file(cx, window, &project, "a.txt");
    window.press(cx, "down");
    window.press(cx, "down");
    toggle(cx, window);
    window.toggle_tool(cx, "bookmarks");
    window.wait_label(cx, "bookmark:0", "a.txt、1 件");
    window.wait_label(cx, "bookmark:1", "3 行、three");

    // 上に行を足し、保存すると、行も保存した中身も付いてくる。
    window.press(cx, "up");
    window.press(cx, "up");
    window.input(cx, "zero\n");
    window.wait_label(cx, "bookmark:1", "4 行、three");
    window.press(cx, &secondary("s"));
    wait_for(cx, "保存", |_| {
        project.read("a.txt") == format!("zero\n{TEXT}")
    });

    // 開いている間の外での変更にも付いていく。
    project.write("a.txt", TEXT);
    window.wait_label(cx, "bookmark:1", "3 行、three");
    window.click(cx, "bookmark:1");
    window.wait_label(cx, "cursor-position", "3 行、3 列");

    // 閉じている間に外で変わっていても、開き直して同じ行へ移る。
    window.click(cx, &project.tab("a.txt"));
    window.wait_gone(cx, &project.tab("a.txt"));
    let window = reopen(cx, window, &project, || {
        project.write("a.txt", &format!("x\ny\n{TEXT}"));
    });
    window.wait_label(cx, "bookmark:1", "3 行、three");
    window.click(cx, "bookmark:1");
    window.wait_label(cx, "cursor-position", "5 行、3 列");
    window.wait_label(cx, "bookmark:1", "5 行、three");

    // 一覧から外せる。
    window.click(cx, "remove-bookmark:1");
    window.wait(cx, "bookmarks-message");

    // もう一度押すと、外れる。
    toggle(cx, window);
    window.wait_label(cx, "bookmark:1", "5 行、three");
    toggle(cx, window);
    window.wait(cx, "bookmarks-message");
}

#[gpui_kit::test]
fn bookmarks_stay_out_of_the_repository_and_survive_a_line_that_comes_back(
    cx: &mut TestAppContext,
) {
    let project = Dir::with_files(&[("a.txt", TEXT)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);
    open_file(cx, window, &project, "a.txt");
    window.press(cx, "down");
    window.press(cx, "down");
    toggle(cx, window);
    window.toggle_tool(cx, "bookmarks");
    window.wait_label(cx, "bookmark:1", "3 行、three");

    // ブランチを替えたときのように、行が消えて、また戻る。
    project.write("a.txt", "one\nfour\n");
    window.wait_editor(cx, "one\nfour\n");
    window.wait_label(cx, "bookmark:1", "2 行、three");
    project.write("a.txt", &format!("0\n{TEXT}"));
    window.wait_label(cx, "bookmark:1", "4 行、three");

    let saved = data.join("bookmarks");
    wait_for(cx, "ブックマークの保存", |_| {
        fs::read_to_string(&saved).is_ok_and(|text| text.contains("\"line\":4"))
    });
    let names: Vec<_> = fs::read_dir(&project.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["a.txt"]);
}

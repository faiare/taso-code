//! 編集の途中の内容を残し、後から見比べて戻す流れ。

use gpui_kit::{Action, TestAppContext};

use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, start, wait_for, wait_for_project_window,
    wait_for_watcher, welcome_window,
};
use crate::windows::{self, CloseProject, ReplaceInFiles};
use crate::workbench::git_actions::RollBackChanges;
use crate::workbench::local_history::{ShowDeletedFiles, ShowLocalHistory};

const MESSAGE: &str = "local-history-message";

fn act(cx: &mut TestAppContext, window: Win, action: impl Action) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(action), cx);
    });
    cx.run_until_parked();
}

fn history_tab(project: &Dir, name: &str) -> String {
    format!("close:local-history:{}", project.join(name).display())
}

/// `ix` 番目の版の行に `text` が出るまで待つ。
#[track_caller]
fn wait_row(cx: &mut TestAppContext, window: Win, ix: usize, text: &str) {
    wait_for(cx, &format!("{ix} 番目の版の「{text}」"), |cx| {
        window
            .label(cx, &format!("local-history:{ix}"))
            .is_some_and(|label| label.contains(text))
    });
}

#[track_caller]
fn wait_saved(cx: &mut TestAppContext, project: &Dir, name: &str, text: &str) {
    wait_for(cx, "自動保存", |_| project.read(name) == text);
}

#[gpui_kit::test]
fn an_earlier_version_comes_back_after_a_restart(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let cx = first;
    let project = Dir::with_files(&[("a.txt", "one\ntwo\nthree\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    window.input(cx, "new\n");
    wait_saved(cx, &project, "a.txt", "new\none\ntwo\nthree\n");
    // 続けての保存では、版を増やさない。
    window.press(cx, "delete");
    wait_saved(cx, &project, "a.txt", "new\nne\ntwo\nthree\n");
    act(cx, window, CloseProject);
    wait_for(cx, "ウェルカム画面に戻るの", |cx| {
        welcome_window(cx).is_some()
    });

    let cx = second;
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    open_file(cx, window, &project, "a.txt");
    act(cx, window, ShowLocalHistory);
    window.wait(cx, &history_tab(&project, "a.txt"));
    wait_row(cx, window, 0, "保存の前");
    assert!(!window.has(cx, "local-history:1"));

    window.wait(cx, "restore-version");
    window.click(cx, "restore-version");
    wait_saved(cx, &project, "a.txt", "one\ntwo\nthree\n");
    // 戻す前の内容も残るので、戻したことも取り消せる。
    wait_row(cx, window, 0, "戻す操作の前");
    window.click(cx, "local-history:0");
    window.wait(cx, "restore-version");
    window.click(cx, "restore-version");
    wait_saved(cx, &project, "a.txt", "new\nne\ntwo\nthree\n");
}

#[gpui_kit::test]
fn one_change_is_restored_into_a_file_that_is_not_open(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\ntwo\nthree\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);
    open_file(cx, window, &project, "a.txt");
    // 外での変更を読み直す前の内容が残る。
    project.write("a.txt", "ONE\ntwo\nTHREE\n");
    window.wait_editor(cx, "ONE\ntwo\nTHREE\n");
    act(cx, window, ShowLocalHistory);
    wait_row(cx, window, 0, "外での変更の前");
    window.click(cx, &format!("close:{}", project.join("a.txt").display()));

    window.wait(cx, "restore-hunk:new:3");
    window.click(cx, "restore-hunk:new:3");
    window.wait_editor(cx, "ONE\ntwo\nthree\n");
    wait_saved(cx, &project, "a.txt", "ONE\ntwo\nthree\n");
}

#[gpui_kit::test]
fn a_file_deleted_outside_comes_back(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("src/a.txt", "one\n"), ("src/b.txt", "b\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);
    act(cx, window, ShowDeletedFiles);
    window.wait_label(cx, MESSAGE, "戻せる削除したファイルはありません");
    window.click(cx, &project.row("src"));
    window.wait(cx, &project.row("src/a.txt"));
    open_file(cx, window, &project, "src/a.txt");
    std::fs::remove_file(project.join("src/a.txt")).unwrap();

    act(cx, window, ShowDeletedFiles);
    wait_row(cx, window, 0, "src/a.txt");
    window.wait(cx, "restore-version");
    window.click(cx, "restore-version");
    wait_for(cx, "ファイルが戻るの", |_| {
        std::fs::read_to_string(project.join("src/a.txt")).is_ok_and(|text| text == "one\n")
    });
    act(cx, window, ShowDeletedFiles);
    window.wait_label(cx, MESSAGE, "戻せる削除したファイルはありません");
}

#[gpui_kit::test]
fn changes_rolled_back_with_git_can_be_restored(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("src/a.txt", "one\n")]);
    project.write("src/a.txt", "changed\n");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);
    window.wait_label(cx, "branch", "main");

    // エディタで開いていなくても残る。
    window.click(cx, &project.row("src"));
    wait_for(cx, "ロールバックの確認", |cx| {
        act(cx, window, RollBackChanges);
        window.has(cx, "ok")
    });
    window.click(cx, "ok");
    wait_saved(cx, &project, "src/a.txt", "one\n");
    window.wait_dialog_closed(cx, "ok");
    open_file(cx, window, &project, "src/a.txt");
    act(cx, window, ShowLocalHistory);
    wait_row(cx, window, 0, "Git の操作の前");
    window.wait(cx, "restore-version");
    window.click(cx, "restore-version");
    wait_saved(cx, &project, "src/a.txt", "changed\n");
}

#[gpui_kit::test]
fn a_bulk_replacement_can_be_restored_file_by_file(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("Cargo.toml", ""),
        ("a.txt", "needle\n"),
        ("b.txt", "needle\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    act(cx, window, ReplaceInFiles);
    window.input(cx, "needle");
    window.click(cx, "text-search-replacement");
    window.input(cx, "pin");
    window.wait_label(cx, "text-search-status", "2 行（2 ファイル）");
    window.click(cx, "replace-all");
    window.wait(cx, "ok");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_saved(cx, &project, "b.txt", "pin\n");

    open_file(cx, window, &project, "b.txt");
    act(cx, window, ShowLocalHistory);
    wait_row(cx, window, 0, "一括の書き換えの前");
    window.wait(cx, "restore-version");
    window.click(cx, "restore-version");
    wait_saved(cx, &project, "b.txt", "needle\n");
    assert_eq!(project.read("a.txt"), "pin\n");
}

#[gpui_kit::test]
fn restricted_mode_keeps_versions_only_where_nothing_can_be_ignored(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let plain = Dir::with_files(&[("a.txt", "one\n")]);
    cx.update(|cx| windows::open_project(&plain.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &plain, "a.txt");
    window.input(cx, "x");
    wait_saved(cx, &plain, "a.txt", "xone\n");
    act(cx, window, ShowLocalHistory);
    wait_row(cx, window, 0, "保存の前");
    let before = cx.windows();

    // `git` を呼べないので、無視しているファイルを見分けられない。
    let repository = Dir::repository(&[("a.txt", "one\n")]);
    cx.update(|cx| windows::open_project(&repository.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);
    open_file(cx, window, &repository, "a.txt");
    window.input(cx, "x");
    wait_saved(cx, &repository, "a.txt", "xone\n");
    act(cx, window, ShowLocalHistory);
    wait_for(cx, "版がない知らせ", |cx| {
        window
            .label(cx, MESSAGE)
            .is_some_and(|label| label.starts_with("残してある版はありません"))
    });
}

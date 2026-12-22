//! ファイルの編集・操作と、外で起きた変更が、エディタ・ツリー・Git に伝わる流れ。

use gpui_kit::TestAppContext;

use super::{Dir, open_file, open_trusted, secondary, start, wait_for, wait_for_watcher};
use crate::git::test_repo::git;

#[gpui_kit::test]
fn a_saved_edit_can_be_staged_from_the_change_list_and_compared(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("note.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");

    open_file(cx, window, &project, "note.txt");
    window.input(cx, "two ");
    window.press(cx, &secondary("s"));

    wait_for(cx, "保存", |_| project.read("note.txt") == "two one\n");
    let row = project.row("note.txt");
    window.wait_label(cx, &row, "note.txt、変更・未ステージ");

    window.click(cx, "working-changes");
    window.click(cx, "change:unstaged:note.txt");
    window.click(cx, "stage:change:unstaged:note.txt");

    window.wait(cx, "change:staged:note.txt");
    window.wait_gone(cx, "change:unstaged:note.txt");
    window.wait_label(cx, &row, "note.txt、変更・ステージ済み");
    assert_eq!(
        git(&project.path, &["diff", "--cached", "--name-only"]),
        "note.txt\n"
    );

    window.double_click(cx, "change:staged:note.txt");
    window.wait_for_label(cx, "note.txt の差分");
    // ファイルのタブは残したまま、比較を並べて開く。
    assert!(window.has(cx, &project.tab("note.txt")));
}

#[gpui_kit::test]
fn an_open_tab_follows_a_rename_in_the_tree_and_its_undo(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("docs/keep.txt", "")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);

    window.click(cx, &project.row("docs"));
    window.wait(cx, &project.row("docs/keep.txt"));
    window.press(cx, &secondary("n"));
    window.wait(cx, "ok");
    window.input(cx, "note.txt");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");

    window.wait(cx, &project.tab("docs/note.txt"));
    window.wait_editor(cx, "");
    window.input(cx, "hello");
    window.press(cx, &secondary("s"));
    wait_for(cx, "保存", |_| project.read("docs/note.txt") == "hello");

    // エディタから、ツリーの行を選び直してフォーカスを移す。
    window.press(cx, "alt-f1");
    window.press(cx, "f2");
    window.wait(cx, "ok");
    // 拡張子の前までが選ばれているので、打つと置き換わる。
    window.input(cx, "renamed");
    window.press(cx, "enter");
    window.wait_dialog_closed(cx, "ok");

    window.wait(cx, &project.tab("docs/renamed.txt"));
    window.wait(cx, &project.row("docs/renamed.txt"));
    window.wait_gone(cx, &project.tab("docs/note.txt"));
    assert_eq!(project.read("docs/renamed.txt"), "hello");
    assert!(!project.join("docs/note.txt").exists());

    // 取り消すのは名前の変更だけ（その前の作成の取り消しはゴミ箱に移すので、行わない）。
    window.press(cx, &secondary("z"));

    window.wait(cx, &project.tab("docs/note.txt"));
    window.wait_gone(cx, &project.tab("docs/renamed.txt"));
    assert_eq!(project.read("docs/note.txt"), "hello");
    assert!(!project.join("docs/renamed.txt").exists());

    // 戻した名前のタブから保存すると、その名前のファイルに書く。
    window.press(cx, "alt-f1");
    window.press(cx, "enter");
    window.wait_editor(cx, "hello");
    window.input(cx, "!");
    window.press(cx, &secondary("s"));
    wait_for(cx, "保存", |_| {
        project.read("docs/note.txt").contains('!')
    });
    assert!(!project.join("docs/renamed.txt").exists());
}

#[gpui_kit::test]
fn changes_made_outside_the_app_reach_the_editor_tree_branch_and_log(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("note.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");
    open_file(cx, window, &project, "note.txt");
    wait_for_watcher(cx, window, &project);

    project.write("note.txt", "changed outside\n");
    project.write("added.txt", "new\n");

    window.wait_editor(cx, "changed outside\n");
    window.wait(cx, &project.row("added.txt"));
    window.wait_label(cx, &project.row("note.txt"), "note.txt、変更・未ステージ");

    git(&project.path, &["switch", "-q", "-c", "topic"]);

    window.wait_label(cx, "branch", "topic");
    window.wait_for_label(cx, "topic、現在のブランチ");

    git(
        &project.path,
        &["commit", "-q", "-a", "-m", "Outside commit"],
    );

    window.wait_for_label(cx, "Outside commit");
    window.wait_label(cx, &project.row("note.txt"), "note.txt");
}

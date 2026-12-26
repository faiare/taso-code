//! ファイルの編集・操作と、外で起きた変更が、エディタ・ツリー・Git に伝わる流れ。

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{MouseButton, TestAppContext};

use super::tools::press_label;
use super::{
    Dir, element_id, open_file, open_trusted, secondary, start, wait_for, wait_for_watcher,
};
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

#[gpui_kit::test]
fn the_status_bar_follows_the_cursor_and_selection_of_the_front_editor(cx: &mut TestAppContext) {
    // 絵文字は、UTF-8 のバイト数とも UTF-16 の長さとも、文字数が違う。
    let project = Dir::with_files(&[("note.txt", "abc\n日本語😀text\nlast line\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait(cx, &project.row("note.txt"));
    assert!(!window.has(cx, "cursor-position"));
    assert!(!window.has(cx, "selection-size"));

    open_file(cx, window, &project, "note.txt");
    window.wait_label(cx, "cursor-position", "1 行、1 列");
    assert!(!window.has(cx, "selection-size"));

    window.press(cx, "down");
    window.wait_label(cx, "cursor-position", "2 行、1 列");
    for _ in 0..4 {
        window.press(cx, "right");
    }
    window.wait_label(cx, "cursor-position", "2 行、5 列");

    window.press(cx, "shift-left");
    window.press(cx, "shift-left");
    window.wait_label(cx, "cursor-position", "2 行、3 列");
    window.wait_label(cx, "selection-size", "2 文字、1 行を選択");

    // 左に動かすと、選択を解いて先頭に移る。
    window.press(cx, "left");
    window.wait_gone(cx, "selection-size");
    window.wait_label(cx, "cursor-position", "2 行、3 列");

    // 改行まで選ぶと、次の行は数えない。
    window.press(cx, "home");
    window.wait_label(cx, "cursor-position", "2 行、1 列");
    window.press(cx, "shift-down");
    window.wait_label(cx, "cursor-position", "3 行、1 列");
    window.wait_label(cx, "selection-size", "9 文字、1 行を選択");
    window.press(cx, "shift-right");
    window.wait_label(cx, "cursor-position", "3 行、2 列");
    window.wait_label(cx, "selection-size", "10 文字、2 行を選択");

    window.press(cx, "right");
    window.wait_gone(cx, "selection-size");

    // 選択したままタブを閉じても、右側の表示は残らない。
    window.press(cx, "shift-right");
    window.wait_label(cx, "selection-size", "1 文字、1 行を選択");
    window.click(cx, &project.tab("note.txt"));
    window.wait_gone(cx, &project.tab("note.txt"));
    window.wait_gone(cx, "cursor-position");
    window.wait_gone(cx, "selection-size");
}

#[gpui_kit::test]
fn keys_stay_in_the_tree_until_a_file_is_opened_to_edit(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n"), ("b.txt", "two\n"), ("c.txt", "three\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);

    // クリックで開いても（開いているタブを出しても）、キーはツリーに効く。
    for _ in 0..2 {
        window.click(cx, &project.row("a.txt"));
        window.wait(cx, &project.tab("a.txt"));
        assert_eq!(window.editor_text(cx), None);
    }
    window.press(cx, "down");
    window.press(cx, "enter");
    window.wait_editor(cx, "two\n");

    // エディタにフォーカスがあるときにクリックすると、ツリーに移る。
    window.click(cx, &project.row("a.txt"));
    assert_eq!(window.editor_text(cx), None);

    // メニューを閉じた後も、ダイアログをやめた後も、続けて操作できる。
    window.frame(cx, |window, cx| {
        window.right_click(element_id(&project.row("b.txt")), cx);
    });
    cx.run_until_parked();
    window.wait_for_label(cx, "名前を変更…");
    window.press(cx, "escape");
    window.press(cx, "f2");
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    window.frame(cx, |window, cx| {
        window.right_click(element_id(&project.row("b.txt")), cx);
    });
    cx.run_until_parked();
    press_label(cx, window, "名前を変更…", MouseButton::Left);
    window.wait(cx, "ok");
    window.input(cx, "bb");
    window.press(cx, "enter");
    window.wait_dialog_closed(cx, "ok");
    window.wait(cx, &project.row("bb.txt"));
    window.press(cx, "down");
    window.press(cx, "enter");
    window.wait_editor(cx, "three\n");
    assert_eq!(project.read("bb.txt"), "two\n");
}

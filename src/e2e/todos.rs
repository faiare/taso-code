//! TODO の一覧を開き、選んだ行へ移動する流れ。

use gpui_kit::TestAppContext;

use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, start, wait_for, wait_for_project_window,
};
use crate::windows::{self, RevokeTrust};
use crate::workbench::todos::ShowTodos;

const RESTRICTED: &str = "制限モードでは Git を使えないので、TODO を調べられません";

fn show(cx: &mut TestAppContext, window: Win) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(ShowTodos), cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn comments_are_listed_by_file_and_clicking_one_moves_there(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("Cargo.toml", ""),
        ("notes.md", "TODO を書く\n"),
        (
            "src/a.rs",
            "fn a() {}\n    // TODO: 直す\nlet s = \"TODO\";\n",
        ),
        ("target/built.rs", "// TODO\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, &project.row("target"), "target、除外");

    window.toggle_tool(cx, "todo");
    window.wait_label(cx, "todos-summary", "2 件（2 ファイル）");
    window.wait_label(cx, "todo:0", "notes.md、1 件");
    window.wait_label(cx, "todo:1", "1 行、TODO を書く");
    window.wait_label(cx, "todo:2", "src/a.rs、1 件");
    window.wait_label(cx, "todo:3", "2 行、// TODO: 直す");
    window.double_click(cx, "todo:3");
    window.wait(cx, &project.tab("src/a.rs"));
    window.wait_label(cx, "cursor-position", "2 行、8 列");

    // 行がずれても、調べ直す前の一覧から同じ所へ移る。
    window.press(cx, "home");
    window.press(cx, "enter");
    window.press(cx, "enter");
    window.click(cx, "todo:3");
    window.wait_label(cx, "cursor-position", "4 行、16 列");

    // まだ保存していない変更も、調べ直すと出る。
    window.input(cx, "FIXME ");
    window.click(cx, "refresh-todos");
    window.wait_label(cx, "todo:3", "4 行、// FIXME TODO: 直す");

    // 閉じて開き直すと、いまのファイルを調べる。
    window.toggle_tool(cx, "todo");
    window.wait_gone(cx, "todo:0");
    project.write("notes.md", "");
    show(cx, window);
    window.wait_label(cx, "todos-summary", "1 件（1 ファイル）");
}

#[gpui_kit::test]
fn restricted_mode_lists_nothing_until_trusted(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.py", "# TODO\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    show(cx, window);
    window.wait_label(cx, "todos-message", RESTRICTED);
    assert!(!window.has(cx, "refresh-todos"));

    // 開いたまま信頼すると、調べ始める。
    window.click(cx, "trust");
    window.wait_label(cx, "todo:1", "1 行、# TODO");
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RevokeTrust), cx);
    });
    window.wait_label(cx, "todos-message", RESTRICTED);
    assert!(!window.has(cx, "todo:1"));
}

#[gpui_kit::test]
fn a_list_left_open_is_searched_again_when_the_project_reopens(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.sh", "# TODO\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    show(cx, window);
    window.wait_label(cx, "todo:1", "1 行、# TODO");
    open_file(cx, window, &project, "a.sh");
    let before = cx.windows();
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(windows::CloseProject), cx);
    });
    wait_for(cx, "閉じるの", |cx| !window.is_open(cx));
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &before);
    window.wait_label(cx, "todo:1", "1 行、# TODO");
}

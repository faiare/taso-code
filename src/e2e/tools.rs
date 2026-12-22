//! ターミナル・言語サーバー・通知を、プロジェクトのウィンドウから使う流れ。

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext};

use super::{Dir, open_trusted, start, wait_for, wait_for_watcher};
use crate::lsp::tests::{logged, project as typescript_project};

#[gpui_kit::test]
fn a_file_created_from_the_terminal_appears_in_the_tree_and_exit_closes_the_panel(
    cx: &mut TestAppContext,
) {
    let project = Dir::with_files(&[("seed.txt", "")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);

    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    assert!(window.tool_open(cx, "terminal"));
    // シェルが利用者のホームに履歴を書かないようにしてから打つ。
    window.input(cx, "unset HISTFILE; echo hi > made.txt");
    window.press(cx, "enter");

    window.wait(cx, &project.row("made.txt"));
    assert_eq!(project.read("made.txt"), "hi\n");

    window.input(cx, "exit");
    window.press(cx, "enter");

    window.wait_gone(cx, "new-terminal");
    assert!(!window.tool_open(cx, "terminal"));
}

#[gpui_kit::test]
fn opening_a_typescript_file_in_a_project_shows_the_server_diagnostics(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);

    window.click(cx, &project.root.join("src").display().to_string());
    window.click(cx, &project.file.display().to_string());
    window.wait_editor(cx, "let a = 1;\n");

    wait_for(cx, "診断", |cx| {
        window.frame(cx, |window, cx| match window.focused_input(cx) {
            Some(AnyInputState::Editor(editor)) => editor
                .read(cx)
                .diagnostics()
                .is_some_and(|diagnostics| diagnostics.iter().count() == 1),
            _ => false,
        })
    });
    let opened = logged(&project.log, "textDocument/didOpen");
    assert_eq!(opened.len(), 1);
    assert_eq!(
        opened[0]["params"]["textDocument"]["languageId"],
        "typescript"
    );
}

#[gpui_kit::test]
fn a_file_that_cannot_be_opened_stays_in_the_notifications_until_cleared(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("blob.bin", "\0\u{1}")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);

    window.click(cx, &project.row("blob.bin"));

    wait_for(cx, "失敗のトースト", |cx| {
        window.frame(cx, |window, cx| window.notifications(cx).len() == 1)
    });
    // トーストが出ている間も、通知のアイコンと見出しのボタンは覆われない。
    window.toggle_tool(cx, "notifications");
    let row = || ElementId::from(("notification", 0u64));
    wait_for(cx, "通知の行", |cx| {
        window.frame(cx, |window, _| window.try_find(row()).is_some())
    });
    let label = window.frame(cx, |window, _| {
        window.find(row()).label().map(str::to_owned)
    });
    let label = label.expect("row label");
    assert!(
        label.starts_with("エラー blob.bin を開けません バイナリファイルは開けません "),
        "{label}"
    );

    window.click(cx, "clear-notifications");

    wait_for(cx, "通知の行が消えるの", |cx| {
        window.frame(cx, |window, _| window.try_find(row()).is_none())
    });
}

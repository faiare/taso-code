//! ⌥Enter で候補のメニューを出し、選んで適用する流れ。
//!
//! 偽の php-taso-lsp（`lsp::tests::FakePhpServer`）を使う。

use gpui_kit::TestAppContext;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use serde_json::{Value, json};

use super::refactoring::wait_notice;
use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window,
};
use crate::lsp::tests::{FakePhpServer, logged};
use crate::windows;
use crate::workbench::tests::language_servers;

const SOURCE: &str = "one\ntwo\n";
const OTHER: &str = "other\n";
const EXECUTE: &str = "workspace/executeCommand";

fn insert(dir: &Dir, name: &str, text: &str) -> Value {
    json!({
        "textDocument": {"uri": format!("file://{}", dir.join(name).display()), "version": null},
        "edits": [{
            "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
            "newText": text
        }]
    })
}

fn apply_edit(id: &str, changes: &[Value]) -> Value {
    json!({
        "id": id,
        "method": "workspace/applyEdit",
        "params": {"edit": {"documentChanges": changes}}
    })
}

fn project() -> Dir {
    Dir::with_files(&[("a.php", SOURCE), ("b.php", OTHER)])
}

/// `results`・`send` などのふるまいのサーバーで、`a.php` を開く。
fn open(cx: &mut TestAppContext, project: &Dir, mut config: Value) -> (Dir, FakePhpServer, Win) {
    config["capabilities"] = json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "codeActionProvider": {"resolveProvider": true},
        "executeCommandProvider": {"commands": ["run"]}
    });
    let php = FakePhpServer::new(&config);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| php.serve(servers)));
    open_file(cx, window, project, "a.php");
    wait_for(cx, "サーバーがファイルを開くの", |_| {
        !logged(php.log(), "textDocument/didOpen").is_empty()
    });
    (data, php, window)
}

/// 開いているメニューの候補。
fn menu(cx: &mut TestAppContext, window: Win) -> Vec<String> {
    window.frame(cx, |window, cx| match window.focused_input(cx) {
        Some(AnyInputState::Editor(state)) => {
            let menu = state.read(cx).code_action_menu_state();
            let items = menu.items.iter().filter(|_| menu.open);
            items.map(|item| item.action.title.clone()).collect()
        }
        _ => Vec::new(),
    })
}

#[track_caller]
fn show_menu(cx: &mut TestAppContext, window: Win, titles: &[&str]) {
    window.press(cx, "alt-enter");
    wait_for(cx, "候補のメニュー", |cx| menu(cx, window) == titles);
}

#[gpui_kit::test]
fn a_chosen_action_is_resolved_and_rewrites_files_and_the_tree_undoes_it(cx: &mut TestAppContext) {
    let project = project();
    let (_data, _php, window) = open(
        cx,
        &project,
        json!({"results": {
            "textDocument/codeAction": [
                {"title": "リファクタリング", "kind": "refactor", "data": 1},
                {"title": "修正", "kind": "quickfix", "data": 2}
            ],
            "codeAction/resolve": {"title": "修正", "edit": {"documentChanges": [
                insert(&project, "a.php", "1"), insert(&project, "b.php", "2")
            ]}}
        }}),
    );

    show_menu(cx, window, &["修正", "リファクタリング"]);
    window.press(cx, "enter");

    window.wait_editor(cx, "1one\ntwo\n");
    wait_for(cx, "書き換え", |_| {
        project.read("a.php") == "1one\ntwo\n" && project.read("b.php") == "2other\n"
    });
    assert_eq!(menu(cx, window), [] as [String; 0]);

    window.press(cx, "alt-f1");
    window.press(cx, &secondary("z"));
    wait_for(cx, "取り消し", |_| {
        project.read("a.php") == SOURCE && project.read("b.php") == OTHER
    });
}

#[gpui_kit::test]
fn edits_requested_by_a_chosen_command_are_applied_until_it_ends(cx: &mut TestAppContext) {
    let project = project();
    // 2 つ目の編集は 1 つ目の答えを待たずに求めるが、別のファイルなので行える。
    let (_data, php, window) = open(
        cx,
        &project,
        json!({
            "results": {
                "textDocument/codeAction": [
                    {"title": "実行", "command": "run", "arguments": [1]}
                ],
                EXECUTE: null
            },
            "send": {EXECUTE: [[
                apply_edit("first", &[insert(&project, "a.php", "1")]),
                apply_edit("second", &[insert(&project, "b.php", "2")])
            ]]}
        }),
    );

    show_menu(cx, window, &["実行"]);
    window.press(cx, "enter");

    window.wait_editor(cx, "1one\ntwo\n");
    wait_for(cx, "2 つ目の編集", |_| {
        project.read("b.php") == "2other\n"
    });
    wait_for(cx, "編集への答え", |_| {
        ["first", "second"].iter().all(|id| {
            logged(php.log(), "$response").iter().any(|response| {
                response["id"] == *id && response["result"]["applied"] == json!(true)
            })
        })
    });
    let executed = logged(php.log(), EXECUTE);
    assert_eq!(executed[0]["params"]["command"], "run");
    assert_eq!(executed[0]["params"]["arguments"], json!([1]));

    // 1 度に取り消せる。
    window.press(cx, "alt-f1");
    window.press(cx, &secondary("z"));
    wait_for(cx, "取り消し", |_| {
        project.read("a.php") == SOURCE && project.read("b.php") == OTHER
    });
}

#[gpui_kit::test]
fn an_edit_made_for_the_text_before_the_previous_edit_is_refused(cx: &mut TestAppContext) {
    let project = project();
    let (_data, php, window) = open(
        cx,
        &project,
        json!({
            "results": {
                "textDocument/codeAction": [{"title": "実行", "command": "run"}],
                EXECUTE: null
            },
            "send": {EXECUTE: [[
                apply_edit("first", &[insert(&project, "a.php", "1")]),
                apply_edit("second", &[insert(&project, "a.php", "2")])
            ]]}
        }),
    );

    show_menu(cx, window, &["実行"]);
    window.press(cx, "enter");

    wait_for(cx, "2 つ目の編集を断るの", |_| {
        logged(php.log(), "$response").iter().any(|response| {
            response["id"] == "second" && response["result"]["applied"] == json!(false)
        })
    });
    window.wait_editor(cx, "1one\ntwo\n");
    assert_eq!(project.read("a.php"), "1one\ntwo\n");
}

#[gpui_kit::test]
fn unsaved_text_is_saved_before_the_action_is_applied(cx: &mut TestAppContext) {
    let project = project();
    let (_data, _php, window) = open(
        cx,
        &project,
        json!({"results": {"textDocument/codeAction": [
            {"title": "修正", "edit": {"documentChanges": [insert(&project, "a.php", "1")]}}
        ]}}),
    );
    window.input(cx, "x");

    show_menu(cx, window, &["修正"]);
    window.press(cx, "enter");

    window.wait_editor(cx, "1xone\ntwo\n");
    wait_for(cx, "保存", |_| project.read("a.php") == "1xone\ntwo\n");
}

#[gpui_kit::test]
fn in_restricted_mode_the_key_only_tells_why_nothing_is_offered(cx: &mut TestAppContext) {
    let project = project();
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "a.php");

    window.press(cx, "alt-enter");

    wait_notice(cx, window, "制限モードでは使えません");
    assert_eq!(menu(cx, window), [] as [String; 0]);
    assert_eq!(window.editor_text(cx).as_deref(), Some(SOURCE));
}

#[gpui_kit::test]
fn the_key_organizes_imports_without_a_menu_and_keeps_unsaved_text(cx: &mut TestAppContext) {
    let project = project();
    let (_data, _php, window) = open(
        cx,
        &project,
        json!({"results": {
            "textDocument/codeAction": [
                {"title": "整理", "kind": "source.organizeImports", "data": 1}
            ],
            "codeAction/resolve": {"title": "整理", "edit": {"documentChanges": [
                insert(&project, "a.php", "1")
            ]}}
        }}),
    );
    window.input(cx, "x");

    window.press(cx, "ctrl-alt-o");

    window.wait_editor(cx, "1xone\ntwo\n");
    wait_for(cx, "保存", |_| project.read("a.php") == "1xone\ntwo\n");
    assert_eq!(menu(cx, window), [] as [String; 0]);

    // エディタの中でも取り消せる。
    window.press(cx, &secondary("z"));
    window.wait_editor(cx, "xone\ntwo\n");
}

#[gpui_kit::test]
fn in_restricted_mode_organizing_imports_only_tells_why_it_cannot(cx: &mut TestAppContext) {
    let project = project();
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "a.php");

    window.press(cx, "ctrl-alt-o");

    wait_notice(
        cx,
        window,
        "インポートの整理には言語サーバーを使うため、制限モードでは使えません。",
    );
    assert_eq!(window.editor_text(cx).as_deref(), Some(SOURCE));
    assert_eq!(project.read("a.php"), SOURCE);
}

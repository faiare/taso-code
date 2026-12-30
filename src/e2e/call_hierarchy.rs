//! 呼び出し階層を、ツールウィンドウでたどる流れ。

use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{Role, TestAppContext};
use serde_json::{Value, json};

use super::go_to_places::{opened, set_cursor};
use super::{Dir, Win, keep_restricted, open_file, start, wait_for, wait_for_project_window};
use crate::lsp::tests::logged;
use crate::windows;

const PREPARE: &str = "textDocument/prepareCallHierarchy";
const INCOMING: &str = "callHierarchy/incomingCalls";
const OUTGOING: &str = "callHierarchy/outgoingCalls";

const SHAPE: &str = "<?php\nfunction area() {}\n";
const MAIN: &str = "<?php\n/* 😀 */ function main() { area(); area(); }\n";

fn project() -> Dir {
    Dir::with_files(&[("Shape.php", SHAPE), ("main.php", MAIN)])
}

fn key() -> &'static str {
    "ctrl-alt-h"
}

fn range(line: u32, start: u32, end: u32) -> Value {
    json!({
        "start": {"line": line, "character": start},
        "end": {"line": line, "character": end}
    })
}

fn item(project: &Dir, file: &str, name: &str, selection: &Value) -> Value {
    json!({
        "name": name, "kind": 12, "detail": "App\nShapes",
        "uri": format!("file://{}", project.path.join(file).display()),
        "range": selection, "selectionRange": selection,
        "data": {"id": name}
    })
}

fn area(project: &Dir) -> Value {
    item(project, "Shape.php", "area", &range(1, 9, 13))
}

fn main(project: &Dir) -> Value {
    item(project, "main.php", "main", &range(1, 18, 22))
}

fn able() -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "callHierarchyProvider": true
    })
}

/// 一覧の行の名前。
fn rows(cx: &mut TestAppContext, window: Win) -> Vec<String> {
    window.frame(cx, |window, _| {
        window
            .elements()
            .iter()
            .filter(|element| element.role() == Some(Role::TreeItem))
            .filter_map(|element| element.label().map(str::to_owned))
            .filter(|label| label.contains(".php:"))
            .collect()
    })
}

#[track_caller]
fn wait_rows(cx: &mut TestAppContext, window: Win, expected: &[&str]) {
    wait_for(cx, &format!("{expected:?} の行"), |cx| {
        rows(cx, window) == expected
    });
}

#[gpui_kit::test]
fn callers_are_followed_up_to_recursion_and_opened(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let answers = json!({
        PREPARE: [area(&project)],
        // どの関数にも同じ答えを返すので、`main` の下の `main` は再帰になる。
        INCOMING: [{
            "from": main(&project),
            "fromRanges": [range(1, 35, 39), range(1, 27, 31)]
        }],
        OUTGOING: []
    });
    let (window, php) = opened(cx, &project, &data, &able(), &answers);
    set_cursor(cx, window, 1, 10);

    window.press(cx, key());
    let root = "area、App Shapes、Shape.php:2";
    let caller = "main、App Shapes、2 か所、main.php:2";
    wait_rows(cx, window, &[root, caller]);
    let prepared = logged(php.log(), PREPARE);
    assert_eq!(
        prepared[0]["params"]["position"],
        json!({"line": 1, "character": 10})
    );
    // 受け取った項目を、そのまま返して尋ねる。
    assert_eq!(
        logged(php.log(), INCOMING)[0]["params"]["item"],
        area(&project)
    );

    window.click(cx, "call-toggle:1");
    let recursive = "main、App Shapes、再帰、main.php:2";
    wait_rows(cx, window, &[root, caller, recursive]);
    assert!(!window.has(cx, "call-toggle:2"));
    // 閉じて開き直しても、尋ね直さない。
    window.click(cx, "call-toggle:1");
    wait_rows(cx, window, &[root, caller]);
    window.click(cx, "call-toggle:1");
    wait_rows(cx, window, &[root, caller, recursive]);
    assert_eq!(logged(php.log(), INCOMING).len(), 2);

    // 呼び出している最初の所へ移り、戻れる。
    window.click(cx, "call:1");
    window.wait_editor(cx, MAIN);
    window.wait_label(cx, "cursor-position", "2 行、27 列");
    window.click(cx, "go-back");
    window.wait_editor(cx, SHAPE);

    window.click(cx, "calls-outgoing");
    window.wait_label(cx, "call-note:0", "呼び出しているものはありません");
    wait_rows(cx, window, &[root]);
}

#[gpui_kit::test]
fn callees_open_their_declarations(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let answers = json!({
        PREPARE: [main(&project)],
        INCOMING: null,
        OUTGOING: [{"to": area(&project), "fromRanges": [range(1, 27, 31)]}]
    });
    let (window, _php) = opened(cx, &project, &data, &able(), &answers);
    window.press(cx, key());
    window.wait_label(cx, "call-note:0", "呼び出している所はありません");
    window.click(cx, "calls-outgoing");
    wait_rows(
        cx,
        window,
        &[
            "main、App Shapes、main.php:2",
            "area、App Shapes、Shape.php:2",
        ],
    );
    window.click(cx, "call:1");
    window.wait_label(cx, "cursor-position", "2 行、10 列");
}

#[gpui_kit::test]
fn failures_and_names_that_are_not_functions_tell_why(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
    third: &mut TestAppContext,
) {
    let project = project();
    let data = Dir::empty();
    let failing = json!({
        PREPARE: [area(&project)],
        INCOMING: {"error": {"code": -32603, "message": "broken"}}
    });
    let (window, php) = opened(first, &project, &data, &able(), &failing);
    window.press(first, key());
    window.wait_label(first, "call-note:0", "調べられません：broken");
    // 開き直すと、尋ね直す。
    window.click(first, "call-toggle:0");
    window.click(first, "call-toggle:0");
    wait_for(first, "尋ね直し", |_| {
        logged(php.log(), INCOMING).len() == 2
    });

    let data = Dir::empty();
    let (window, _php) = opened(second, &project, &data, &able(), &json!({PREPARE: null}));
    window.press(second, key());
    window.wait_label(
        second,
        "calls-message",
        "カーソルの位置に、呼び出しをたどれる関数がありません",
    );

    let data = Dir::empty();
    let unable = json!({"textDocumentSync": 2});
    let (window, php) = opened(third, &project, &data, &unable, &json!({}));
    window.press(third, key());
    window.wait_label(
        third,
        "calls-message",
        "呼び出し階層を調べられません：このファイルの言語サーバーは、呼び出し階層に対応していません",
    );
    assert_eq!(logged(php.log(), PREPARE).len(), 0);
}

#[gpui_kit::test]
fn restricted_mode_tells_that_calls_cannot_be_followed(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "Shape.php");
    window.press(cx, key());
    window.wait_label(
        cx,
        "calls-message",
        "制限モードでは言語サーバーが動かないので、呼び出しを調べられません",
    );
}

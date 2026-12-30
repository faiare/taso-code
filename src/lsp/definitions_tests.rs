//! 実装と型定義を尋ねる結合テスト。偽のサーバー（`super::tests::fake_language_server`）を動かす。

use std::fs;
use std::path::Path;

use anyhow::Result;
use gpui_kit::component::input::EditorState;
use gpui_kit::{Entity, Task, TestAppContext};
use lsp_types::{Position, Range};
use serde_json::{Value, json};

use super::multi_server_tests::{Fixture, Seen, Session};
use super::tests::{hold, logged, new_editor, open_window, wait_until};
use super::{Encoding, Goto, Place, uri};

const IMPLEMENTATION: &str = "textDocument/implementation";
const TYPE_DEFINITION: &str = "textDocument/typeDefinition";
const TEXT: &str = "<?php\n/* 😀 */ hello();\n";

fn range(line: u32, start: u32, end: u32) -> Range {
    Range::new(Position::new(line, start), Position::new(line, end))
}

fn location(path: &Path, range: Range) -> Value {
    json!({"uri": uri::from_path(path).unwrap(), "range": range})
}

/// 実装と型定義に答えるサーバー。
fn answering(results: &Value) -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "implementationProvider": true,
            "typeDefinitionProvider": {}
        },
        "results": results
    })
}

fn unable() -> Value {
    json!({"capabilities": {"textDocumentSync": 2, "implementationProvider": false}})
}

/// 「hello」にカーソルを置いて尋ねる。
fn ask(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
    goto: Goto,
) -> Task<Result<Vec<Place>>> {
    cx.update(|cx| {
        let offset = TEXT.find("hello").unwrap();
        editor.update(cx, |state, cx| {
            state.set_selected_range(offset..offset, cx);
        });
        session
            .servers
            .update(cx, |servers, cx| servers.find_places(goto, editor, cx))
    })
}

fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    wait_until(cx, |_| task.is_ready());
    cx.foreground_executor().block_on(task)
}

async fn opened(cx: &mut TestAppContext, fixture: &Fixture) -> (Session, Entity<EditorState>) {
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("web.php"), TEXT);
    (session, editor)
}

fn php_only(config: &Value) -> Fixture {
    let fixture = Fixture::empty();
    fixture.install_php_server(config);
    fixture
}

#[gpui_kit::test]
async fn implementations_and_type_definitions_are_asked_at_the_caret(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let (own, other) = (fixture.root.join("web.php"), fixture.root.join("b.php"));
    fixture.install_php_server(&answering(&json!({
        IMPLEMENTATION: [location(&own, range(1, 9, 14)), location(&other, range(3, 9, 14))],
        // `LocationLink` の形。
        TYPE_DEFINITION: [{
            "targetUri": uri::from_path(&other).unwrap(),
            "targetRange": range(3, 0, 20),
            "targetSelectionRange": range(3, 9, 14)
        }]
    })));
    let (session, editor) = opened(cx, &fixture).await;

    let task = ask(cx, &session, &editor, Goto::Implementation);
    let in_other = Place {
        path: other,
        range: range(3, 9, 14),
        encoding: Encoding::Utf16,
    };
    assert_eq!(
        finish(cx, task).unwrap(),
        [
            // 同じファイルの位置は、エディタの単位（絵文字も 1 文字）になる。
            Place {
                path: own,
                range: range(1, 8, 13),
                encoding: Encoding::Utf32,
            },
            in_other.clone(),
        ]
    );
    let task = ask(cx, &session, &editor, Goto::TypeDefinition);
    assert_eq!(finish(cx, task).unwrap(), [in_other]);
    for method in [IMPLEMENTATION, TYPE_DEFINITION] {
        let asked = logged(&fixture.php_log, method);
        assert_eq!(asked.len(), 1);
        assert_eq!(
            asked[0]["params"]["position"],
            json!({"line": 1, "character": 9})
        );
    }
}

#[gpui_kit::test]
async fn servers_without_the_capability_are_not_asked(cx: &mut TestAppContext) {
    let fixture = php_only(&unable());
    let (session, editor) = opened(cx, &fixture).await;
    for goto in [Goto::Implementation, Goto::TypeDefinition] {
        let task = ask(cx, &session, &editor, goto);
        let error = finish(cx, task).unwrap_err().to_string();
        assert!(error.contains("対応していません"), "{error}");
    }
    assert_eq!(logged(&fixture.php_log, IMPLEMENTATION).len(), 0);
    assert_eq!(logged(&fixture.php_log, TYPE_DEFINITION).len(), 0);
}

#[gpui_kit::test]
async fn an_answer_of_another_server_is_used(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&unable(), &json!({}));
    let other = fixture.root.join("b.php");
    fixture.install_laravel(&answering(
        &json!({IMPLEMENTATION: location(&other, range(0, 1, 2))}),
    ));
    let (session, editor) = opened(cx, &fixture).await;
    let task = ask(cx, &session, &editor, Goto::Implementation);
    assert_eq!(finish(cx, task).unwrap().len(), 1);
}

#[gpui_kit::test]
async fn asking_while_the_server_starts_waits_for_it(cx: &mut TestAppContext) {
    let fixture = php_only(&answering(&json!({IMPLEMENTATION: null})));
    fs::write(hold(&fixture.php_log), "").unwrap();
    let (session, editor) = opened(cx, &fixture).await;
    let task = ask(cx, &session, &editor, Goto::Implementation);
    cx.run_until_parked();
    assert!(!task.is_ready());

    fs::remove_file(hold(&fixture.php_log)).unwrap();
    // 見つからないことは、エラーにしない。
    assert_eq!(finish(cx, task).unwrap(), []);
}

#[gpui_kit::test]
async fn failures_and_files_without_a_server_tell_the_reason(cx: &mut TestAppContext) {
    let fixture = php_only(&answering(&json!({
        IMPLEMENTATION: {"error": {"code": -32603, "message": "broken"}}
    })));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("web.php"), TEXT);
    let task = ask(cx, &session, &editor, Goto::Implementation);
    assert_eq!(finish(cx, task).unwrap_err().to_string(), "broken");

    let plain = new_editor(cx, window, TEXT);
    let task = ask(cx, &session, &plain, Goto::Implementation);
    let error = finish(cx, task).unwrap_err().to_string();
    assert!(error.contains("言語サーバーがありません"), "{error}");
}

#[gpui_kit::test]
async fn opening_a_place_moves_as_going_to_a_definition_does(cx: &mut TestAppContext) {
    let fixture = php_only(&answering(&json!({})));
    let (session, editor) = opened(cx, &fixture).await;
    let place = |name: &str, line| Place {
        path: fixture.root.join(name),
        range: range(line, 2, 4),
        encoding: Encoding::Utf32,
    };
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.open_place(place("web.php", 1), &editor, cx);
            // 答えの後に短くなったファイルでも、落ちない。
            servers.open_place(place("web.php", 100), &editor, cx);
            servers.open_place(place("b.php", 1), &editor, cx);
        });
    });
    assert_eq!(
        *session.events.borrow(),
        [
            Seen::MovedWithin(Position::new(0, 0)),
            Seen::MovedWithin(Position::new(1, 4)),
            Seen::Open(fixture.root.join("b.php"), Encoding::Utf32),
        ]
    );
}

//! 使用箇所を尋ねる結合テスト。偽のサーバー（`super::tests::fake_language_server`）を動かす。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use gpui_kit::component::input::EditorState;
use gpui_kit::{AppContext as _, Entity, Task, TestAppContext};
use lsp_types::Position;
use serde_json::{Value, json};

use super::multi_server_tests::{Fixture, Session};
use super::tests::{hold, logged, new_editor, open_window, wait_until};
use super::{Encoding, LanguageServers, Reference, uri};

const REFERENCES: &str = "textDocument/references";
const DEFINITION: &str = "textDocument/definition";

fn location(path: &Path, line: u32, start: u32, end: u32) -> Value {
    json!({
        "uri": uri::from_path(path).unwrap(),
        "range": {
            "start": {"line": line, "character": start},
            "end": {"line": line, "character": end}
        }
    })
}

/// 使用箇所と定義に答えるサーバー。
fn finding(references: &Value, definition: &Value) -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "referencesProvider": true
        },
        "results": {REFERENCES: references, DEFINITION: definition}
    })
}

/// 使用箇所の検索に対応していないサーバー。
fn unable() -> Value {
    json!({"capabilities": {"textDocumentSync": 2}})
}

/// `editor` の `offset` にカーソルを置いて尋ねる。
fn find(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
    offset: usize,
) -> Task<Result<Vec<Reference>>> {
    cx.update(|cx| {
        editor.update(cx, |state, cx| {
            state.set_selected_range(offset..offset, cx);
        });
        let symbol = session
            .servers
            .read(cx)
            .symbol_to_find(editor, cx)
            .unwrap()
            .unwrap();
        session
            .servers
            .update(cx, |_, cx| LanguageServers::find_references(symbol, cx))
    })
}

/// 答えが届くまで待つ。`await` すると、サーバーが答える前に時計だけが進んで打ち切られる。
fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    wait_until(cx, |_| task.is_ready());
    cx.foreground_executor().block_on(task)
}

fn find_now(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
) -> Result<Vec<Reference>> {
    let task = find(cx, session, editor, on_hello());
    finish(cx, task)
}

fn reference(path: &Path, at: (u32, u32), encoding: Encoding, is_declaration: bool) -> Reference {
    Reference {
        path: path.to_path_buf(),
        position: Position::new(at.0, at.1),
        encoding,
        is_declaration,
    }
}

const TEXT: &str = "<?php\n/* 😀 */ hello();\n";

fn on_hello() -> usize {
    TEXT.find("hello").unwrap() + 2
}

fn web(fixture: &Fixture) -> PathBuf {
    fixture.root.join("web.php")
}

#[gpui_kit::test]
async fn every_server_of_the_file_is_asked_in_its_own_encoding(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &json!({}));
    let (path, other) = (web(&fixture), fixture.root.join("other.php"));
    let declaration = location(&other, 3, 9, 14);
    fixture.install_php_server(&finding(
        &json!([location(&path, 1, 9, 14), declaration]),
        &declaration,
    ));
    let mut laravel = finding(&json!([location(&path, 1, 11, 16)]), &Value::Null);
    laravel["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove("positionEncoding");
    fixture.install_laravel(&laravel);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, TEXT);

    let found = find_now(cx, &session, &editor).unwrap();

    assert_eq!(
        found,
        [
            reference(&path, (1, 9), Encoding::Utf16, false),
            reference(&other, (3, 9), Encoding::Utf16, true),
            reference(&path, (1, 11), Encoding::Utf8, false),
        ]
    );
    // 名前の始まりを、それぞれの数え方で尋ねる。
    for (log, column) in [(&fixture.php_log, 9), (&fixture.laravel_log, 11)] {
        let asked = logged(log, REFERENCES);
        assert_eq!(asked.len(), 1);
        let params = &asked[0]["params"];
        assert_eq!(params["position"], json!({"line": 1, "character": column}));
        assert_eq!(params["context"], json!({"includeDeclaration": true}));
    }
}

#[gpui_kit::test]
async fn a_server_that_cannot_find_usages_is_not_asked(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &unable());
    let path = web(&fixture);
    fixture.install_php_server(&finding(
        &json!([location(&path, 1, 9, 14)]),
        &json!({"error": {"code": -32603, "message": "broken"}}),
    ));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, TEXT);

    let found = find_now(cx, &session, &editor).unwrap();

    // 定義を答えられなくても、使用箇所は出す。
    assert_eq!(found, [reference(&path, (1, 9), Encoding::Utf16, false)]);
    assert_eq!(logged(&fixture.laravel_log, REFERENCES), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn the_reason_is_told_when_no_server_can_answer(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&unable());
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &web(&fixture), TEXT);

    let error = find_now(cx, &session, &editor).unwrap_err();
    assert_eq!(
        error.to_string(),
        "このファイルの言語サーバーは、使用箇所の検索に対応していません"
    );

    let unknown = new_editor(cx, window, "hello");
    let error = cx
        .read(|cx| session.servers.read(cx).symbol_to_find(&unknown, cx).err())
        .unwrap();
    assert_eq!(
        error.to_string(),
        "このファイルに対応する言語サーバーがありません"
    );
}

#[gpui_kit::test]
async fn a_failure_is_told_only_when_no_server_answered(cx: &mut TestAppContext) {
    let failure = json!({"error": {"code": -32603, "message": "broken"}});
    let fixture = Fixture::laravel(&json!({}), &finding(&failure, &Value::Null));
    let path = web(&fixture);
    let mut php = finding(&json!([]), &Value::Null);
    php["answers"] = json!({REFERENCES: [[location(&path, 1, 9, 14)], [], failure]});
    fixture.install_php_server(&php);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, TEXT);

    let found = find_now(cx, &session, &editor).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(find_now(cx, &session, &editor).unwrap(), []);

    let error = find_now(cx, &session, &editor).unwrap_err();
    assert!(error.to_string().contains("broken"), "{error:#}");
}

#[gpui_kit::test]
async fn a_search_waits_for_the_server_to_start_and_notices_edits(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let path = web(&fixture);
    fixture.install_php_server(&finding(&json!([location(&path, 1, 9, 14)]), &Value::Null));
    fs::write(hold(&fixture.php_log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, TEXT);
    let edited = session.open(cx, window, &fixture.root.join("edited.php"), TEXT);

    let waiting = find(cx, &session, &editor, on_hello());
    let outdated = find(cx, &session, &edited, on_hello());
    cx.update_window(window, |_, window, cx| {
        edited.update(cx, |state, cx| state.set_value("<?php\n", window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    fs::remove_file(hold(&fixture.php_log)).unwrap();

    assert_eq!(finish(cx, waiting).unwrap().len(), 1);
    assert_eq!(
        finish(cx, outdated).unwrap_err().to_string(),
        "待っている間にファイルが編集されました。もう一度行ってください"
    );
}

#[gpui_kit::test]
async fn a_search_nobody_waits_for_is_cancelled(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let path = web(&fixture);
    let held = fixture.root.join("held");
    fs::write(&held, "").unwrap();
    let mut config = finding(&json!([]), &Value::Null);
    config["holdAnswer"] = json!({REFERENCES: held});
    fixture.install_php_server(&config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, TEXT);

    let search = find(cx, &session, &editor, on_hello());
    wait_until(cx, |_| !logged(&fixture.php_log, REFERENCES).is_empty());
    drop(search);
    cx.run_until_parked();
    fs::remove_file(held).unwrap();

    let id = logged(&fixture.php_log, REFERENCES)[0]["id"].clone();
    wait_until(cx, |_| {
        logged(&fixture.php_log, "$/cancelRequest")
            .iter()
            .any(|cancel| cancel["params"]["id"] == id)
    });
}

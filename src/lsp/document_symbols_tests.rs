//! シンボルを尋ねる結合テスト。偽のサーバー（`super::tests::fake_language_server`）を動かす。

use anyhow::Result;
use gpui_kit::component::input::EditorState;
use gpui_kit::{Entity, Task, TestAppContext};
use lsp_types::SymbolKind;
use serde_json::{Value, json};

use super::multi_server_tests::{Fixture, OPEN, Session};
use super::tests::{hold, logged, open_window, wait_until};
use super::{LanguageServers, ServerKind};
use crate::file_symbols::FileSymbols;

const SYMBOLS: &str = "textDocument/documentSymbol";
const TEXT: &str = "<?php\nclass A {\n/*😀*/ function b() {}\n}\nfunction c() {}\n";

fn range(from: (u32, u32), to: (u32, u32)) -> Value {
    json!({
        "start": {"line": from.0, "character": from.1},
        "end": {"line": to.0, "character": to.1}
    })
}

fn nested(name: &str, range: &Value, selection: &Value, children: &[Value]) -> Value {
    json!({
        "name": name, "detail": "one\n  two", "kind": 5,
        "range": range, "selectionRange": selection, "children": children
    })
}

/// 古い形の答え。
fn flat(name: &str, range: &Value) -> Value {
    json!({"name": name, "kind": 12, "location": {"uri": "file:///a.php", "range": range}})
}

/// シンボルに答えるサーバー。
fn listing(symbols: &Value) -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "documentSymbolProvider": true
        },
        "results": {SYMBOLS: symbols}
    })
}

/// `b` を含む `A` と、`c`。列は UTF-16。順は、書かれた順でない。
fn hierarchy() -> Value {
    let b = nested("b", &range((2, 7), (2, 22)), &range((2, 16), (2, 17)), &[]);
    json!([
        nested("c", &range((4, 0), (4, 15)), &range((4, 9), (4, 10)), &[]),
        nested("A", &range((1, 0), (3, 1)), &range((1, 6), (1, 7)), &[b]),
    ])
}

fn unable() -> Value {
    json!({"capabilities": {"textDocumentSync": 2, "documentSymbolProvider": false}})
}

fn ask(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
) -> Task<Result<FileSymbols>> {
    let editor = editor.clone();
    cx.update(|cx| {
        session
            .servers
            .update(cx, |_, cx| LanguageServers::symbols_in(editor, cx))
    })
}

/// 答えが届くまで待つ。`await` すると、サーバーが答える前に時計だけが進んで打ち切られる。
fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    wait_until(cx, |_| task.is_ready());
    cx.foreground_executor().block_on(task)
}

/// 1 行に 1 つ、深さだけ字下げした名前と、移動する先の本文。
fn listed(found: &FileSymbols) -> Vec<String> {
    found
        .symbols
        .iter()
        .map(|symbol| {
            let text = found.text.to_string();
            let target: String = text[symbol.target..].chars().take(4).collect();
            format!("{}{}: {target}", "  ".repeat(symbol.depth), symbol.name)
        })
        .collect()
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
async fn nested_symbols_are_listed_in_the_order_of_the_file(cx: &mut TestAppContext) {
    let fixture = php_only(&listing(&hierarchy()));
    let (session, editor) = opened(cx, &fixture).await;

    let task = ask(cx, &session, &editor);
    let found = finish(cx, task).unwrap();

    assert_eq!(listed(&found), ["A: A {\n", "  b: b() ", "c: c() "]);
    assert_eq!(found.symbols[0].detail, "one two");
    assert_eq!(found.symbols[0].kind, SymbolKind::CLASS);
    let initialize = &logged(&fixture.php_log, "initialize")[0]["params"];
    let declared = &initialize["capabilities"]["textDocument"]["documentSymbol"];
    assert_eq!(declared["hierarchicalDocumentSymbolSupport"], json!(true));
    let kinds: Vec<u32> = (1..=26).collect();
    assert_eq!(declared["symbolKind"]["valueSet"], json!(kinds));
}

#[gpui_kit::test]
async fn the_older_flat_answer_is_nested_by_its_ranges(cx: &mut TestAppContext) {
    let fixture = php_only(&listing(&json!([
        flat("b", &range((2, 7), (2, 22))),
        flat("A", &range((1, 0), (3, 1))),
        flat("c", &range((4, 0), (4, 15))),
    ])));
    let (session, editor) = opened(cx, &fixture).await;

    let task = ask(cx, &session, &editor);

    let found = finish(cx, task).unwrap();
    assert_eq!(listed(&found), ["A: clas", "  b: func", "c: func"]);
}

#[gpui_kit::test]
async fn the_answers_of_the_servers_are_merged_in_their_own_encodings(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&listing(&hierarchy()), &json!({}));
    // Laravel LSP は、列を UTF-8 で数える。
    let mut laravel = listing(&json!([
        nested("b", &range((2, 9), (2, 24)), &range((2, 18), (2, 19)), &[]),
        nested(
            "route",
            &range((2, 20), (2, 21)),
            &range((2, 20), (2, 21)),
            &[]
        ),
    ]));
    laravel["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove("positionEncoding");
    fixture.install_laravel(&laravel);
    let (session, editor) = opened(cx, &fixture).await;
    wait_until(cx, |_| {
        !logged(&fixture.php_log, OPEN).is_empty() && !logged(&fixture.laravel_log, OPEN).is_empty()
    });

    let task = ask(cx, &session, &editor);

    let found = finish(cx, task).unwrap();
    assert_eq!(
        listed(&found),
        ["A: A {\n", "  b: b() ", "    route: ) {}", "c: c() "]
    );
}

#[gpui_kit::test]
async fn a_server_that_can_answer_is_not_kept_waiting_for_the_others(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&listing(&hierarchy()), &listing(&json!([])));
    let held = hold(&fixture.laravel_log);
    std::fs::write(&held, "").unwrap();
    let (session, editor) = opened(cx, &fixture).await;
    wait_until(cx, |_| !logged(&fixture.php_log, OPEN).is_empty());

    let task = ask(cx, &session, &editor);

    assert_eq!(finish(cx, task).unwrap().symbols.len(), 3);
    assert_eq!(logged(&fixture.laravel_log, "initialize"), [] as [Value; 0]);
    std::fs::remove_file(held).unwrap();
}

#[gpui_kit::test]
async fn a_starting_server_is_waited_for(cx: &mut TestAppContext) {
    let fixture = php_only(&listing(&hierarchy()));
    let held = hold(&fixture.php_log);
    std::fs::write(&held, "").unwrap();
    let (session, editor) = opened(cx, &fixture).await;

    let task = ask(cx, &session, &editor);
    cx.run_until_parked();
    assert!(!task.is_ready());
    std::fs::remove_file(held).unwrap();

    assert_eq!(finish(cx, task).unwrap().symbols.len(), 3);
}

#[gpui_kit::test]
async fn servers_that_cannot_list_symbols_are_not_asked(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(
        &unable(),
        &listing(&json!([flat("x", &range((1, 0), (1, 5)))])),
    );
    let (session, editor) = opened(cx, &fixture).await;
    wait_until(cx, |_| !logged(&fixture.laravel_log, OPEN).is_empty());
    let task = ask(cx, &session, &editor);
    assert_eq!(finish(cx, task).unwrap().symbols.len(), 1);
    assert_eq!(logged(&fixture.php_log, SYMBOLS), [] as [Value; 0]);

    let fixture = php_only(&unable());
    let (session, editor) = opened(cx, &fixture).await;
    let task = ask(cx, &session, &editor);
    let error = finish(cx, task).err().unwrap();
    assert_eq!(
        error.to_string(),
        "このファイルの言語サーバーは、シンボルの一覧に対応していません"
    );
    assert_eq!(logged(&fixture.php_log, SYMBOLS), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn the_reason_is_told_when_no_server_answers(cx: &mut TestAppContext) {
    let mut failing = listing(&Value::Null);
    failing["results"][SYMBOLS] = json!({"error": {"code": -32603, "message": "broken"}});
    let fixture = php_only(&failing);
    let (session, editor) = opened(cx, &fixture).await;
    let task = ask(cx, &session, &editor);
    assert_eq!(finish(cx, task).err().unwrap().to_string(), "broken");

    // 見せるサーバーのないファイル。
    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.close_document(&editor, cx));
    });
    let task = ask(cx, &session, &editor);
    assert_eq!(
        finish(cx, task).err().unwrap().to_string(),
        "このファイルに対応する言語サーバーがありません"
    );
    assert!(session.uses(cx, ServerKind::Php));
}

#[gpui_kit::test]
async fn a_refusal_while_loading_is_asked_again(cx: &mut TestAppContext) {
    let refusal = json!({"error": {"code": -32801, "message": "content modified"}});
    let mut config = listing(&hierarchy());
    // 尋ね直しは 3 回まで。その後、準備を待って、もう一度尋ねる。
    config["answers"] = json!({SYMBOLS: vec![refusal; 4]});
    let fixture = php_only(&config);
    let (session, editor) = opened(cx, &fixture).await;

    let task = ask(cx, &session, &editor);

    assert_eq!(finish(cx, task).unwrap().symbols.len(), 3);
    assert_eq!(logged(&fixture.php_log, SYMBOLS).len(), 5);
}

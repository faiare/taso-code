//! 補完の候補を、打つだけで出して Tab・Enter で入れる流れ。
//!
//! 偽の php-taso-lsp（`lsp::tests::FakePhpServer`）を使う。

use std::fs;

use gpui_kit::TestAppContext;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use lsp_types::CompletionTextEdit;
use serde_json::{Value, json};

use super::{Dir, Win, open_file, open_trusted, secondary, start, wait_for};
use crate::lsp::tests::{FakePhpServer, logged, project};
use crate::workbench::tests::language_servers;

/// カーソルを置く 2 行目が空のファイル。
const SOURCE: &str = "<?php\n";

const REQUEST: &str = "textDocument/completion";

/// `labels` の候補を、この順に勧める答え。置き換える範囲は言わない。
fn candidates(labels: &[&str]) -> Value {
    labels
        .iter()
        .enumerate()
        .map(|(ix, label)| json!({"label": label, "sortText": format!("{ix:02}")}))
        .collect()
}

/// `labels` を答える偽のサーバーを使うプロジェクトで、`index.php` の 2 行目にカーソルを置く。
fn php_editor(cx: &mut TestAppContext, labels: &[&str]) -> (Dir, Dir, FakePhpServer, Win) {
    php_editor_answering(cx, &candidates(labels))
}

/// [`php_editor`] の、補完の要求への答えをそのまま渡す版。
fn php_editor_answering(cx: &mut TestAppContext, answer: &Value) -> (Dir, Dir, FakePhpServer, Win) {
    php_editor_with(cx, answer, "{}")
}

/// [`php_editor_answering`] の、設定のファイルの中身を渡す版。
fn php_editor_with(
    cx: &mut TestAppContext,
    answer: &Value,
    settings: &str,
) -> (Dir, Dir, FakePhpServer, Win) {
    let php = FakePhpServer::new(&json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "completionProvider": {"triggerCharacters": [">", "$"]}
        },
        "results": {REQUEST: answer}
    }));
    let project = Dir::with_files(&[("index.php", SOURCE)]);
    let data = Dir::with_files(&[("settings.json", settings)]);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| php.serve(servers)));
    open_file(cx, window, &project, "index.php");
    wait_for(cx, "サーバーがファイルを開くの", |_| {
        !logged(php.log(), "textDocument/didOpen").is_empty()
    });
    window.press(cx, "down");
    (project, data, php, window)
}

/// 1 文字ずつ打つ。
pub(super) fn type_chars(cx: &mut TestAppContext, window: Win, text: &str) {
    for ch in text.chars() {
        window.input(cx, &ch.to_string());
    }
}

/// フォーカスのあるエディタの、開いている補完の候補。前に打った文字への答えが残っている間は
/// `None`（置き換える範囲の終わりが、カーソルに追いついていない）。
pub(super) fn menu(cx: &mut TestAppContext, window: Win) -> Option<Vec<String>> {
    window.frame(cx, |window, cx| match window.focused_input(cx) {
        Some(AnyInputState::Editor(state)) => {
            let state = state.read(cx);
            let menu = state.completion_menu_state();
            let cursor = state.cursor_position();
            let fresh = menu.items.iter().all(|item| {
                matches!(
                    &item.text_edit,
                    Some(CompletionTextEdit::Edit(edit)) if edit.range.end == cursor
                )
            });
            (menu.open && fresh).then(|| menu.items.iter().map(|item| item.label.clone()).collect())
        }
        _ => None,
    })
}

fn menu_open(cx: &mut TestAppContext, window: Win) -> bool {
    window.frame(cx, |window, cx| match window.focused_input(cx) {
        Some(AnyInputState::Editor(state)) => state.read(cx).completion_menu_state().open,
        _ => false,
    })
}

#[track_caller]
fn wait_menu(cx: &mut TestAppContext, window: Win, labels: &[&str]) {
    wait_for(cx, &format!("補完の候補 {labels:?}"), |cx| {
        menu(cx, window).is_some_and(|found| found == labels)
    });
}

#[track_caller]
fn wait_menu_closed(cx: &mut TestAppContext, window: Win) {
    wait_for(cx, "補完の候補が閉じるの", |cx| {
        !menu_open(cx, window)
    });
}

/// `count` 件目の補完の要求がサーバーに届くまで待つ。
#[track_caller]
fn wait_requests(cx: &mut TestAppContext, php: &FakePhpServer, count: usize) {
    wait_for(cx, &format!("{count} 件目の補完の要求"), |_| {
        logged(php.log(), REQUEST).len() >= count
    });
}

#[gpui_kit::test]
fn typing_a_word_shows_the_matching_candidates_and_tab_inserts_the_selected_one(
    cx: &mut TestAppContext,
) {
    let (_project, _data, _php, window) =
        php_editor(cx, &["format_date", "array_map", "format_money"]);

    type_chars(cx, window, "form");
    wait_menu(cx, window, &["format_date", "format_money"]);
    window.press(cx, "tab");

    window.wait_editor(cx, "<?php\nformat_date");
    wait_menu_closed(cx, window);
}

#[gpui_kit::test]
fn tab_inserts_the_candidate_chosen_with_the_down_key(cx: &mut TestAppContext) {
    let (_project, _data, _php, window) = php_editor(cx, &["format_date", "format_money"]);

    type_chars(cx, window, "form");
    wait_menu(cx, window, &["format_date", "format_money"]);
    window.press(cx, "down");
    window.press(cx, "tab");

    window.wait_editor(cx, "<?php\nformat_money");
    wait_menu_closed(cx, window);
}

#[gpui_kit::test]
fn enter_still_inserts_the_selected_candidate(cx: &mut TestAppContext) {
    let (_project, _data, _php, window) = php_editor(cx, &["format_date"]);

    type_chars(cx, window, "form");
    wait_menu(cx, window, &["format_date"]);
    window.press(cx, "enter");

    window.wait_editor(cx, "<?php\nformat_date");
    wait_menu_closed(cx, window);
}

#[gpui_kit::test]
fn tab_indents_as_before_when_no_candidate_is_shown(cx: &mut TestAppContext) {
    let (_project, _data, _php, window) = php_editor(cx, &["format_date"]);
    assert!(!menu_open(cx, window));

    window.press(cx, "tab");

    let text = window.editor_text(cx).expect("editor has focus");
    let added = text.strip_prefix(SOURCE).expect("the first line is kept");
    assert!(
        !added.is_empty() && added.chars().all(char::is_whitespace),
        "{text:?}"
    );
    assert!(!menu_open(cx, window));
}

#[gpui_kit::test]
fn the_server_is_told_whether_a_word_or_a_trigger_character_was_typed(cx: &mut TestAppContext) {
    let (_project, _data, php, window) = php_editor(cx, &[]);

    // `-` は語でも、サーバーの言う文字でもないので、尋ねない。
    for (typed, requests) in [("$", 1), ("a", 2), ("-", 2), (">", 3)] {
        window.input(cx, typed);
        wait_requests(cx, &php, requests);
    }

    let contexts: Vec<_> = logged(php.log(), REQUEST)
        .iter()
        .map(|request| {
            let context = &request["params"]["context"];
            (
                context["triggerKind"].as_u64(),
                context["triggerCharacter"].as_str().map(str::to_owned),
            )
        })
        .collect();
    assert_eq!(
        contexts,
        [
            (Some(2), Some("$".to_owned())),
            (Some(1), None),
            (Some(2), Some(">".to_owned())),
        ]
    );
}

#[gpui_kit::test]
fn a_completion_is_asked_after_the_server_is_told_of_the_typed_character(cx: &mut TestAppContext) {
    const TYPED: [&str; 3] = ["f", "o", "r"];
    let (_project, _data, php, window) = php_editor(cx, &["format_date"]);

    for (ix, typed) in TYPED.iter().enumerate() {
        window.input(cx, typed);
        wait_requests(cx, &php, ix + 1);
    }

    // ログは 1 行 1 メッセージで、受け取った順に並ぶ。
    let log = fs::read_to_string(php.log()).expect("read log");
    let mut changed = None;
    let mut asked_after = Vec::new();
    for line in log.lines() {
        let message: Value = serde_json::from_str(line).expect("json line");
        match message["method"].as_str() {
            Some("textDocument/didChange") => {
                changed = message["params"]["contentChanges"][0]["text"]
                    .as_str()
                    .map(str::to_owned);
            }
            Some(REQUEST) => asked_after.push(changed.clone()),
            _ => {}
        }
    }
    let expected: Vec<_> = TYPED
        .iter()
        .map(|typed| Some((*typed).to_owned()))
        .collect();
    assert_eq!(asked_after, expected, "{log}");
}

#[gpui_kit::test]
fn a_number_being_typed_is_not_completed(cx: &mut TestAppContext) {
    let (_project, _data, php, window) = php_editor(cx, &["1234", "format_date"]);

    type_chars(cx, window, "12");
    assert!(!menu_open(cx, window));
    // 後の語の要求が届けば、それより前に送った要求も届いている。
    type_chars(cx, window, " fo");
    wait_menu(cx, window, &["format_date"]);

    let requests = logged(php.log(), REQUEST);
    assert_ne!(requests, [] as [Value; 0]);
    // `12 ` の後（4 列目から）で打った語についてだけ尋ねる。
    assert!(
        requests.iter().all(|request| {
            request["params"]["position"]["character"]
                .as_u64()
                .is_some_and(|column| column >= 4)
        }),
        "{requests:?}"
    );
}

/// スニペットを求めていないのに返す、置き換える範囲のない候補。
fn snippet_candidate(label: &str, snippet: &str) -> Value {
    json!([{"label": label, "insertText": snippet, "insertTextFormat": 2}])
}

#[gpui_kit::test]
fn a_snippet_is_inserted_as_plain_text_with_the_cursor_at_its_first_stop(cx: &mut TestAppContext) {
    let answer = snippet_candidate("var", "var(${1:--a}, $2);$0");
    let (_project, _data, _php, window) = php_editor_answering(cx, &answer);

    type_chars(cx, window, "va");
    wait_menu(cx, window, &["var"]);
    window.press(cx, "tab");

    window.wait_editor(cx, "<?php\nvar(--a, );");
    wait_menu_closed(cx, window);
    window.input(cx, "x");
    window.wait_editor(cx, "<?php\nvar(--ax, );");
}

#[gpui_kit::test]
fn a_snippet_that_replaces_nothing_keeps_the_cursor_at_its_stop(cx: &mut TestAppContext) {
    let answer = snippet_candidate("name", "name($0);");
    let (_project, _data, _php, window) = php_editor_answering(cx, &answer);

    type_chars(cx, window, "->");
    wait_menu(cx, window, &["name"]);
    window.press(cx, "tab");

    window.wait_editor(cx, "<?php\n->name();");
    wait_menu_closed(cx, window);
    window.input(cx, "x");
    window.wait_editor(cx, "<?php\n->name(x);");
}

#[gpui_kit::test]
fn one_undo_reverts_the_whole_accepted_snippet(cx: &mut TestAppContext) {
    let answer = snippet_candidate("name", "name($0);");
    let (_project, _data, _php, window) = php_editor_answering(cx, &answer);

    type_chars(cx, window, "->");
    wait_menu(cx, window, &["name"]);
    window.press(cx, "tab");
    window.wait_editor(cx, "<?php\n->name();");
    wait_menu_closed(cx, window);
    window.press(cx, &secondary("z"));

    window.wait_editor(cx, "<?php\n->");
}

/// 引数のある `run_all` と、ない `run_now`。
fn functions() -> Value {
    json!([
        {"label": "run_all", "kind": 3, "detail": "function run_all(int $a): int"},
        {"label": "run_now", "kind": 3, "detail": "function run_now(): int"}
    ])
}

/// `typed` を打って、`label` だけになった候補を確定する。
#[track_caller]
fn accept(cx: &mut TestAppContext, window: Win, typed: &str, label: &str) {
    type_chars(cx, window, typed);
    wait_menu(cx, window, &[label]);
    window.press(cx, "tab");
    wait_menu_closed(cx, window);
}

#[gpui_kit::test]
fn an_accepted_function_is_called_and_typed_parentheses_are_not_doubled(cx: &mut TestAppContext) {
    let (_project, _data, _php, window) = php_editor_answering(cx, &functions());

    accept(cx, window, "run_a", "run_all");
    window.wait_editor(cx, "<?php\nrun_all()");
    type_chars(cx, window, "(1);");
    window.wait_editor(cx, "<?php\nrun_all(1);");

    accept(cx, window, " run_n", "run_now");
    window.wait_editor(cx, "<?php\nrun_all(1); run_now()");
    type_chars(cx, window, ";");
    window.wait_editor(cx, "<?php\nrun_all(1); run_now();");

    accept(cx, window, " run_n", "run_now");
    type_chars(cx, window, "();");
    window.wait_editor(cx, "<?php\nrun_all(1); run_now(); run_now();");
}

#[gpui_kit::test]
fn a_parenthesis_typed_later_in_an_accepted_call_is_inserted(cx: &mut TestAppContext) {
    let (_project, _data, _php, window) = php_editor_answering(cx, &functions());

    accept(cx, window, "run_a", "run_all");
    // 読み飛ばすのは、確定した直後の 1 つだけ。
    type_chars(cx, window, "((1)");
    window.wait_editor(cx, "<?php\nrun_all((1))");
}

#[gpui_kit::test]
fn one_undo_reverts_an_accepted_call(cx: &mut TestAppContext) {
    let (_project, _data, _php, window) = php_editor_answering(cx, &functions());

    for (typed, label) in [("run_a", "run_all"), ("run_n", "run_now")] {
        accept(cx, window, typed, label);
        window.wait_editor(cx, &format!("<?php\n{label}()"));
        window.press(cx, &secondary("z"));
        window.wait_editor(cx, &format!("<?php\n{typed}"));
        for _ in typed.chars() {
            window.press(cx, "backspace");
        }
    }
}

#[gpui_kit::test]
fn the_vim_repeat_inserts_an_accepted_call_again(cx: &mut TestAppContext) {
    let (_project, _data, _php, window) = php_editor_with(cx, &functions(), r#"{"keymap": "vim"}"#);

    window.input(cx, "o");
    accept(cx, window, "run_a", "run_all");
    type_chars(cx, window, "(1");
    window.press(cx, "escape");
    window.wait_editor(cx, "<?php\nrun_all(1)\n");
    window.input(cx, ".");
    window.wait_editor(cx, "<?php\nrun_all(1)\nrun_all(1)\n");
    window.input(cx, "u");
    window.wait_editor(cx, "<?php\nrun_all(1)\n");
}

/// 偽の TypeScript 7 が `completions` を答えるプロジェクトの、空にした `src/main.ts`。
fn typescript_editor(
    cx: &mut TestAppContext,
    results: &Value,
) -> (crate::lsp::tests::Project, Dir, Win) {
    let project = project("7.1.2");
    project.configure(&json!({
        "capabilities": {
            "textDocumentSync": 2,
            "completionProvider": {"resolveProvider": true, "triggerCharacters": ["."]},
            "signatureHelpProvider": {"triggerCharacters": ["("]}
        },
        "results": results
    }));
    fs::write(&project.file, "").expect("empty the file");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    let file = project.file.clone();
    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &file.display().to_string());
    window.wait_editor(cx, "");
    wait_for(cx, "サーバーがファイルを開くの", |_| {
        !logged(&project.log, "textDocument/didOpen").is_empty()
    });
    (project, data, window)
}

#[gpui_kit::test]
fn the_arguments_and_the_import_of_a_candidate_are_asked_before_it_is_shown(
    cx: &mut TestAppContext,
) {
    let start = json!({"line": 0, "character": 0});
    let candidate = json!({"label": "runNow", "kind": 3, "data": {"id": 1}});
    let (project, _data, window) = typescript_editor(
        cx,
        &json!({
            REQUEST: [candidate],
            "completionItem/resolve": {
                "label": "runNow",
                "kind": 3,
                "detail": "function runNow(): void",
                "additionalTextEdits": [{
                    "range": {"start": start, "end": start},
                    "newText": "import { runNow } from \"./a\";\n"
                }]
            }
        }),
    );

    // 前の行の先頭に足す編集が、打っている語と重ならないようにする。
    window.press(cx, "enter");
    accept(cx, window, "run", "runNow");
    window.wait_editor(cx, "import { runNow } from \"./a\";\n\nrunNow()");
    // カーソルは、足した行の分もずれて、呼び出しの後ろにある。
    type_chars(cx, window, "();");
    window.wait_editor(cx, "import { runNow } from \"./a\";\n\nrunNow();");

    // サーバーには、受け取った候補をそのまま返す。
    for request in logged(&project.log, "completionItem/resolve") {
        assert_eq!(request["params"], candidate);
    }
}

#[gpui_kit::test]
fn a_function_passed_to_a_callback_is_not_called(cx: &mut TestAppContext) {
    let (_project, _data, window) = typescript_editor(
        cx,
        &json!({
            REQUEST: [{"label": "runNow", "kind": 3}],
            "textDocument/signatureHelp": {
                "signatures": [{
                    "label": "map(f: (a: number) => void)",
                    "parameters": [{"label": "f: (a: number) => void"}]
                }],
                "activeSignature": 0,
                "activeParameter": 0
            }
        }),
    );

    type_chars(cx, window, "a.map(");
    accept(cx, window, "run", "runNow");
    window.wait_editor(cx, "a.map(runNow)");
}

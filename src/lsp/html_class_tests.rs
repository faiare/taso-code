//! CSS と Tailwind のクラス名を補完する html-class-taso-lsp を使う流れの、偽のサーバーを通すテスト。

use std::path::{Path, PathBuf};

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, Position,
};
use serde_json::{Value, json};

use super::multi_server_tests::{Fixture, OPEN, Seen, Session, opened, script};
use super::tests::{Project, logged, open_window, project, wait_until};
use super::{Package, ServerKind};

const COMPLETION: &str = "textDocument/completion";
const DID_SAVE: &str = "textDocument/didSave";

/// クラス名を書いた TSX。
const TSX: &str = "const a = <p className=\"a\" />;\n";

/// 偽の html-class-taso-lsp を、インストール先に置く。返すのはそのログ。
pub(super) fn install_html_class(fixture: &Fixture, config: &Value) -> PathBuf {
    let log = fixture.root.join("html-class.log");
    let program = fixture.installed_file(
        Package::HtmlClassTasoLsp,
        "html-class-taso-lsp",
        "html-class-taso-lsp",
    );
    script(&program, &log, config);
    log
}

/// 偽の HTML か JSON のサーバー（`node` の役をするスクリプト）を置く。返すのはそのログ。
fn install_web_server(fixture: &Fixture, config: &Value) -> PathBuf {
    let log = fixture.root.join("web.log");
    script(&fixture.bin.join("node"), &log, config);
    for name in ["html", "json"] {
        let program = fixture.installed_file(
            Package::WebServers,
            "vscode-langservers-extracted",
            &format!("node_modules/vscode-langservers-extracted/bin/vscode-{name}-language-server"),
        );
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(program, "").unwrap();
    }
    log
}

/// 偽の TypeScript サーバーを `node_modules` に置いたプロジェクトと、そのルートを使う `Fixture`。
fn typescript_project(config: &Value) -> (Project, Fixture) {
    let project = project("7.1.2");
    project.configure(config);
    let mut fixture = Fixture::empty();
    fixture.root.clone_from(&project.root);
    (project, fixture)
}

/// 2 行目の先頭に `text` を打つ。
fn type_line(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    text: &str,
) {
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(1, 0), window, cx);
            editor.insert(text, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
}

/// `offset` の補完を、`kind` のきっかけで尋ねた答え。
fn complete_at(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    offset: usize,
    kind: CompletionTriggerKind,
) -> Vec<CompletionItem> {
    let task = cx
        .update_window(window, |_, window, cx| {
            let editor = editor.read(cx);
            let text = editor.text().clone();
            let provider = editor.lsp().completion_provider.clone().unwrap();
            let context = CompletionContext {
                trigger_kind: kind,
                trigger_character: None,
            };
            provider.completions(&text, offset, context, window, cx)
        })
        .unwrap();
    wait_until(cx, |_| task.is_ready());
    let Ok(CompletionResponse::Array(items)) = cx.foreground_executor().block_on(task) else {
        panic!("補完の候補がない");
    };
    items
}

/// `name` を開き、ほかのサーバーがなくても、html-class-taso-lsp だけは起動して開くことを確かめる。
async fn assert_shown(cx: &mut TestAppContext, name: &str, text: &str) {
    let fixture = Fixture::empty();
    let log = install_html_class(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join(name), text);
    wait_until(cx, |_| !opened(&log).is_empty());

    assert_eq!(opened(&log), [name]);
}

#[gpui_kit::test]
async fn html_files_are_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    assert_shown(cx, "a.html", "<p></p>\n").await;
}

#[gpui_kit::test]
async fn css_files_are_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    assert_shown(cx, "a.css", "a {}\n").await;
}

#[gpui_kit::test]
async fn scss_files_are_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    assert_shown(cx, "a.scss", "a {}\n").await;
}

#[gpui_kit::test]
async fn less_files_are_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    assert_shown(cx, "a.less", "a {}\n").await;
}

#[gpui_kit::test]
async fn vue_files_are_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    assert_shown(cx, "a.vue", "<template></template>\n").await;
}

#[gpui_kit::test]
async fn blade_files_are_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    assert_shown(cx, "a.blade.php", "<p></p>\n").await;
}

#[gpui_kit::test]
async fn json_files_are_not_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let log = install_html_class(&fixture, &json!({}));
    let json_server = install_web_server(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let text = "{\"a\": \"class=\\\"a\\\"\"}\n";
    session.open(cx, window, &fixture.root.join("a.json"), text);
    wait_until(cx, |_| !opened(&json_server).is_empty());

    assert!(!session.uses(cx, ServerKind::HtmlClass));
    assert_eq!(opened(&log), [] as [String; 0]);
}

#[gpui_kit::test]
async fn rust_files_neither_start_nor_offer_html_class_taso_lsp(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let text = "const A: &str = r#\"<p class=\"a\">\"#;\n";
    session.open(cx, window, &fixture.root.join("a.rs"), text);
    wait_until(cx, |_| !session.events.borrow().is_empty());
    cx.run_until_parked();

    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![Package::RustAnalyzer])]
    );
}

#[gpui_kit::test]
async fn typescript_and_javascript_with_class_names_are_shown_to_both_servers(
    cx: &mut TestAppContext,
) {
    let (project, fixture) = typescript_project(&json!({}));
    let log = install_html_class(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    for (name, text) in [
        ("a.ts", "const a = cn(\"a\");\n"),
        ("b.tsx", TSX),
        ("c.js", "el.innerHTML = `<p class=\"a\"></p>`;\n"),
    ] {
        session.open(cx, window, &fixture.root.join(name), text);
    }
    wait_until(cx, |_| {
        opened(&log).len() == 3 && opened(&project.log).len() == 3
    });

    for log in [&log, &project.log] {
        let mut names = opened(log);
        names.sort();
        assert_eq!(names, ["a.ts", "b.tsx", "c.js"]);
    }
}

#[gpui_kit::test]
async fn a_typescript_file_without_class_names_neither_starts_nor_offers_html_class_taso_lsp(
    cx: &mut TestAppContext,
) {
    let source = "const a = utils.cn(\"a\") + Foo::cn;\nclass Foo {}\nmycn(\"a\");\n";
    // ダウンロード済みなら起動せず、未ダウンロードなら尋ねない。
    for is_installed in [true, false] {
        let (project, fixture) = typescript_project(&json!({}));
        if is_installed {
            install_html_class(&fixture, &json!({}));
        }
        let window = open_window(cx).await;
        let session = fixture.start(cx);
        let editor = session.open(cx, window, &fixture.root.join("plain.ts"), source);
        wait_until(cx, |_| !opened(&project.log).is_empty());
        session.saved(cx, &editor);
        wait_until(cx, |_| !logged(&project.log, DID_SAVE).is_empty());

        assert!(!session.uses(cx, ServerKind::HtmlClass));
        assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
    }
}

#[gpui_kit::test]
async fn only_php_files_with_class_names_are_shown_to_html_class_taso_lsp(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({}));
    let log = install_html_class(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let plain = "<?php\n$this->cn('a');\nFoo::cn('b');\nclass Foo {}\n";
    session.open(cx, window, &fixture.root.join("plain.php"), plain);
    let view = "<?php ?>\n<p class=\"a\"></p>\n";
    session.open(cx, window, &fixture.root.join("view.php"), view);
    wait_until(cx, |_| {
        opened(&fixture.php_log).len() == 2 && !opened(&log).is_empty()
    });

    assert_eq!(opened(&log), ["view.php"]);
}

/// 開いた後に `line` を書き足して保存し、html-class-taso-lsp に 1 回だけ開かれることを確かめる。
fn check_class_added_later(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    session: &Session,
    log: &Path,
    editor: &Entity<EditorState>,
    line: &str,
) {
    assert!(!session.uses(cx, ServerKind::HtmlClass));
    type_line(cx, window, editor, line);
    let text = cx.update(|cx| editor.read(cx).text().to_string());
    session.saved(cx, editor);
    wait_until(cx, |_| !opened(log).is_empty());

    assert_eq!(logged(log, OPEN)[0]["params"]["textDocument"]["text"], text);
    session.saved(cx, editor);
    // 2 回目の保存が届いた後でも、開き直していない。
    wait_until(cx, |_| !logged(log, DID_SAVE).is_empty());
    assert_eq!(logged(log, OPEN).len(), 1);
}

#[gpui_kit::test]
async fn class_names_added_to_a_typescript_file_are_shown_when_it_is_saved(
    cx: &mut TestAppContext,
) {
    let (project, fixture) = typescript_project(&json!({}));
    let log = install_html_class(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("main.ts"), "let a = 1;\n");
    wait_until(cx, |_| !opened(&project.log).is_empty());

    check_class_added_later(cx, window, &session, &log, &editor, "cn(\"a\");\n");
}

#[gpui_kit::test]
async fn graphql_and_class_names_added_together_are_shown_to_both_servers(cx: &mut TestAppContext) {
    let (project, fixture) = typescript_project(&json!({}));
    let log = install_html_class(&fixture, &json!({}));
    let graphql = fixture.root.join("gql-taso-lsp.log");
    let program = fixture.installed_file(Package::GqlTasoLsp, "gql-taso-lsp", "gql-taso-lsp");
    script(&program, &graphql, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("main.ts"), "let a = 1;\n");
    wait_until(cx, |_| !opened(&project.log).is_empty());

    type_line(cx, window, &editor, "const q = gql`{ a }`;\ncn(\"a\");\n");
    session.saved(cx, &editor);
    wait_until(cx, |_| {
        !opened(&log).is_empty() && !opened(&graphql).is_empty()
    });

    assert_eq!(opened(&log), ["main.ts"]);
    assert_eq!(opened(&graphql), ["main.ts"]);
}

#[gpui_kit::test]
async fn downloading_html_class_taso_lsp_needs_no_node_and_is_offered_once(
    cx: &mut TestAppContext,
) {
    // `PATH` に `node` はない。
    let (project, fixture) = typescript_project(&json!({}));
    let offered = Seen::Offer(vec![Package::HtmlClassTasoLsp]);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let first = session.open(cx, window, &fixture.root.join("a.tsx"), TSX);
    wait_until(cx, |_| session.count(|seen| *seen == offered) == 1);
    let second = session.open(cx, window, &fixture.root.join("b.tsx"), TSX);
    wait_until(cx, |_| opened(&project.log).len() == 2);
    session.saved(cx, &first);
    session.saved(cx, &second);
    wait_until(cx, |_| logged(&project.log, DID_SAVE).len() == 2);
    cx.run_until_parked();

    assert_eq!(*session.events.borrow(), [offered]);
}

#[gpui_kit::test]
async fn the_downloads_of_a_php_view_are_asked_at_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let view = "<p class=\"a\"></p>\n";
    session.open(cx, window, &fixture.root.join("view.php"), view);
    wait_until(cx, |_| !session.events.borrow().is_empty());
    cx.run_until_parked();

    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![
            Package::PhpTasoLsp,
            Package::HtmlClassTasoLsp
        ])]
    );
}

#[gpui_kit::test]
async fn a_class_name_with_a_number_is_completed_by_html_class_taso_lsp_only(
    cx: &mut TestAppContext,
) {
    let source = "<p class=\"p-4\"></p>\n";
    let start = source.find("p-4").unwrap();
    let offset = start + "p-4".len();
    let candidate = |label: &str| {
        json!({"label": label, "textEdit": {"newText": label, "range": {
            "start": {"line": 0, "character": start},
            "end": {"line": 0, "character": offset}
        }}})
    };
    let fixture = Fixture::empty();
    let log = install_html_class(
        &fixture,
        &json!({"results": {COMPLETION: [candidate("p-4"), candidate("p-40")]}}),
    );
    let html = install_web_server(
        &fixture,
        &json!({"results": {COMPLETION: [{"label": "fromHtml"}]}}),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("a.html"), source);
    wait_until(cx, |_| {
        !opened(&log).is_empty() && !opened(&html).is_empty()
    });

    // エディタは、打ちかけの語をきっかけの文字として尋ねる。
    let items = complete_at(
        cx,
        window,
        &editor,
        offset,
        CompletionTriggerKind::TRIGGER_CHARACTER,
    );

    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, ["p-4", "p-40"]);
    let asked = logged(&log, COMPLETION);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["params"]["context"], json!({"triggerKind": 1}));
    assert_eq!(logged(&html, COMPLETION), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn candidates_of_class_names_are_not_called_like_typescript_functions(
    cx: &mut TestAppContext,
) {
    // 3 は FUNCTION。
    let completing = |label: &str| json!({"results": {COMPLETION: [{"label": label, "kind": 3}]}});
    let (project, fixture) = typescript_project(&completing("fromTypeScript"));
    let log = install_html_class(&fixture, &completing("flex"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let source = "const a = <p className=\"a @\" />;\n";
    let editor = session.open(cx, window, &fixture.root.join("a.tsx"), source);
    wait_until(cx, |_| {
        !opened(&project.log).is_empty() && !opened(&log).is_empty()
    });

    let offset = source.find('@').unwrap() + 1;
    let items = complete_at(cx, window, &editor, offset, CompletionTriggerKind::INVOKED);
    // 確定すると入る文字。カーソルより後ろの分は、別の編集になる。
    let inserted = |label: &str| {
        let item = items.iter().find(|item| item.label == label).unwrap();
        let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else {
            panic!("置き換える範囲がない");
        };
        let after = item.additional_text_edits.iter().flatten();
        let after: String = after.map(|edit| edit.new_text.as_str()).collect();
        format!("{}{after}", edit.new_text)
    };

    // 同じ位置でも、TypeScript の候補には `()` を足す。
    assert!(inserted("fromTypeScript").ends_with("fromTypeScript()"));
    assert_eq!(inserted("flex"), "flex");
}

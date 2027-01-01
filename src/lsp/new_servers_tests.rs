//! 利用者の gopls・sourcekit-lsp・ty・Dart の SDK・ruby-lsp と gql-taso-lsp を使う流れの、偽のサーバーを通すテスト。

use std::fs;
use std::path::PathBuf;

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Task, TestAppContext};
use lsp_types::{
    CompletionContext, CompletionResponse, CompletionTextEdit, CompletionTriggerKind,
    FormattingOptions, Position,
};
use serde_json::{Value, json};

use super::multi_server_tests::{
    Fixture, OPEN, Seen, Session, arguments_file, diagnostic, diagnostics, opened, pulling, script,
};
use super::tests::{Project, logged, open_window, project, wait_until};
use super::vue_tests::install_vue_servers;
use super::{LanguageServers, Package, ServerKind};
use crate::child_process::tests::write_executable;

/// gopls がないという知らせか。
fn is_missing_gopls(seen: &Seen) -> bool {
    matches!(seen, Seen::Notice(text) if text.starts_with("gopls が見つかりません"))
}

#[gpui_kit::test]
async fn a_missing_gopls_is_reported_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("a.go"), "package a\n");
    wait_until(cx, |_| session.count(is_missing_gopls) == 1);
    session.open(cx, window, &fixture.root.join("b.go"), "package a\n");
    cx.run_until_parked();

    assert_eq!(session.count(is_missing_gopls), 1);
    assert_eq!(session.events.borrow().len(), 1);
}

#[gpui_kit::test]
async fn a_missing_dart_sdk_is_reported_once(cx: &mut TestAppContext) {
    let is_missing = |seen: &Seen| matches!(seen, Seen::Notice(text) if text.starts_with("Dart の SDK が見つかりません"));
    // 探すのはこのプロジェクトと空のディレクトリだけで、機械の `PATH` の `dart` は使わない。
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("a.dart"), "void a() {}\n");
    wait_until(cx, |_| session.count(is_missing) == 1);
    session.open(cx, window, &fixture.root.join("b.dart"), "void b() {}\n");
    cx.run_until_parked();

    assert_eq!(session.count(is_missing), 1);
    assert_eq!(session.events.borrow().len(), 1);
}

/// `backend` に、ruby-lsp の入った `Gemfile.lock` を置く。
fn add_ruby_project(fixture: &Fixture) -> PathBuf {
    let backend = fixture.root.join("backend");
    fs::create_dir_all(&backend).unwrap();
    fs::write(backend.join("Gemfile"), "").unwrap();
    let lock = "GEM\n  specs:\n    ruby-lsp (0.26.11)\n";
    fs::write(backend.join("Gemfile.lock"), lock).unwrap();
    backend
}

#[gpui_kit::test]
async fn ruby_lsp_runs_through_bundler_in_the_directory_of_the_gemfile(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let backend = add_ruby_project(&fixture);
    let log = fixture.root.join("ruby.log");
    // ruby-lsp は、使えなくても一部だけの整形を宣言する。
    let config = json!({"capabilities": {
        "textDocumentSync": 2,
        "documentRangeFormattingProvider": true
    }});
    script(&fixture.bin.join("bundle"), &log, &config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("Podfile"), "pod 'A'\n");
    let editor = session.open(cx, window, &backend.join("a.rb"), "a = 1\n");
    wait_until(cx, |_| !opened(&log).is_empty());

    assert_eq!(opened(&log), ["a.rb"]);
    assert_eq!(
        fs::read_to_string(arguments_file(&log)).unwrap(),
        "exec\nruby-lsp\n"
    );
    let folder = &logged(&log, "initialize")[0]["params"]["workspaceFolders"][0]["uri"];
    assert!(folder.as_str().unwrap().ends_with("/project/backend"));
    let part = 0..1;
    let options = FormattingOptions::default();
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            let parts = Some(std::slice::from_ref(&part));
            assert!(servers.format(&editor, parts, options, cx).is_none());
        });
    });
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

#[gpui_kit::test]
async fn the_reason_a_server_failed_to_start_is_reported(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let backend = add_ruby_project(&fixture);
    // 標準エラーをつかんだまま残る子プロセスがあっても、理由を知らせる。
    let body = "#!/bin/sh\n/bin/sleep 60 >/dev/null &\necho 'Run `bundle install`' >&2\nexit 7\n";
    write_executable(&fixture.bin.join("bundle"), body);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &backend.join("a.rb"), "a = 1\n");
    wait_until(cx, |_| !session.events.borrow().is_empty());

    let events = session.events.borrow();
    assert!(
        matches!(&events[..], [Seen::Notice(text)] if text.contains("Run `bundle install`")),
        "{events:?}"
    );
}

#[gpui_kit::test]
async fn a_swift_file_without_a_package_starts_nothing_and_reports_nothing(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let log = fixture.root.join("sourcekit.log");
    script(&fixture.bin.join("sourcekit-lsp"), &log, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("main.swift"), "let a = 1\n");
    cx.run_until_parked();

    assert!(!session.uses(cx, ServerKind::SourceKit));
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
    assert_eq!(opened(&log), [] as [String; 0]);
}

#[gpui_kit::test]
async fn a_swift_file_of_a_package_is_shown_to_sourcekit_lsp(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fs::write(fixture.root.join("Package.swift"), "").unwrap();
    let log = fixture.root.join("sourcekit.log");
    script(&fixture.bin.join("sourcekit-lsp"), &log, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("main.swift"), "let a = 1\n");
    wait_until(cx, |_| !opened(&log).is_empty());

    assert_eq!(opened(&log), ["main.swift"]);
    assert_eq!(
        logged(&log, OPEN)[0]["params"]["textDocument"]["languageId"],
        "swift"
    );
}

#[gpui_kit::test]
async fn files_are_not_formatted_by_ty_even_if_it_says_it_can(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let config = json!({"capabilities": {
        "textDocumentSync": 2,
        "documentFormattingProvider": true,
        "documentRangeFormattingProvider": true
    }});
    let ty = fixture.root.join("ty.log");
    script(&fixture.bin.join("ty"), &ty, &config);
    // 同じことを宣言する gopls は、整形に使う。
    let gopls = fixture.root.join("gopls.log");
    script(&fixture.bin.join("gopls"), &gopls, &config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let python = session.open(cx, window, &fixture.root.join("a.py"), "a=1\n");
    let go = session.open(cx, window, &fixture.root.join("a.go"), "package a\n");
    wait_until(cx, |_| {
        !opened(&ty).is_empty() && !opened(&gopls).is_empty()
    });

    let options = FormattingOptions {
        tab_size: 4,
        insert_spaces: true,
        ..Default::default()
    };
    let part = 0..1;
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            assert!(servers.format(&python, None, options.clone(), cx).is_none());
            assert!(
                servers
                    .format(
                        &python,
                        Some(std::slice::from_ref(&part)),
                        options.clone(),
                        cx
                    )
                    .is_none()
            );
            assert!(servers.format(&go, None, options, cx).is_some());
        });
    });
}

/// 偽の gql-taso-lsp を、インストール先に置く。返すのはそのログ。
fn install_graphql_server(fixture: &Fixture, config: &Value) -> PathBuf {
    let log = fixture.root.join("gql-taso-lsp.log");
    let program = fixture.installed_file(Package::GqlTasoLsp, "gql-taso-lsp", "gql-taso-lsp");
    script(&program, &log, config);
    log
}

#[gpui_kit::test]
async fn graphql_schemas_and_queries_are_shown_to_one_gql_taso_lsp(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let log = install_graphql_server(&fixture, &pulling(&[diagnostic(0, "graphql")]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let schema = session.open(
        cx,
        window,
        &fixture.root.join("schema.graphqls"),
        "type Query { a: ID }\n",
    );
    let query = session.open(cx, window, &fixture.root.join("q.graphql"), "{ a }\n");
    wait_until(cx, |cx| {
        !diagnostics(cx, &schema).is_empty() && !diagnostics(cx, &query).is_empty()
    });

    let mut names = opened(&log);
    names.sort();
    assert_eq!(names, ["q.graphql", "schema.graphqls"]);
    for message in logged(&log, OPEN) {
        assert_eq!(message["params"]["textDocument"]["languageId"], "graphql");
    }
    let initialized = logged(&log, "initialize");
    assert_eq!(initialized.len(), 1);
    assert_eq!(
        initialized[0]["params"]["capabilities"]["workspace"]["diagnostics"],
        json!({"refreshSupport": true})
    );
    // 引数がなければ、空の 1 行だけになる。
    assert_eq!(fs::read_to_string(arguments_file(&log)).unwrap(), "\n");
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

#[gpui_kit::test]
async fn diagnostics_are_asked_again_when_gql_taso_lsp_requests_it(cx: &mut TestAppContext) {
    const PULL: &str = "textDocument/diagnostic";
    let fixture = Fixture::empty();
    let mut config = pulling(&[]);
    config["send"] = json!({"textDocument/didSave": [[
        {"id": "refresh", "method": "workspace/diagnostic/refresh"}
    ]]});
    let log = install_graphql_server(&fixture, &config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("q.graphql"), "{ a }\n");
    wait_until(cx, |_| !logged(&log, PULL).is_empty());
    let pulled = logged(&log, PULL).len();

    session.saved(cx, &editor);
    wait_until(cx, |_| {
        logged(&log, PULL).len() > pulled && !logged(&log, "$response").is_empty()
    });

    assert_eq!(logged(&log, "$response")[0]["id"], "refresh");
}

#[gpui_kit::test]
async fn a_null_formatting_answer_of_gql_taso_lsp_declines_to_format(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let capabilities = json!({"textDocumentSync": 2, "documentFormattingProvider": true});
    // 1 回目は「整形しない」、2 回目は「直すところがない」。
    let graphql = install_graphql_server(
        &fixture,
        &json!({
            "capabilities": capabilities,
            "answers": {"textDocument/formatting": [null, []]}
        }),
    );
    // 同じ `null` を答える gopls は、直すところがないとみなす。
    let gopls = fixture.root.join("gopls.log");
    script(
        &fixture.bin.join("gopls"),
        &gopls,
        &json!({
            "capabilities": capabilities,
            "results": {"textDocument/formatting": null}
        }),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let query = session.open(cx, window, &fixture.root.join("q.graphql"), "{ a }\n");
    let go = session.open(cx, window, &fixture.root.join("a.go"), "package a\n");
    wait_until(cx, |_| {
        !opened(&graphql).is_empty() && !opened(&gopls).is_empty()
    });

    let options = FormattingOptions {
        tab_size: 2,
        insert_spaces: true,
        ..Default::default()
    };
    let mut formatted = Vec::new();
    for editor in [&query, &query, &go] {
        let task = cx.update(|cx| {
            session.servers.update(cx, |servers, cx| {
                servers.format(editor, None, options.clone(), cx)
            })
        });
        formatted.push(task.expect("整形できるサーバーがない").await.unwrap());
    }

    assert_eq!(
        formatted,
        [
            None,
            Some("{ a }\n".to_owned()),
            Some("package a\n".to_owned())
        ]
    );
    assert_eq!(logged(&graphql, "textDocument/formatting").len(), 2);
}

const DID_SAVE: &str = "textDocument/didSave";
const COMPLETION: &str = "textDocument/completion";
const RENAME: &str = "textDocument/rename";
const REFERENCES: &str = "textDocument/references";

/// GraphQL を埋め込んだ TypeScript。
const EMBEDDED: &str = "const q = gql`{ user }`;\nlet count = 1;\n";

/// 偽の TypeScript サーバーを `node_modules` に置いたプロジェクトと、そのルートを使う `Fixture`。
/// TypeScript のサーバーのログは `Project::log`。
fn typescript_project(config: &Value) -> (Project, Fixture) {
    let project = project("7.1.2");
    project.configure(config);
    let mut fixture = Fixture::empty();
    fixture.root.clone_from(&project.root);
    (project, fixture)
}

/// `editor` の `line` 行目の `column` 文字目に、`text` を打つ。
fn type_at(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    (line, column): (u32, u32),
    text: &str,
) {
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(line, column), window, cx);
            editor.insert(text, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn a_typescript_file_with_embedded_graphql_is_shown_to_both_servers(cx: &mut TestAppContext) {
    let (project, fixture) = typescript_project(&json!({}));
    let graphql = install_graphql_server(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("main.ts"), EMBEDDED);
    wait_until(cx, |_| {
        !opened(&project.log).is_empty() && !opened(&graphql).is_empty()
    });

    assert_eq!(opened(&project.log), ["main.ts"]);
    assert_eq!(opened(&graphql), ["main.ts"]);
    let document = &logged(&graphql, OPEN)[0]["params"]["textDocument"];
    assert_eq!(document["languageId"], "typescript");
    assert_eq!(document["text"], EMBEDDED);
}

#[gpui_kit::test]
async fn a_typescript_file_without_graphql_neither_starts_nor_offers_gql_taso_lsp(
    cx: &mut TestAppContext,
) {
    let source = "import { gql } from \"@apollo/client\";\n";
    // ダウンロード済みなら起動せず、未ダウンロードなら尋ねない。
    for is_installed in [true, false] {
        let (project, fixture) = typescript_project(&json!({}));
        if is_installed {
            install_graphql_server(&fixture, &json!({}));
        }
        let window = open_window(cx).await;
        let session = fixture.start(cx);
        let editor = session.open(cx, window, &fixture.root.join("plain.ts"), source);
        wait_until(cx, |_| !opened(&project.log).is_empty());
        session.saved(cx, &editor);
        wait_until(cx, |_| !logged(&project.log, DID_SAVE).is_empty());

        assert!(!session.uses(cx, ServerKind::GraphQl));
        assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
    }
}

#[gpui_kit::test]
async fn downloading_gql_taso_lsp_is_offered_once_for_embedded_graphql(cx: &mut TestAppContext) {
    let (project, fixture) = typescript_project(&json!({}));
    let offered = Seen::Offer(vec![Package::GqlTasoLsp]);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let first = session.open(cx, window, &fixture.root.join("a.ts"), EMBEDDED);
    wait_until(cx, |_| session.count(|seen| *seen == offered) == 1);
    let second = session.open(cx, window, &fixture.root.join("b.ts"), EMBEDDED);
    wait_until(cx, |_| opened(&project.log).len() == 2);
    session.saved(cx, &first);
    session.saved(cx, &second);
    wait_until(cx, |_| logged(&project.log, DID_SAVE).len() == 2);
    cx.run_until_parked();

    assert_eq!(*session.events.borrow(), [offered]);
}

/// 開いた後に埋め込みを書き足して保存し、gql-taso-lsp に 1 回だけ開かれることを確かめる。
fn check_graphql_added_later(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    session: &Session,
    graphql: &std::path::Path,
    editor: &Entity<EditorState>,
    position: (u32, u32),
) {
    assert!(!session.uses(cx, ServerKind::GraphQl));
    type_at(cx, window, editor, position, "const q = gql`{ a }`;\n");
    let text = cx.update(|cx| editor.read(cx).text().to_string());
    session.saved(cx, editor);
    wait_until(cx, |_| !opened(graphql).is_empty());

    assert_eq!(
        logged(graphql, OPEN)[0]["params"]["textDocument"]["text"],
        text
    );
    session.saved(cx, editor);
    // 2 回目の保存が届いた後でも、開き直していない。
    wait_until(cx, |_| !logged(graphql, DID_SAVE).is_empty());
    assert_eq!(logged(graphql, OPEN).len(), 1);
}

#[gpui_kit::test]
async fn graphql_added_to_a_typescript_file_is_shown_when_it_is_saved(cx: &mut TestAppContext) {
    let (project, fixture) = typescript_project(&json!({}));
    let graphql = install_graphql_server(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("main.ts"), "let a = 1;\n");
    wait_until(cx, |_| !opened(&project.log).is_empty());

    check_graphql_added_later(cx, window, &session, &graphql, &editor, (1, 0));
}

#[gpui_kit::test]
async fn graphql_added_to_a_vue_file_is_shown_when_it_is_saved(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let graphql = install_graphql_server(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let source = "<script setup lang=\"ts\">\n</script>\n";
    let editor = session.open(cx, window, &fixture.root.join("a.vue"), source);
    cx.run_until_parked();

    check_graphql_added_later(cx, window, &session, &graphql, &editor, (1, 0));
}

/// 名前の変更と使用箇所の検索に答えるサーバー。
fn renaming_and_finding() -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "renameProvider": true,
            "referencesProvider": true
        },
        "results": {RENAME: {"changes": {}}, REFERENCES: [], "textDocument/definition": null}
    })
}

/// 答えが届くまで待つ。`await` すると、サーバーが答える前に時計だけが進んで打ち切られる。
fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    wait_until(cx, |_| task.is_ready());
    cx.foreground_executor().block_on(task)
}

fn put_cursor(cx: &mut TestAppContext, editor: &Entity<EditorState>, offset: usize) {
    cx.update(|cx| {
        editor.update(cx, |state, cx| state.set_selected_range(offset..offset, cx));
    });
}

fn rename_at(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
    offset: usize,
) {
    put_cursor(cx, editor, offset);
    let task = cx.update(|cx| {
        let symbol = session
            .servers
            .read(cx)
            .symbol_at_cursor(editor, cx)
            .expect("名前がある");
        session.servers.update(cx, |_, cx| {
            LanguageServers::rename_symbol(symbol, "total", cx)
        })
    });
    finish(cx, task).unwrap();
}

fn find_at(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
    offset: usize,
) {
    put_cursor(cx, editor, offset);
    let task = cx.update(|cx| {
        let symbol = session
            .servers
            .read(cx)
            .symbol_to_find(editor, cx)
            .unwrap()
            .expect("名前がある");
        session
            .servers
            .update(cx, |_, cx| LanguageServers::find_references(symbol, cx))
    });
    finish(cx, task).unwrap();
}

/// `ask` で尋ねる `method` が、埋め込みの中では gql-taso-lsp だけに、外では TypeScript だけに
/// 届くことを確かめる。
async fn check_asked_at_cursor(
    cx: &mut TestAppContext,
    method: &str,
    ask: fn(&mut TestAppContext, &Session, &Entity<EditorState>, usize),
) {
    let (project, fixture) = typescript_project(&renaming_and_finding());
    let graphql = install_graphql_server(&fixture, &renaming_and_finding());
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("main.ts"), EMBEDDED);
    wait_until(cx, |_| {
        !opened(&project.log).is_empty() && !opened(&graphql).is_empty()
    });
    let asked = || {
        (
            logged(&project.log, method).len(),
            logged(&graphql, method).len(),
        )
    };

    ask(cx, &session, &editor, EMBEDDED.find("user").unwrap() + 1);
    assert_eq!(asked(), (0, 1));

    ask(cx, &session, &editor, EMBEDDED.find("count").unwrap() + 1);
    assert_eq!(asked(), (1, 1));
}

#[gpui_kit::test]
async fn a_name_is_renamed_by_the_server_of_the_code_at_the_cursor(cx: &mut TestAppContext) {
    check_asked_at_cursor(cx, RENAME, rename_at).await;
}

#[gpui_kit::test]
async fn usages_are_asked_of_the_server_of_the_code_at_the_cursor(cx: &mut TestAppContext) {
    check_asked_at_cursor(cx, REFERENCES, find_at).await;
}

#[gpui_kit::test]
async fn gql_taso_lsp_is_not_asked_about_names_outside_the_graphql_of_a_vue_file(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let graphql = install_graphql_server(&fixture, &renaming_and_finding());
    let (vue, vtsls) =
        install_vue_servers(&fixture, &renaming_and_finding(), &renaming_and_finding());
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("a.vue"), EMBEDDED);
    wait_until(cx, |_| {
        [&graphql, &vue, &vtsls]
            .iter()
            .all(|log| !opened(log).is_empty())
    });
    let outside = EMBEDDED.find("count").unwrap() + 1;

    rename_at(cx, &session, &editor, outside);
    find_at(cx, &session, &editor, outside);

    assert_eq!(logged(&vtsls, RENAME).len(), 1);
    assert_eq!(logged(&vtsls, REFERENCES).len(), 1);
    assert_eq!(logged(&graphql, RENAME), Vec::<Value>::new());
    assert_eq!(logged(&graphql, REFERENCES), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn typescript_and_vue_files_are_not_formatted_by_gql_taso_lsp(cx: &mut TestAppContext) {
    let (project, fixture) = typescript_project(&json!({}));
    let graphql = install_graphql_server(
        &fixture,
        &json!({"capabilities": {
            "textDocumentSync": 2,
            "documentFormattingProvider": true,
            "documentRangeFormattingProvider": true
        }}),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let typescript = session.open(cx, window, &fixture.root.join("main.ts"), EMBEDDED);
    let vue = session.open(cx, window, &fixture.root.join("a.vue"), EMBEDDED);
    // 同じサーバーでも、GraphQL のファイルは整形する。
    let query = session.open(cx, window, &fixture.root.join("q.graphql"), "{ a }\n");
    wait_until(cx, |_| {
        !opened(&project.log).is_empty() && opened(&graphql).len() == 3
    });

    let options = FormattingOptions {
        tab_size: 2,
        insert_spaces: true,
        ..Default::default()
    };
    let part = 0..1;
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            for editor in [&typescript, &vue] {
                for parts in [None, Some(std::slice::from_ref(&part))] {
                    let task = servers.format(editor, parts, options.clone(), cx);
                    assert!(task.is_none());
                }
            }
            assert!(servers.format(&query, None, options, cx).is_some());
        });
    });
}

#[gpui_kit::test]
async fn candidates_of_embedded_graphql_are_not_called_like_typescript_functions(
    cx: &mut TestAppContext,
) {
    // 3 は FUNCTION。
    let completing = |label: &str| json!({"results": {COMPLETION: [{"label": label, "kind": 3}]}});
    let (project, fixture) = typescript_project(&completing("fromTypeScript"));
    let graphql = install_graphql_server(&fixture, &completing("include"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let source = "const q = gql`{ user @ }`;\n";
    let editor = session.open(cx, window, &fixture.root.join("main.ts"), source);
    wait_until(cx, |_| {
        !opened(&project.log).is_empty() && !opened(&graphql).is_empty()
    });

    let offset = source.find('@').unwrap() + 1;
    let answer = cx
        .update_window(window, |_, window, cx| {
            let editor = editor.read(cx);
            let text = editor.text().clone();
            let provider = editor.lsp().completion_provider.clone().unwrap();
            let context = CompletionContext {
                trigger_kind: CompletionTriggerKind::INVOKED,
                trigger_character: None,
            };
            provider.completions(&text, offset, context, window, cx)
        })
        .unwrap();
    let Ok(CompletionResponse::Array(items)) = finish(cx, answer) else {
        panic!("補完の候補がない");
    };
    // 確定すると入る文字。カーソルより後ろの分（`)`）は、別の編集になる。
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
    assert_eq!(inserted("include"), "include");
}

const SETTINGS_CHANGED: &str = "workspace/didChangeConfiguration";

/// gql-taso-lsp の役が、設定の `section` を尋ねる要求。
fn configuration_request(id: &str, section: &str) -> Value {
    json!({
        "id": id,
        "method": "workspace/configuration",
        "params": {"items": [{"section": section}]}
    })
}

/// `log` のサーバーの、`id` の要求への答え。
fn answered(cx: &mut TestAppContext, log: &std::path::Path, id: &str) -> Value {
    let find = || {
        logged(log, "$response")
            .into_iter()
            .find(|response| response["id"] == id)
    };
    wait_until(cx, |_| find().is_some());
    find().unwrap()["result"].clone()
}

fn set_schemas(cx: &mut TestAppContext, session: &Session, schemas: &[&PathBuf]) {
    let schemas = schemas.iter().map(|path| (*path).clone()).collect();
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.set_external_schemas(schemas, cx);
        });
    });
}

fn schemas_written(cx: &mut TestAppContext, session: &Session, written: &[&PathBuf]) {
    let written: Vec<_> = written.iter().map(|path| (*path).clone()).collect();
    cx.update(|cx| session.servers.read(cx).external_files_written(&written));
}

/// 保存を知らせて、サーバーが受け取るのを待つ。それより前に送った知らせは、すべて届いている。
fn save_and_wait(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
    log: &std::path::Path,
) {
    let saved = logged(log, DID_SAVE).len();
    session.saved(cx, editor);
    wait_until(cx, |_| logged(log, DID_SAVE).len() > saved);
}

#[gpui_kit::test]
async fn gql_taso_lsp_is_answered_with_the_external_schemas_and_told_when_they_change(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let first = fixture.root.join("../external/first.graphql");
    let second = fixture.root.join("../external/second.json");
    let log = install_graphql_server(
        &fixture,
        &json!({"send": {
            "textDocument/didOpen": [[configuration_request("opened", "gql-taso-lsp")]],
            SETTINGS_CHANGED: [
                [configuration_request("changed", "gql-taso-lsp")],
                [configuration_request("emptied", "")]
            ]
        }}),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    // 起動する前に決めたものも、答える。
    set_schemas(cx, &session, &[&first]);
    let editor = session.open(cx, window, &fixture.root.join("q.graphql"), "{ a }\n");

    assert_eq!(answered(cx, &log, "opened"), json!([{"schemas": [first]}]));

    set_schemas(cx, &session, &[&first, &second]);
    assert_eq!(
        answered(cx, &log, "changed"),
        json!([{"schemas": [first, second]}])
    );
    // 同じものでは知らせない。
    set_schemas(cx, &session, &[&first, &second]);
    save_and_wait(cx, &session, &editor, &log);
    assert_eq!(logged(&log, SETTINGS_CHANGED).len(), 1);

    set_schemas(cx, &session, &[]);
    assert_eq!(
        answered(cx, &log, "emptied"),
        json!([{"gql-taso-lsp": {"schemas": []}}])
    );
    assert_eq!(logged(&log, SETTINGS_CHANGED).len(), 2);
}

#[gpui_kit::test]
async fn schemas_set_while_gql_taso_lsp_is_starting_are_answered(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let schema = fixture.root.join("../external/schema.graphql");
    let log = install_graphql_server(
        &fixture,
        &json!({"send": {
            "textDocument/didOpen": [[configuration_request("opened", "gql-taso-lsp")]]
        }}),
    );
    fs::write(super::tests::hold(&log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("q.graphql"), "{ a }\n");
    cx.run_until_parked();
    assert!(session.uses(cx, ServerKind::GraphQl));

    set_schemas(cx, &session, &[&schema]);
    fs::remove_file(super::tests::hold(&log)).unwrap();

    assert_eq!(answered(cx, &log, "opened"), json!([{"schemas": [schema]}]));
}

#[gpui_kit::test]
async fn gql_taso_lsp_is_told_only_about_written_files_it_uses_as_schemas(cx: &mut TestAppContext) {
    const WATCHED: &str = "workspace/didChangeWatchedFiles";
    let fixture = Fixture::empty();
    let schema = fixture.root.join("../external/schema.graphql");
    let other = fixture.root.join("../external/notes.txt");
    let log = install_graphql_server(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("q.graphql"), "{ a }\n");
    wait_until(cx, |_| !opened(&log).is_empty());
    set_schemas(cx, &session, &[&schema]);

    schemas_written(cx, &session, &[&other]);
    save_and_wait(cx, &session, &editor, &log);
    assert_eq!(logged(&log, WATCHED), [] as [Value; 0]);

    schemas_written(cx, &session, &[&other, &schema]);
    wait_until(cx, |_| !logged(&log, WATCHED).is_empty());
    let changes = logged(&log, WATCHED)[0]["params"]["changes"].clone();
    assert_eq!(changes.as_array().unwrap().len(), 1, "{changes}");
    assert_eq!(changes[0]["type"], 2);
    let uri = changes[0]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/external/schema.graphql"), "{uri}");
}

#[gpui_kit::test]
async fn external_schemas_are_not_told_to_other_servers(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let schema = fixture.root.join("../external/schema.graphql");
    let log = fixture.root.join("gopls.log");
    script(
        &fixture.bin.join("gopls"),
        &log,
        &json!({"send": {
            "textDocument/didSave": [[configuration_request("saved", "")]]
        }}),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("a.go"), "package a\n");
    wait_until(cx, |_| !opened(&log).is_empty());

    set_schemas(cx, &session, &[&schema]);
    schemas_written(cx, &session, &[&schema]);
    save_and_wait(cx, &session, &editor, &log);

    let settings = answered(cx, &log, "saved");
    assert!(!settings.to_string().contains("schema"), "{settings}");
    assert_eq!(logged(&log, SETTINGS_CHANGED), [] as [Value; 0]);
    assert_eq!(
        logged(&log, "workspace/didChangeWatchedFiles"),
        [] as [Value; 0]
    );
}

#[gpui_kit::test]
async fn symbols_are_not_searched_with_protols_even_if_it_declares_them(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    // どちらのサーバーも、`workspace/symbol` に答えると宣言する。
    let config = json!({
        "capabilities": {"textDocumentSync": 2, "workspaceSymbolProvider": true},
        "results": {"workspace/symbol": []}
    });
    let proto = fixture.root.join("protols.log");
    let lua = fixture.root.join("emmylua.log");
    script(&fixture.bin.join("protols"), &proto, &config);
    script(&fixture.bin.join("emmylua_ls"), &lua, &config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("a.proto"), "message A {}\n");
    session.open(cx, window, &fixture.root.join("a.lua"), "local a = 1\n");
    // 開いたと知らせが届けば、どちらも能力を受け取った後。
    wait_until(cx, |_| {
        !opened(&proto).is_empty() && !opened(&lua).is_empty()
    });

    let search = cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.find_symbols("A", cx))
    });
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let finished = done.clone();
    cx.foreground_executor()
        .spawn(async move {
            search.await;
            finished.set(true);
        })
        .detach();
    wait_until(cx, |_| done.get());

    assert_eq!(logged(&lua, "workspace/symbol").len(), 1);
    assert_eq!(logged(&proto, "workspace/symbol").len(), 0);
}

//! 利用者の gopls・sourcekit-lsp・ty・Dart の SDK と gql-taso-lsp を使う流れの、偽のサーバーを通すテスト。

use std::fs;
use std::path::PathBuf;

use gpui_kit::TestAppContext;
use lsp_types::FormattingOptions;
use serde_json::{Value, json};

use super::multi_server_tests::{
    Fixture, OPEN, Seen, arguments_file, diagnostic, diagnostics, opened, pulling, script,
};
use super::tests::{logged, open_window, wait_until};
use super::{Package, ServerKind};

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

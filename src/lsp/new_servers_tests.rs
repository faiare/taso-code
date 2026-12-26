//! 利用者の gopls・sourcekit-lsp・ty・Dart の SDK を使う流れの、偽のサーバーを通すテスト。

use std::fs;

use gpui_kit::TestAppContext;
use lsp_types::FormattingOptions;
use serde_json::json;

use super::ServerKind;
use super::multi_server_tests::{Fixture, OPEN, Seen, opened, script};
use super::tests::{logged, open_window, wait_until};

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

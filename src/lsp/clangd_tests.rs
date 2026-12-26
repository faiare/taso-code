//! clangd を使う流れの、偽のサーバーを通すテスト。

use std::fs;

use gpui_kit::TestAppContext;
use serde_json::json;

use super::multi_server_tests::{Fixture, diagnostic, diagnostics, opened, publishing_clangd};
use super::tests::{logged, open_window, wait_until};
use super::{LanguageServers, ServerKind};

#[gpui_kit::test]
async fn sources_and_headers_go_to_clangd_and_rebuilding_clears_its_index(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let log = publishing_clangd(&fixture, &json!({"publish": [diagnostic(0, "c")]}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let source = session.open(cx, window, &fixture.root.join("a.c"), "int a\n");
    session.open(cx, window, &fixture.root.join("a.h"), "int a;\n");
    wait_until(cx, |cx| {
        opened(&log).len() == 2 && diagnostics(cx, &source) == [(0, "c".to_owned())]
    });
    assert_eq!(opened(&log), ["a.c", "a.h"]);
    for message in logged(&log, "textDocument/didOpen") {
        assert_eq!(message["params"]["textDocument"]["languageId"], "c");
    }
    assert!(session.uses(cx, ServerKind::Clangd));

    let index = fixture.root.join(".cache/clangd/index");
    fs::create_dir_all(&index).unwrap();
    fs::write(index.join("a.c.idx"), "").unwrap();
    cx.update(|cx| {
        session.servers.update(cx, LanguageServers::rebuild_indexes);
    });
    wait_until(cx, |_| opened(&log).len() == 4);

    assert_eq!(logged(&log, "exit").len(), 1);
    assert!(!index.exists());
}

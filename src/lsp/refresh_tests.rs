//! 本文に重ねて出すものを、サーバーが尋ね直すよう求めるテスト。

use gpui_kit::TestAppContext;
use serde_json::json;

use super::multi_server_tests::{Fixture, Seen};
use super::tests::{open_window, wait_until};

/// 開いたときに `method` を求めるサーバーで、尋ね直すよう知らされるのを待つ。
async fn tells_editors_to_ask_again(cx: &mut TestAppContext, method: &str) {
    let fixture = Fixture::empty();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": method});
    fixture.install_php_server(&json!({
        "capabilities": {"textDocumentSync": 2},
        "send": {"textDocument/didOpen": [[request]]}
    }));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    wait_until(cx, |_| *session.events.borrow() == [Seen::Outdated]);
}

#[gpui_kit::test]
async fn name_kinds_are_asked_again_when_the_server_requests_it(cx: &mut TestAppContext) {
    tells_editors_to_ask_again(cx, "workspace/semanticTokens/refresh").await;
}

#[gpui_kit::test]
async fn hints_are_asked_again_when_the_server_requests_it(cx: &mut TestAppContext) {
    tells_editors_to_ask_again(cx, "workspace/inlayHint/refresh").await;
}

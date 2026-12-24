//! 言語サーバーをまとめて止めて起動し直す流れの、偽のサーバーを通すテスト。

use std::fs;

use gpui_kit::{AppContext as _, TestAppContext};
use serde_json::{Value, json};

use super::multi_server_tests::{
    Fixture, Seen, Session, diagnostic, diagnostics, opened, preparing, pulling, pushing,
};
use super::tests::{logged, open_window, wait_until};
use super::{LanguageServers, ServerKind};

fn rebuild(cx: &mut TestAppContext, session: &Session) {
    cx.update(|cx| {
        session.servers.update(cx, LanguageServers::rebuild_indexes);
    });
}

fn notices(session: &Session) -> Vec<String> {
    session
        .events
        .borrow()
        .iter()
        .filter_map(|seen| match seen {
            Seen::Notice(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// `log` のサーバーが受けた順の、起動と終了。
fn lifecycle(log: &std::path::Path) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|message| message["method"].as_str().map(str::to_owned))
        .filter(|method| ["initialize", "exit"].contains(&method.as_str()))
        .collect()
}

#[gpui_kit::test]
async fn rebuilding_restarts_every_server_and_shows_it_the_unsaved_text(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(
        &pulling(&[diagnostic(0, "php")]),
        &pushing(&[diagnostic(1, "laravel")]),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(
        cx,
        window,
        &fixture.root.join("routes/web.php"),
        "<?php\n$a;\n",
    );
    wait_until(cx, |cx| diagnostics(cx, &editor).len() == 2);
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| editor.insert("// ", window, cx));
    })
    .unwrap();

    rebuild(cx, &session);
    // 止まるのを待っている間も準備中と出し、古い診断は消す。
    assert_eq!(preparing(cx, &session), ["Laravel LSP", "php-taso-lsp"]);
    assert_eq!(diagnostics(cx, &editor), [] as [(u32, String); 0]);
    // 続けて選んでも、2 度は起動し直さない。
    rebuild(cx, &session);
    wait_until(cx, |cx| {
        opened(&fixture.php_log).len() == 2
            && opened(&fixture.laravel_log).len() == 2
            && diagnostics(cx, &editor).len() == 2
    });

    for log in [&fixture.php_log, &fixture.laravel_log] {
        // 前のサーバーが止まってから、次を起動する。
        assert_eq!(lifecycle(log), ["initialize", "exit", "initialize"]);
        let text = &logged(log, "textDocument/didOpen")[1]["params"]["textDocument"]["text"];
        assert_eq!(text, "// <?php\n$a;\n");
    }
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_eq!(
        notices(&session),
        [
            "索引を作り直します: Laravel LSP・php-taso-lsp を起動し直しています。",
            "索引は、いま作り直しているところです。",
        ]
    );
}

#[gpui_kit::test]
async fn rebuilding_while_a_server_initializes_starts_one_new_server_quietly(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let held = fixture.root.join("held");
    fs::write(&held, "").unwrap();
    fixture.install_php_server(&json!({"holdAnswer": {"initialize": held}}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("a.php"), "<?php\n");
    wait_until(cx, |_| logged(&fixture.php_log, "initialize").len() == 1);

    rebuild(cx, &session);
    wait_until(cx, |_| logged(&fixture.php_log, "initialize").len() == 2);
    fs::remove_file(&held).unwrap();
    wait_until(cx, |_| !opened(&fixture.php_log).is_empty());

    assert_eq!(opened(&fixture.php_log), ["a.php"]);
    // 途中で止めたサーバーを、起動の失敗として知らせない。
    assert_eq!(notices(&session).len(), 1);
}

#[gpui_kit::test]
async fn no_server_starts_until_every_pause_is_resumed(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let stopped: Vec<_> = (0..2)
        .map(|_| cx.update(|cx| session.servers.update(cx, LanguageServers::pause)))
        .collect();
    session.open(cx, window, &fixture.root.join("a.php"), "<?php\n");
    for stopped in stopped {
        stopped.await;
    }

    cx.update(|cx| session.servers.update(cx, LanguageServers::resume));
    cx.run_until_parked();
    cx.update(|cx| {
        let servers = session.servers.read(cx);
        assert!(servers.processes.is_empty());
        assert!(matches!(
            servers.servers.get(&ServerKind::Php),
            Some(super::Server::Starting)
        ));
    });

    cx.update(|cx| session.servers.update(cx, LanguageServers::resume));
    wait_until(cx, |_| opened(&fixture.php_log) == ["a.php"]);
}

#[gpui_kit::test]
async fn a_server_still_being_located_when_paused_starts_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    // 探し終えるのを待たずに止める。
    session.open(cx, window, &fixture.root.join("a.php"), "<?php\n");
    rebuild(cx, &session);

    wait_until(cx, |_| !opened(&fixture.php_log).is_empty());
    assert_eq!(lifecycle(&fixture.php_log), ["initialize"]);
}

#[gpui_kit::test]
async fn a_download_already_offered_is_not_offered_again(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("a.php"), "<?php\n");
    let offers = |session: &Session| session.count(|seen| matches!(seen, Seen::Offer(_)));
    wait_until(cx, |_| offers(&session) == 1);

    rebuild(cx, &session);
    cx.run_until_parked();

    assert_eq!(offers(&session), 1);
    assert_eq!(
        notices(&session),
        ["動いている言語サーバーはありません。索引は、次に起動したときに作ります。"]
    );
}

#[gpui_kit::test]
async fn a_server_with_no_open_file_is_stopped_until_one_is_opened(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let path = fixture.root.join("a.php");
    let editor = session.open(cx, window, &path, "<?php\n");
    wait_until(cx, |_| opened(&fixture.php_log).len() == 1);
    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.close_document(&editor, cx));
    });

    rebuild(cx, &session);
    wait_until(cx, |cx| !session.uses(cx, ServerKind::Php));
    assert_eq!(lifecycle(&fixture.php_log), ["initialize", "exit"]);

    session.open(cx, window, &path, "<?php\n");
    wait_until(cx, |_| opened(&fixture.php_log).len() == 2);
}

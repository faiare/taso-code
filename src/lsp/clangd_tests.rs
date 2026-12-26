//! clangd を使う流れの、偽のサーバーを通すテスト。

use std::fs;

use gpui_kit::TestAppContext;
use serde_json::{Value, json};

use super::multi_server_tests::{Fixture, diagnostic, diagnostics, opened, publishing_clangd};
use super::tests::{logged, open_window, wait_until};
use super::{LanguageServers, ServerKind};
use crate::file_types::{self, FileTypeStore};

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

#[gpui_kit::test]
async fn a_chosen_file_type_moves_the_file_to_the_server_of_that_type(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let log = publishing_clangd(&fixture, &json!({"publish": [diagnostic(0, "c")]}));
    let window = open_window(cx).await;
    cx.update(|cx| FileTypeStore::init_with_file(None, cx));
    let session = fixture.start(cx);
    let path = fixture.root.join("a.txt");
    let editor = session.open(cx, window, &path, "int a\n");
    assert!(!session.uses(cx, ServerKind::Clangd));

    let choose = |cx: &mut TestAppContext, language| {
        cx.update(|cx| {
            file_types::choose(Some(&fixture.root), &path, language, cx);
            session.servers.update(cx, |servers, cx| {
                servers.rename_document(path.clone(), &editor, cx);
            });
        });
    };
    choose(cx, Some("c"));
    wait_until(cx, |cx| diagnostics(cx, &editor) == [(0, "c".to_owned())]);
    assert_eq!(opened(&log), ["a.txt"]);
    let message = &logged(&log, "textDocument/didOpen")[0];
    assert_eq!(message["params"]["textDocument"]["languageId"], "c");

    choose(cx, None);
    wait_until(cx, |_| logged(&log, "textDocument/didClose").len() == 1);
    assert_eq!(diagnostics(cx, &editor), Vec::new());
}

#[gpui_kit::test]
async fn clangd_is_told_how_to_read_a_file_before_it_is_opened(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let log = publishing_clangd(&fixture, &json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let header = fixture.root.join("a.h");
    let source = fixture.root.join("b.cpp");
    session.open(cx, window, &header, "int a;\n");
    session.open(cx, window, &source, "int b;\n");
    wait_until(cx, |_| opened(&log).len() == 2);

    let messages: Vec<Value> = fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    for (path, language, read_as) in [(&header, "c", "-xc"), (&source, "cpp", "-xc++")] {
        let name = path.file_name().unwrap().to_str().unwrap();
        let told = messages
            .iter()
            .position(|message| {
                message["method"] == "workspace/didChangeConfiguration"
                    && message["params"]["settings"]["compilationDatabaseChanges"]
                        [path.to_str().unwrap()]["compilationCommand"]
                        == json!(["clang", read_as, path])
            })
            .expect(name);
        let shown = messages
            .iter()
            .position(|message| {
                message["method"] == "textDocument/didOpen"
                    && message["params"]["textDocument"]["uri"]
                        .as_str()
                        .is_some_and(|uri| uri.ends_with(name))
            })
            .expect(name);
        assert!(told < shown, "{name}");
        assert_eq!(
            messages[shown]["params"]["textDocument"]["languageId"],
            language
        );
    }
}

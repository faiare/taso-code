//! 問題の一覧の元になる診断を、開いていないファイルのものも含めて覚えるテスト。
//! 偽のサーバー（`super::tests::fake_language_server`）を rust-analyzer の役で動かす。

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};
use serde_json::{Value, json};

use super::multi_server_tests::{
    Fixture, Session, diagnostic, diagnostics, make_app, pulling, script,
};
use super::tests::{hold, logged, open_window, wait_until};
use super::{DiagnosticsChanged, uri};
use crate::file_watcher::FileChanges;

const PUBLISH: &str = "textDocument/publishDiagnostics";
const DID_OPEN: &str = "textDocument/didOpen";
const DID_SAVE: &str = "textDocument/didSave";
const DID_CLOSE: &str = "textDocument/didClose";

/// `path` の診断を `items` に入れ替える知らせ。
fn publish(path: &Path, items: &[Value]) -> Value {
    let uri = uri::from_path(path).unwrap();
    json!({"method": PUBLISH, "params": {"uri": uri, "diagnostics": items}})
}

/// 偽の rust-analyzer と、`main.rs`・`other.rs` のあるプロジェクト。
struct Rust {
    fixture: Fixture,
    log: PathBuf,
    main: PathBuf,
    other: PathBuf,
}

impl Rust {
    fn new() -> Self {
        let fixture = Fixture::empty();
        let log = fixture.root.with_file_name("rust.log");
        let main = fixture.root.join("main.rs");
        let other = fixture.root.join("other.rs");
        fs::write(&main, "fn main() {}\n").unwrap();
        fs::write(&other, "// 𠮷x\n").unwrap();
        Self {
            fixture,
            log,
            main,
            other,
        }
    }

    /// メソッドごとに、受けるたびに送るもの（`send`）を決めて、`main.rs` を開く。
    async fn open_main(&self, cx: &mut TestAppContext, send: Value) -> (AnyWindowHandle, Session) {
        let config = json!({
            "capabilities": {"positionEncoding": "utf-16", "textDocumentSync": 2},
            "send": send,
            "exitOn": "textDocument/hover"
        });
        script(&self.fixture.bin.join("rust-analyzer"), &self.log, &config);
        let window = open_window(cx).await;
        let session = self.fixture.start(cx);
        session.open(cx, window, &self.main, "fn main() {}\n");
        (window, session)
    }
}

/// プロジェクトの問題（ファイルの名前・行・文）。
fn problems(cx: &mut TestAppContext, session: &Session) -> Vec<(String, u32, String)> {
    cx.read(|cx| {
        let servers = session.servers.read(cx);
        servers
            .problems()
            .into_iter()
            .flat_map(|(path, problems)| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                problems.into_iter().map(move |problem| {
                    let diagnostic = &problem.diagnostic;
                    (
                        name.clone(),
                        diagnostic.range.start.line,
                        diagnostic.message.clone(),
                    )
                })
            })
            .collect()
    })
}

fn problem(name: &str, line: u32, message: &str) -> (String, u32, String) {
    (name.to_owned(), line, message.to_owned())
}

/// 診断が変わったと知らせたファイルの名前を、順に記録する。
fn record_changes(cx: &mut TestAppContext, session: &Session) -> Rc<RefCell<Vec<String>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let seen = seen.clone();
        cx.subscribe(&session.servers, move |_, DiagnosticsChanged(path), _| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            seen.borrow_mut().push(name);
        })
        .detach();
    });
    seen
}

#[gpui_kit::test]
async fn diagnostics_of_unopened_files_are_listed_with_those_of_open_files(
    cx: &mut TestAppContext,
) {
    let rust = Rust::new();
    let outside = rust.fixture.root.with_file_name("outside.rs");
    fs::write(&outside, "").unwrap();
    let send = json!({DID_OPEN: [[
        publish(&rust.other, &[diagnostic(3, "later"), diagnostic(1, "earlier")]),
        // なくなったファイルと、プロジェクトの外のファイル。
        publish(&rust.fixture.root.join("gone.rs"), &[diagnostic(0, "gone")]),
        publish(&outside, &[diagnostic(0, "outside")]),
        publish(&rust.main, &[diagnostic(0, "main")]),
    ]]});
    let (_, session) = rust.open_main(cx, send).await;
    wait_until(cx, |cx| problems(cx, &session).len() >= 3);

    assert_eq!(
        problems(cx, &session),
        [
            problem("main.rs", 0, "main"),
            problem("other.rs", 1, "earlier"),
            problem("other.rs", 3, "later"),
        ]
    );
}

#[gpui_kit::test]
async fn opening_a_file_moves_its_diagnostics_to_the_editor_and_closing_drops_them(
    cx: &mut TestAppContext,
) {
    let rust = Rust::new();
    // UTF-16 では「𠮷」を 2 つに数えるので、`x` は 5 列目になる。
    let mut item = diagnostic(0, "other");
    item["range"]["start"]["character"] = json!(5);
    item["range"]["end"]["character"] = json!(6);
    let send = json!({DID_OPEN: [[publish(&rust.other, &[item])]]});
    let (window, session) = rust.open_main(cx, send).await;
    wait_until(cx, |cx| !problems(cx, &session).is_empty());

    // 偽のサーバーは、2 つ目のファイルを開いても何も送らない。
    let editor = session.open(cx, window, &rust.other, "// 𠮷x\n");
    cx.run_until_parked();

    assert_eq!(diagnostics(cx, &editor), [(0, "other".to_owned())]);
    let shown = cx.read(|cx| session.servers.read(cx).problems_in(&rust.other));
    assert_eq!(shown.len(), 1, "二重に持たない");
    assert_eq!(shown[0].diagnostic.range.start.character, 4);

    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.close_document(&editor, cx));
    });
    assert_eq!(problems(cx, &session), []);
}

#[gpui_kit::test]
async fn diagnostics_sent_after_closing_a_file_are_listed(cx: &mut TestAppContext) {
    let rust = Rust::new();
    let send = json!({
        DID_OPEN: [[publish(&rust.main, &[diagnostic(0, "native"), diagnostic(1, "check")])]],
        DID_CLOSE: [[publish(&rust.main, &[diagnostic(1, "check")])]]
    });
    let (_, session) = rust.open_main(cx, send).await;
    wait_until(cx, |cx| problems(cx, &session).len() == 2);
    // `main.rs` のエディタを閉じる。
    let editor = cx.read(|cx| session.servers.read(cx).documents[0].editor.clone());

    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.close_document(&editor, cx));
    });
    wait_until(cx, |cx| !problems(cx, &session).is_empty());

    assert_eq!(problems(cx, &session), [problem("main.rs", 1, "check")]);
}

#[gpui_kit::test]
async fn diagnostics_of_a_deleted_file_are_dropped(cx: &mut TestAppContext) {
    let rust = Rust::new();
    let dir = rust.fixture.root.join("dir");
    let inside = dir.join("inside.rs");
    fs::create_dir(&dir).unwrap();
    fs::write(&inside, "").unwrap();
    let send = json!({DID_OPEN: [[
        publish(&rust.other, &[diagnostic(0, "other")]),
        publish(&inside, &[diagnostic(0, "inside")]),
    ]]});
    let (_, session) = rust.open_main(cx, send).await;
    wait_until(cx, |cx| problems(cx, &session).len() == 2);

    // 残っているファイルの変更では捨てない。
    session.files_changed(cx, &FileChanges::of([rust.other.clone()]));
    assert_eq!(problems(cx, &session).len(), 2);

    fs::remove_dir_all(&dir).unwrap();
    session.files_changed(cx, &FileChanges::of([dir]));
    assert_eq!(problems(cx, &session), [problem("other.rs", 0, "other")]);
}

#[gpui_kit::test]
async fn diagnostics_of_a_server_that_exited_are_dropped(cx: &mut TestAppContext) {
    let rust = Rust::new();
    let send = json!({DID_OPEN: [[
        publish(&rust.main, &[diagnostic(0, "main")]),
        publish(&rust.other, &[diagnostic(0, "other")]),
    ]]});
    let (window, session) = rust.open_main(cx, send).await;
    wait_until(cx, |cx| problems(cx, &session).len() == 2);
    let changes = record_changes(cx, &session);

    // 偽のサーバーは、ホバーを尋ねられると終了する。
    let editor = cx.read(|cx| session.servers.read(cx).documents[0].editor.clone());
    cx.update_window(window, |_, window, cx| {
        let state = editor.read(cx);
        let text = state.text().clone();
        let provider = state.lsp().hover_provider.clone().unwrap();
        provider.hover(&text, 0, window, cx).detach();
    })
    .unwrap();
    wait_until(cx, |cx| problems(cx, &session).is_empty());

    let mut names = changes.borrow().clone();
    names.sort();
    assert_eq!(names, ["main.rs", "other.rs"]);
}

#[gpui_kit::test]
async fn a_change_is_reported_only_when_the_diagnostics_differ(cx: &mut TestAppContext) {
    let rust = Rust::new();
    let same = [
        publish(&rust.main, &[diagnostic(0, "main")]),
        publish(&rust.other, &[diagnostic(0, "other")]),
    ];
    let send = json!({
        DID_OPEN: [same.clone()],
        DID_SAVE: [same, [publish(&rust.other, &[])]]
    });
    let (_, session) = rust.open_main(cx, send).await;
    wait_until(cx, |cx| problems(cx, &session).len() == 2);
    let changes = record_changes(cx, &session);
    let editor = cx.read(|cx| session.servers.read(cx).documents[0].editor.clone());

    session.saved(cx, &editor);
    session.saved(cx, &editor);
    // 1 度目の保存で同じものが、2 度目で `other.rs` の空の一覧が届く。
    wait_until(cx, |cx| problems(cx, &session).len() == 1);

    assert_eq!(*changes.borrow(), ["other.rs"]);
}

#[gpui_kit::test]
async fn an_answer_that_arrives_after_closing_the_file_is_not_kept(cx: &mut TestAppContext) {
    const PULL: &str = "textDocument/diagnostic";
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    let file = fixture.root.join("web.php");
    fs::write(&file, "<?php\n").unwrap();
    let gate = hold(&fixture.root.with_file_name("answer.log"));
    fs::write(&gate, "").unwrap();
    let mut config = pulling(&[diagnostic(0, "late")]);
    config["holdAnswer"] = json!({PULL: gate});
    fixture.install_php_server(&config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &file, "<?php\n");
    wait_until(cx, |_| !logged(&fixture.php_log, PULL).is_empty());

    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.close_document(&editor, cx));
    });
    fs::remove_file(&gate).unwrap();
    wait_until(cx, |_| !logged(&fixture.php_log, DID_CLOSE).is_empty());

    assert_eq!(problems(cx, &session), []);
}

#[gpui_kit::test]
async fn answers_to_a_pull_do_not_replace_what_the_server_sent(cx: &mut TestAppContext) {
    const PULL: &str = "textDocument/diagnostic";
    let rust = Rust::new();
    // rust-analyzer は、`cargo check` の結果を送ってきて、独自の解析は尋ねると答える。
    let config = json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "diagnosticProvider": {"interFileDependencies": true, "workspaceDiagnostics": false}
        },
        "send": {DID_OPEN: [
            [publish(&rust.other, &[diagnostic(0, "check")])],
            []
        ]},
        "results": {PULL: {"kind": "full", "items": [diagnostic(1, "native")]}}
    });
    script(&rust.fixture.bin.join("rust-analyzer"), &rust.log, &config);
    let window = open_window(cx).await;
    let session = rust.fixture.start(cx);
    session.open(cx, window, &rust.main, "fn main() {}\n");
    let row = |file: &str, line, text: &str| (file.to_owned(), line, text.to_owned());
    wait_until(cx, |cx| {
        problems(cx, &session) == [row("main.rs", 1, "native"), row("other.rs", 0, "check")]
    });

    let editor = session.open(cx, window, &rust.other, "// 𠮷x\n");
    // 尋ねた答えが届いた。
    let native = row("other.rs", 1, "native");
    wait_until(cx, |cx| problems(cx, &session).contains(&native));

    assert_eq!(
        diagnostics(cx, &editor),
        [(0, "check".to_owned()), (1, "native".to_owned())]
    );
}

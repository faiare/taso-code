//! コードアクションの候補を尋ね、選ばれたものの行うことを決める結合テスト。
//!
//! 偽のサーバー（`super::tests::fake_language_server`）を動かす。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use lsp_types::CodeAction;
use serde_json::{Value, json};

use super::code_actions::ActionPlan;
use super::multi_server_tests::{Fixture, Seen, Session, begin, diagnostics, publish, script};
use super::tests::{logged, open_window, wait_until};
use super::{LanguageServers, LanguageServersEvent, OfferedAction, Server, ServerKind, uri};
use crate::file_ops::{FileOperation, run_all};
use crate::test_wait;

const ASK: &str = "textDocument/codeAction";
const RESOLVE: &str = "codeAction/resolve";

fn capabilities(resolves: bool, commands: &[&str]) -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "codeActionProvider": {"resolveProvider": resolves},
        "executeCommandProvider": {"commands": commands}
    })
}

/// `actions` を答えるサーバー。
fn answering(actions: &Value) -> Value {
    json!({"capabilities": capabilities(false, &["run"]), "results": {ASK: actions}})
}

fn edit(path: &Path, text: &str) -> Value {
    json!({"changes": {uri::from_path(path).unwrap().as_str(): [{
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}},
        "newText": text
    }]}})
}

struct Opened {
    fixture: Fixture,
    session: Session,
    window: AnyWindowHandle,
    editor: Entity<EditorState>,
}

impl Opened {
    /// `php` のサーバーで `text` を開く。
    async fn php(cx: &mut TestAppContext, php: &Value, text: &str) -> Self {
        let fixture = Fixture::empty();
        fixture.install_php_server(php);
        Self::new(cx, fixture, text).await
    }

    async fn new(cx: &mut TestAppContext, fixture: Fixture, text: &str) -> Self {
        let window = open_window(cx).await;
        let session = fixture.start(cx);
        let editor = session.open(cx, window, &fixture.root.join("a.php"), text);
        let opened = Self {
            fixture,
            session,
            window,
            editor,
        };
        opened.wait_ready(cx);
        opened
    }

    /// 見せるサーバーがすべて使えるようになるのを待つ。
    fn wait_ready(&self, cx: &mut TestAppContext) {
        wait_until(cx, |cx| {
            cx.update(|cx| {
                let servers = self.session.servers.read(cx);
                servers.documents[0]
                    .views
                    .iter()
                    .all(|view| view.provider.is_some())
            })
        });
    }

    /// 部品が呼ぶのと同じ受け口で、`range` の候補を尋ねる。
    fn ask(
        &self,
        cx: &mut TestAppContext,
        range: std::ops::Range<usize>,
    ) -> gpui_kit::Task<Result<Vec<CodeAction>>> {
        cx.update_window(self.window, |_, window, cx| {
            let provider = self.editor.update(cx, |editor, cx| {
                editor.set_selected_range(range.clone(), cx);
                editor.lsp().code_action_providers[0].clone()
            });
            provider.code_actions(self.editor.clone(), range, window, cx)
        })
        .unwrap()
    }

    fn list(&self, cx: &mut TestAppContext, range: std::ops::Range<usize>) -> Vec<CodeAction> {
        let task = self.ask(cx, range);
        test_wait::wait_until(cx, |_| task.is_ready());
        cx.foreground_executor().block_on(task).unwrap()
    }

    fn choose(&self, cx: &mut TestAppContext, action: &CodeAction) -> Option<Rc<OfferedAction>> {
        let chosen = Rc::new(RefCell::new(None));
        let _events = cx.update(|cx| {
            let chosen = chosen.clone();
            cx.subscribe(&self.session.servers, move |_, event, _| {
                if let LanguageServersEvent::ApplyAction(action) = event {
                    *chosen.borrow_mut() = Some(action.clone());
                }
            })
        });
        cx.update_window(self.window, |_, window, cx| {
            let provider = self.editor.read(cx).lsp().code_action_providers[0].clone();
            provider
                .perform_code_action(self.editor.clone(), action.clone(), true, window, cx)
                .detach();
        })
        .unwrap();
        chosen.take()
    }

    fn plan(&self, cx: &mut TestAppContext, action: Rc<OfferedAction>) -> Result<ActionPlan> {
        let task = cx.update(|cx| {
            self.session
                .servers
                .update(cx, |_, cx| LanguageServers::plan_action(action, cx))
        });
        test_wait::wait_until(cx, |_| task.is_ready());
        cx.foreground_executor().block_on(task)
    }

    fn insert(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.window, |_, window, cx| {
            self.editor
                .update(cx, |editor, cx| editor.insert(text, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn notices(&self) -> Vec<String> {
        let events = self.session.events.borrow();
        events
            .iter()
            .filter_map(|seen| match seen {
                Seen::Notice(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }
}

fn titles(actions: &[CodeAction]) -> Vec<&str> {
    actions.iter().map(|action| action.title.as_str()).collect()
}

fn diagnostic(line: u32, start: u32, end: u32, message: &str) -> Value {
    json!({
        "range": {
            "start": {"line": line, "character": start},
            "end": {"line": line, "character": end}
        },
        "severity": 1,
        "message": message,
        "data": {"id": message}
    })
}

#[gpui_kit::test]
async fn overlapping_diagnostics_are_sent_back_unchanged_in_the_units_of_the_server(
    cx: &mut TestAppContext,
) {
    // 「😀」は UTF-16 で 2、エディタでは 1。
    let text = "/* 😀 */ foo();\nbar();\n";
    let pushed = diagnostic(0, 9, 12, "pushed");
    let pulled = diagnostic(0, 9, 14, "pulled");
    let mut config = json!({
        "capabilities": capabilities(false, &[]),
        "publish": [pushed, diagnostic(1, 0, 3, "elsewhere")],
        "results": {
            ASK: [],
            "textDocument/diagnostic": {"kind": "full", "items": [pulled]}
        }
    });
    config["capabilities"]["diagnosticProvider"] =
        json!({"interFileDependencies": false, "workspaceDiagnostics": false});
    let opened = Opened::php(cx, &config, text).await;
    wait_until(cx, |cx| {
        cx.update(|cx| {
            let servers = opened.session.servers.read(cx);
            let view = &servers.documents[0].views[0];
            !view.published.is_empty() && !view.pulled.is_empty()
        })
    });
    assert_ne!(diagnostics(cx, &opened.editor), [] as [(u32, String); 0]);

    let start = text.find("foo").unwrap();
    opened.list(cx, start..start + 3);

    let asked = logged(&opened.fixture.php_log, ASK);
    let params = &asked[0]["params"];
    assert_eq!(
        params["range"],
        json!({"start": {"line": 0, "character": 9}, "end": {"line": 0, "character": 12}})
    );
    assert_eq!(params["context"]["diagnostics"], json!([pushed, pulled]));
    assert_eq!(params["context"]["triggerKind"], 1);
}

#[gpui_kit::test]
async fn only_usable_actions_are_offered_with_quick_fixes_first(cx: &mut TestAppContext) {
    let change = json!({"changes": {}});
    let opened = Opened::php(
        cx,
        &answering(&json!([
            {"title": "refactor", "kind": "refactor.extract", "edit": change},
            {"title": "fix", "kind": "quickfix", "edit": change},
            {"title": "disabled", "kind": "quickfix", "edit": change, "disabled": {"reason": "x"}},
            {"title": "preferred", "kind": "quickfix.import", "edit": change, "isPreferred": true},
            {"title": "client", "command": {"title": "c", "command": "rust-analyzer.runSingle"}},
            {"title": "bare client", "command": "editor.action.rename"},
            {"title": "server", "command": {"title": "s", "command": "run"}},
            {"title": "bare server", "command": "run"},
            {"title": "nothing", "kind": "quickfix"},
            {"title": "css", "command": "_css.applyCodeAction", "arguments": ["file:///a.css", 1, []]}
        ])),
        "<?php\n",
    )
    .await;

    let actions = opened.list(cx, 0..0);

    assert_eq!(
        titles(&actions),
        [
            "preferred",
            "fix",
            "css",
            "refactor",
            "server",
            "bare server"
        ]
    );
    assert_eq!(opened.notices(), [] as [String; 0]);
}

#[gpui_kit::test]
async fn the_client_command_of_the_css_server_becomes_an_edit(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let path = fixture.root.join("a.php");
    let arguments = json!([uri::from_path(&path).unwrap().as_str(), 1, [{
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 4}},
        "newText": "color"
    }]]);
    fixture.install_php_server(&answering(&json!([
        {"title": "css", "command": "_css.applyCodeAction", "arguments": arguments}
    ])));
    std::fs::write(&path, "colr: red\n").unwrap();
    let opened = Opened::new(cx, fixture, "colr: red\n").await;

    let actions = opened.list(cx, 0..0);
    let action = opened.choose(cx, &actions[0]).unwrap();
    let plan = opened.plan(cx, action).unwrap();

    assert!(plan.command.is_none());
    let (_, failed) = run_all(plan.edit.unwrap().into_operations().unwrap());
    assert_eq!(failed, [] as [(FileOperation, String); 0]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "color: red\n");
}

#[gpui_kit::test]
async fn actions_of_all_servers_are_merged_and_resolved_by_their_own_server(
    cx: &mut TestAppContext,
) {
    let path = Fixture::empty().root;
    let php = json!({"capabilities": capabilities(false, &[]), "results": {
        ASK: [{"title": "php", "kind": "refactor", "edit": edit(&path, "x")}]
    }});
    let unresolved = json!({"title": "laravel", "kind": "quickfix", "data": {"id": 7}});
    let laravel = json!({"capabilities": capabilities(true, &[]), "results": {
        ASK: [unresolved],
        RESOLVE: {"title": "laravel", "command": {"title": "", "command": "unknown"}}
    }});
    let opened = Opened::new(cx, Fixture::laravel(&php, &laravel), "<?php\n").await;

    let actions = opened.list(cx, 0..0);
    assert_eq!(titles(&actions), ["laravel", "php"]);
    let action = opened.choose(cx, &actions[0]).unwrap();
    // 尋ねても、できることが返ってこなかった。
    assert!(opened.plan(cx, action).is_err());

    assert_eq!(logged(&opened.fixture.php_log, RESOLVE), [] as [Value; 0]);
    let resolved = logged(&opened.fixture.laravel_log, RESOLVE);
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0]["params"], unresolved);
}

#[gpui_kit::test]
async fn a_failing_server_does_not_hide_the_actions_of_the_other(cx: &mut TestAppContext) {
    let failure = json!({"error": {"code": -32603, "message": "broken"}});
    let failing = json!({
        "capabilities": capabilities(false, &[]), "results": {ASK: failure}
    });
    let working = answering(&json!([{"title": "ok", "edit": {"changes": {}}}]));
    let opened = Opened::new(cx, Fixture::laravel(&failing, &working), "<?php\n").await;

    assert_eq!(titles(&opened.list(cx, 0..0)), ["ok"]);

    let alone = Opened::php(cx, &failing, "<?php\n").await;
    assert_eq!(alone.list(cx, 0..0), [] as [CodeAction; 0]);
    assert_eq!(
        alone.notices(),
        ["修正や変換の候補を調べられません: broken"]
    );
}

#[gpui_kit::test]
async fn having_no_actions_is_told(cx: &mut TestAppContext) {
    let opened = Opened::php(cx, &answering(&Value::Null), "<?php\n").await;

    assert_eq!(opened.list(cx, 0..0), [] as [CodeAction; 0]);
    assert_eq!(
        opened.notices(),
        ["ここで使える修正や変換の候補はありません。"]
    );

    let without = json!({"capabilities": {"textDocumentSync": 2}});
    let opened = Opened::php(cx, &without, "<?php\n").await;
    assert_eq!(opened.list(cx, 0..0), [] as [CodeAction; 0]);
    assert_eq!(
        opened.notices(),
        ["このファイルの言語サーバーは、修正や変換の候補を出せません。"]
    );
    assert_eq!(logged(&opened.fixture.php_log, ASK), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn a_server_that_is_still_starting_is_not_waited_for(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&answering(&json!([])));
    let hold = super::tests::hold(&fixture.php_log);
    std::fs::write(&hold, "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("a.php"), "<?php\n");
    let opened = Opened {
        fixture,
        session,
        window,
        editor,
    };

    assert_eq!(opened.list(cx, 0..0), [] as [CodeAction; 0]);

    assert_eq!(
        opened.notices(),
        ["言語サーバーを準備しています。終わってから、もう一度行ってください。"]
    );
    std::fs::remove_file(hold).unwrap();
}

#[gpui_kit::test]
async fn actions_are_dropped_when_the_file_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hold = dir.path().join("hold");
    std::fs::write(&hold, "").unwrap();
    let mut config = answering(&json!([{"title": "fix", "edit": {"changes": {}}}]));
    config["holdAnswer"] = json!({ASK: hold});
    let opened = Opened::php(cx, &config, "<?php\n").await;

    // 答えを待つ間の編集。
    let task = opened.ask(cx, 0..0);
    opened.insert(cx, "x");
    std::fs::remove_file(hold).unwrap();
    test_wait::wait_until(cx, |_| task.is_ready());
    assert_eq!(
        cx.foreground_executor().block_on(task).unwrap(),
        [] as [CodeAction; 0]
    );
    assert_eq!(opened.notices(), [] as [String; 0]);

    // メニューを出した後の編集。
    let actions = opened.list(cx, 0..0);
    let action = opened.choose(cx, &actions[0]).unwrap();
    opened.insert(cx, "y");
    let error = opened.plan(cx, action).err().unwrap();
    assert!(error.to_string().contains("もう一度"), "{error}");
}

#[gpui_kit::test]
async fn an_action_of_an_earlier_menu_is_not_applied(cx: &mut TestAppContext) {
    let opened = Opened::php(
        cx,
        &answering(&json!([{"title": "fix", "edit": {"changes": {}}}])),
        "<?php\n",
    )
    .await;
    let old = opened.list(cx, 0..0);
    let new = opened.list(cx, 0..0);

    assert!(opened.choose(cx, &old[0]).is_none());
    assert!(opened.choose(cx, &new[0]).is_some());
}

#[gpui_kit::test]
async fn edits_are_refused_while_no_chosen_command_is_running(cx: &mut TestAppContext) {
    let request = json!({
        "id": "edit-1", "method": "workspace/applyEdit", "params": {"edit": {"changes": {}}}
    });
    let mut config = answering(&json!([]));
    config["send"] = json!({"textDocument/didOpen": [[request]]});
    let opened = Opened::php(cx, &config, "<?php\n").await;

    wait_until(cx, |_| {
        logged(&opened.fixture.php_log, "$response")
            .iter()
            .any(|response| {
                response["id"] == "edit-1" && response["result"]["applied"] == json!(false)
            })
    });
}

const ORGANIZE: &str = "source.organizeImports";

impl Opened {
    /// インポートの整理を尋ねる。
    fn ask_to_organize(
        &self,
        cx: &mut TestAppContext,
    ) -> gpui_kit::Task<Option<Rc<OfferedAction>>> {
        cx.update(|cx| {
            self.session
                .servers
                .update(cx, |servers, cx| servers.organize_imports(&self.editor, cx))
        })
    }

    /// 尋ねて、返ってきた操作の名前を待つ。
    fn organize(&self, cx: &mut TestAppContext) -> Option<String> {
        let task = self.ask_to_organize(cx);
        test_wait::wait_until(cx, |_| task.is_ready());
        let action = cx.foreground_executor().block_on(task);
        action.map(|action| action.title().to_owned())
    }
}

/// `provider` を `codeActionProvider` として宣言し、整理の操作を 1 つ答えるサーバー。
fn organizing(provider: &Value) -> Value {
    let mut config = answering(&json!([
        {"title": "organize", "kind": ORGANIZE, "edit": {"changes": {}}}
    ]));
    config["capabilities"]["codeActionProvider"] = provider.clone();
    config
}

#[gpui_kit::test]
async fn organizing_asks_about_the_whole_file_and_takes_the_first_action_of_that_kind(
    cx: &mut TestAppContext,
) {
    // `only` を見ないサーバー。「😀」は UTF-16 で 2。
    let change = json!({"changes": {}});
    let opened = Opened::php(
        cx,
        &answering(&json!([
            {"title": "preferred fix", "kind": "quickfix", "edit": change, "isPreferred": true},
            {"title": "all", "kind": "source.fixAll", "edit": change},
            {"title": "parent", "kind": "source", "edit": change},
            {"title": "similar", "kind": "source.organizeImportsLater", "edit": change},
            {"title": "no kind", "edit": change},
            {"title": "command", "command": "run"},
            {"title": "first", "kind": "source.organizeImports.ts", "edit": change},
            {"title": "second", "kind": ORGANIZE, "edit": change, "isPreferred": true}
        ])),
        "<?php\nuse B;\nuse A; // 😀",
    )
    .await;
    // 選択やカーソルの位置には関わらない。
    cx.update(|cx| {
        opened
            .editor
            .update(cx, |editor, cx| editor.set_selected_range(6..9, cx));
    });

    assert_eq!(opened.organize(cx).as_deref(), Some("first"));

    let asked = logged(&opened.fixture.php_log, ASK);
    assert_eq!(asked.len(), 1);
    let params = &asked[0]["params"];
    assert_eq!(
        params["range"],
        json!({"start": {"line": 0, "character": 0}, "end": {"line": 2, "character": 12}})
    );
    assert_eq!(params["context"]["only"], json!([ORGANIZE]));
    assert_eq!(opened.notices(), [] as [String; 0]);
}

#[gpui_kit::test]
async fn only_servers_that_may_organize_imports_are_asked(cx: &mut TestAppContext) {
    for provider in [
        json!(true),
        json!({}),
        json!({"codeActionKinds": ["source"]}),
        json!({"codeActionKinds": ["quickfix", ORGANIZE]}),
        // TypeScript 7 の宣言。
        json!({"codeActionKinds": ["quickfix", "source.organizeImports.ts"]}),
    ] {
        let opened = Opened::php(cx, &organizing(&provider), "<?php\n").await;

        assert_eq!(
            opened.organize(cx).as_deref(),
            Some("organize"),
            "{provider}"
        );
        assert_eq!(logged(&opened.fixture.php_log, ASK).len(), 1, "{provider}");
    }

    for provider in [
        json!(null),
        json!(false),
        json!({"codeActionKinds": []}),
        json!({"codeActionKinds": ["quickfix", "source.fixAll"]}),
    ] {
        let opened = Opened::php(cx, &organizing(&provider), "<?php\n").await;

        assert_eq!(opened.organize(cx), None, "{provider}");
        assert_eq!(
            opened.notices(),
            ["このファイルの言語サーバーは、インポートの整理に対応していません。"],
            "{provider}"
        );
        assert_eq!(
            logged(&opened.fixture.php_log, ASK),
            [] as [Value; 0],
            "{provider}"
        );
    }
}

#[gpui_kit::test]
async fn organizing_skips_the_server_that_declares_other_kinds(cx: &mut TestAppContext) {
    let other = organizing(&json!({"codeActionKinds": ["quickfix"]}));
    let able = organizing(&json!({"codeActionKinds": [ORGANIZE]}));
    let opened = Opened::new(cx, Fixture::laravel(&other, &able), "<?php\n").await;

    assert_eq!(opened.organize(cx).as_deref(), Some("organize"));

    assert_eq!(logged(&opened.fixture.php_log, ASK), [] as [Value; 0]);
    assert_eq!(logged(&opened.fixture.laravel_log, ASK).len(), 1);
}

#[gpui_kit::test]
async fn why_imports_were_not_organized_is_told(cx: &mut TestAppContext) {
    let failure = json!({"error": {"code": -32603, "message": "broken"}});
    let mut failing = answering(&json!([]));
    failing["results"][ASK] = failure;
    let others = json!([{"title": "fix", "kind": "quickfix", "edit": {"changes": {}}}]);
    for (answer, notice) in [
        (answering(&Value::Null), "整理するインポートはありません。"),
        (answering(&others), "整理するインポートはありません。"),
        (failing.clone(), "インポートを整理できません: broken"),
    ] {
        let opened = Opened::php(cx, &answer, "<?php\n").await;

        assert_eq!(opened.organize(cx), None);
        assert_eq!(opened.notices(), [notice]);
    }

    // ほかのサーバーが答えれば、失敗は知らせない。
    let able = organizing(&json!(true));
    let opened = Opened::new(cx, Fixture::laravel(&failing, &able), "<?php\n").await;
    assert_eq!(opened.organize(cx).as_deref(), Some("organize"));
    assert_eq!(opened.notices(), [] as [String; 0]);
}

#[gpui_kit::test]
async fn organizing_does_not_wait_for_a_server_that_is_still_starting(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&organizing(&json!(true)));
    let hold = super::tests::hold(&fixture.php_log);
    std::fs::write(&hold, "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("a.php"), "<?php\n");
    let opened = Opened {
        fixture,
        session,
        window,
        editor,
    };

    assert_eq!(opened.organize(cx), None);

    assert_eq!(
        opened.notices(),
        ["言語サーバーを準備しています。終わってから、もう一度行ってください。"]
    );
    std::fs::remove_file(hold).unwrap();
}

#[gpui_kit::test]
async fn organizing_is_dropped_when_the_file_is_edited_while_asking(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hold = dir.path().join("hold");
    std::fs::write(&hold, "").unwrap();
    let mut config = organizing(&json!(true));
    config["holdAnswer"] = json!({ASK: hold});
    let opened = Opened::php(cx, &config, "<?php\n").await;

    let task = opened.ask_to_organize(cx);
    opened.insert(cx, "x");
    std::fs::remove_file(hold).unwrap();
    test_wait::wait_until(cx, |_| task.is_ready());

    assert!(cx.foreground_executor().block_on(task).is_none());
    assert_eq!(
        opened.notices(),
        [
            "整理の方法を調べている間に編集されたため、何も変えませんでした。もう一度行ってください。"
        ]
    );
}

const NOTHING_UNUSED: &str = "未使用と確かめられた use はありません。保存した後の cargo check が終わっていなければ、終わってから、もう一度行ってください。";

/// 3 行目の `BTreeMap` を使っていない、Rust のファイル。
const UNUSED: &str =
    "// 1\nuse std::collections::{\n    BTreeMap,\n    HashMap,\n};\nfn main() {}\n";

/// `UNUSED` から `BTreeMap` を消したもの。残りの並びは rustc の修正のまま。
const REMOVED: &str = "// 1\nuse std::collections::{\n    HashMap,\n};\nfn main() {}\n";

fn replacing(path: &Path, start: (u32, u32), end: (u32, u32), new_text: &str) -> Value {
    json!({"changes": {uri::from_path(path).unwrap().as_str(): [{
        "range": {
            "start": {"line": start.0, "character": start.1},
            "end": {"line": end.0, "character": end.1}
        },
        "newText": new_text
    }]}})
}

fn warning(code: &str, message: &str) -> Value {
    json!({
        "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 12}},
        "severity": 2,
        "code": code,
        "source": "rustc",
        "message": message
    })
}

/// 偽の rust-analyzer の設定と、開くファイル。
struct RustCase {
    fixture: Fixture,
    path: std::path::PathBuf,
    config: Value,
}

impl RustCase {
    /// `UNUSED` に警告を出し、rustc の修正（同じものを 2 つ）と `remove_unused_imports` を答える。
    /// 本物と同じく、後者の編集は `codeAction/resolve` で返す。
    fn new() -> Self {
        let fixture = Fixture::empty();
        let path = fixture.root.join("main.rs");
        std::fs::write(&path, UNUSED).unwrap();
        let rustc = json!({
            "title": "remove the unused import",
            "kind": "quickfix",
            "edit": replacing(&path, (2, 0), (3, 0), "")
        });
        let assist = json!({
            "title": "Remove all unused imports",
            "kind": "quickfix",
            "data": {"id": "remove_unused_imports:QuickFix:0"}
        });
        // 空白と末尾の `,` は rustc の修正と違う。
        let mut resolved = assist.clone();
        resolved["edit"] = replacing(&path, (1, 22), (4, 1), "{\n\n    HashMap\n}");
        let config = json!({
            "capabilities": capabilities(true, &[]),
            // 読み込みを終えたと知らせる。届くまで、準備中とみなされる。
            "send": {"textDocument/didOpen": [[
                {"method": "experimental/serverStatus", "params": {"quiescent": true}}
            ]]},
            "publish": [warning("unused_imports", "unused import: `BTreeMap`")],
            "results": {ASK: [rustc, rustc, assist], RESOLVE: resolved}
        });
        Self {
            fixture,
            path,
            config,
        }
    }

    fn log(&self) -> std::path::PathBuf {
        self.fixture.root.with_file_name("rust.log")
    }

    async fn open(self, cx: &mut TestAppContext) -> (Opened, std::path::PathBuf) {
        let log = self.log();
        script(&self.fixture.bin.join("rust-analyzer"), &log, &self.config);
        let window = open_window(cx).await;
        let session = self.fixture.start(cx);
        let editor = session.open(cx, window, &self.path, UNUSED);
        let opened = Opened {
            fixture: self.fixture,
            session,
            window,
            editor,
        };
        opened.wait_ready(cx);
        // 警告は、読み込みを終えた知らせより先に届く。その間は `preparing` も空なので、答えられるかを見る。
        wait_until(cx, |cx| {
            cx.update(|cx| {
                let servers = opened.session.servers.read(cx);
                let server = servers.servers.get(&ServerKind::RustAnalyzer);
                !servers.documents[0].views[0].published.is_empty()
                    && matches!(server, Some(Server::Running(running)) if running.is_ready())
            })
        });
        (opened, log)
    }
}

#[gpui_kit::test]
async fn unused_imports_of_rust_that_both_fixes_agree_on_are_removed_once(cx: &mut TestAppContext) {
    let case = RustCase::new();
    let path = case.path.clone();
    let (opened, log) = case.open(cx).await;

    let task = opened.ask_to_organize(cx);
    test_wait::wait_until(cx, |_| task.is_ready());
    let action = cx.foreground_executor().block_on(task).unwrap();

    assert_eq!(action.title(), "未使用の use を削除");
    let plan = opened.plan(cx, action).unwrap();
    assert!(plan.command.is_none());
    let (_, failed) = run_all(plan.edit.unwrap().into_operations().unwrap());
    assert_eq!(failed, [] as [(FileOperation, String); 0]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), REMOVED);
    assert_eq!(opened.notices(), [] as [String; 0]);

    // ファイル全体を尋ねてから、警告の始まりの位置を尋ねる。
    let asked = logged(&log, ASK);
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(
        asked[0]["params"]["range"],
        json!({"start": {"line": 0, "character": 0}, "end": {"line": 6, "character": 0}})
    );
    assert_eq!(
        asked[1]["params"]["range"],
        json!({"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 4}})
    );
    for request in &asked {
        assert_eq!(request["params"]["context"]["only"], json!(["quickfix"]));
    }
}

#[gpui_kit::test]
async fn imports_of_rust_are_kept_unless_confirmed_to_be_unused(cx: &mut TestAppContext) {
    for reason in [
        "rust-analyzer が違う直し方をする",
        "rust-analyzer に操作がない",
        "操作の種類が違う",
        "rustc の修正がない",
        "警告の位置が古い",
        "警告の code が違う",
    ] {
        let mut case = RustCase::new();
        let results = &mut case.config["results"];
        match reason {
            "rust-analyzer が違う直し方をする" => {
                results[RESOLVE]["edit"] = replacing(&case.path, (1, 0), (5, 0), "");
            }
            "rust-analyzer に操作がない" => {
                results[ASK].as_array_mut().unwrap().pop();
            }
            "操作の種類が違う" => {
                results[ASK][2]["data"]["id"] = json!("merge_imports:RefactorRewrite:0");
                results[RESOLVE]["data"]["id"] = json!("merge_imports:RefactorRewrite:0");
            }
            // 編集まで付いていても、自分自身とは比べない。
            "rustc の修正がない" => {
                let assist = results[RESOLVE].clone();
                results[ASK] = json!([assist]);
            }
            "警告の位置が古い" => {
                case.config["publish"] =
                    json!([warning("unused_imports", "unused import: `HashSet`")]);
            }
            _ => {
                case.config["publish"] =
                    json!([warning("unused_variables", "unused variable: `BTreeMap`")]);
            }
        }
        let (opened, _) = case.open(cx).await;

        assert_eq!(opened.organize(cx), None, "{reason}");
        assert_eq!(opened.notices(), [NOTHING_UNUSED], "{reason}");
    }
}

#[gpui_kit::test]
async fn why_imports_of_rust_were_not_organized_is_told(cx: &mut TestAppContext) {
    let failure = json!({"error": {"code": -32603, "message": "broken"}});
    // 1 回目の問い合わせの失敗と、比べる相手を得るときの失敗。
    for method in [ASK, RESOLVE] {
        let mut case = RustCase::new();
        case.config["results"][method] = failure.clone();
        let (opened, _) = case.open(cx).await;

        assert_eq!(opened.organize(cx), None, "{method}");
        assert_eq!(
            opened.notices(),
            ["インポートを整理できません: broken"],
            "{method}"
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let hold = dir.path().join("hold");
    std::fs::write(&hold, "").unwrap();
    let mut case = RustCase::new();
    case.config["holdAnswer"] = json!({ASK: hold});
    let (opened, _) = case.open(cx).await;

    let task = opened.ask_to_organize(cx);
    opened.insert(cx, "x");
    std::fs::remove_file(hold).unwrap();
    test_wait::wait_until(cx, |_| task.is_ready());

    assert!(cx.foreground_executor().block_on(task).is_none());
    assert_eq!(
        opened.notices(),
        [
            "整理の方法を調べている間に編集されたため、何も変えませんでした。もう一度行ってください。"
        ]
    );

    // 準備中のサーバーは待たない。
    let case = RustCase::new();
    let hold = super::tests::hold(&case.log());
    std::fs::write(&hold, "").unwrap();
    script(
        &case.fixture.bin.join("rust-analyzer"),
        &case.log(),
        &case.config,
    );
    let window = open_window(cx).await;
    let session = case.fixture.start(cx);
    let editor = session.open(cx, window, &case.path, UNUSED);
    let opened = Opened {
        fixture: case.fixture,
        session,
        window,
        editor,
    };

    assert_eq!(opened.organize(cx), None);
    assert_eq!(
        opened.notices(),
        ["言語サーバーを準備しています。終わってから、もう一度行ってください。"]
    );
    std::fs::remove_file(hold).unwrap();
}

const OUTDATED: &str = "編集する前の cargo check による修正しかないため、使えません。保存した後の cargo check が終わってから、もう一度行ってください。";

const RUSTC_FIX: &str = "remove the unused import";

const OWN_FIX: &str = "own fix";

/// 保存した後に届き直す警告の文。届いたことを見分けられるように変える。
const CHECKED_AGAIN: &str = "unused import: `BTreeMap` (checked again)";

impl RustCase {
    /// rustc の修正（`changes`）と、rust-analyzer 自身の修正（`documentChanges`）を答える。
    fn with_both_fixes() -> Self {
        let mut case = Self::new();
        let rustc = case.config["results"][ASK][0].clone();
        let own = json!({
            "title": OWN_FIX,
            "kind": "quickfix",
            "edit": {"documentChanges": [{
                "textDocument": {
                    "uri": uri::from_path(&case.path).unwrap().as_str(),
                    "version": null
                },
                "edits": [{
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 0}
                    },
                    "newText": "// own\n"
                }]
            }]}
        });
        case.config["results"][ASK] = json!([rustc, own]);
        case
    }

    /// 1 回目の `didSave` を受けたら、`messages` を順に送る。
    fn on_save(mut self, messages: &Value) -> Self {
        self.config["send"]["textDocument/didSave"] = json!([messages]);
        self
    }
}

/// `cargo check` の始まりと、その結果。
fn cargo_check() -> Value {
    json!([
        begin("rust-analyzer/flycheck/0", "cargo check"),
        publish(&[warning("unused_imports", CHECKED_AGAIN)])
    ])
}

impl Opened {
    /// `range`（バイト）を `text` に置き換える。
    fn replace(&self, cx: &mut TestAppContext, range: std::ops::Range<usize>, text: &str) {
        cx.update_window(self.window, |_, window, cx| {
            self.editor.update(cx, |editor, cx| {
                editor.set_selected_range(range, cx);
                editor.replace(text.to_owned(), window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn offered(&self, cx: &mut TestAppContext) -> Vec<String> {
        let actions = self.list(cx, 0..0);
        actions.into_iter().map(|action| action.title).collect()
    }

    /// ディスクは別に読むので、候補が揃うまで尋ね直す。
    fn wait_for_both_fixes(&self, cx: &mut TestAppContext) {
        wait_until(cx, |cx| self.offered(cx) == [RUSTC_FIX, OWN_FIX]);
    }

    fn wait_for_the_new_diagnostics(&self, cx: &mut TestAppContext) {
        wait_until(cx, |cx| {
            diagnostics(cx, &self.editor)
                .iter()
                .any(|(_, message)| message == CHECKED_AGAIN)
        });
    }
}

#[gpui_kit::test]
async fn rustc_fixes_are_dropped_once_the_text_differs_from_what_cargo_checked(
    cx: &mut TestAppContext,
) {
    let (opened, _) = RustCase::with_both_fixes().open(cx).await;
    assert_eq!(opened.offered(cx), [RUSTC_FIX, OWN_FIX]);

    opened.replace(cx, 0..0, "\n");

    assert_eq!(opened.offered(cx), [OWN_FIX]);
    // ほかの候補が残るので、知らせない。
    assert_eq!(opened.notices(), [] as [String; 0]);
}

#[gpui_kit::test]
async fn having_only_outdated_rustc_fixes_is_told(cx: &mut TestAppContext) {
    let mut case = RustCase::with_both_fixes();
    case.config["results"][ASK].as_array_mut().unwrap().pop();
    let (opened, _) = case.open(cx).await;

    opened.replace(cx, 0..0, "\n");

    assert_eq!(opened.offered(cx), [] as [String; 0]);
    assert_eq!(opened.notices(), [OUTDATED]);
}

#[gpui_kit::test]
async fn rustc_fixes_return_after_cargo_check_reads_the_saved_file(cx: &mut TestAppContext) {
    let case = RustCase::with_both_fixes().on_save(&cargo_check());
    let path = case.path.clone();
    let (opened, _) = case.open(cx).await;
    opened.replace(cx, 0..0, "\n");
    assert_eq!(opened.offered(cx), [OWN_FIX]);

    std::fs::write(&path, format!("\n{UNUSED}")).unwrap();
    opened.session.saved(cx, &opened.editor);

    opened.wait_for_both_fixes(cx);
}

#[gpui_kit::test]
async fn cargo_check_describes_the_file_as_saved_when_it_began(cx: &mut TestAppContext) {
    let case = RustCase::with_both_fixes().on_save(&cargo_check());
    let path = case.path.clone();
    let (opened, _) = case.open(cx).await;
    // 保存した後、知らせる前に、さらに編集している。
    opened.replace(cx, 0..0, "\n");
    std::fs::write(&path, format!("\n{UNUSED}")).unwrap();
    opened.replace(cx, 0..0, "\n");

    opened.session.saved(cx, &opened.editor);
    opened.wait_for_the_new_diagnostics(cx);

    assert_eq!(opened.offered(cx), [OWN_FIX]);
    // 調べた中身に戻せば使える。
    opened.replace(cx, 0..1, "");
    opened.wait_for_both_fixes(cx);
}

#[gpui_kit::test]
async fn cargo_check_without_a_result_keeps_what_was_checked_before(cx: &mut TestAppContext) {
    // 始まりの後の知らせで、始まりが届いたことを待つ。
    let case = RustCase::with_both_fixes().on_save(&json!([
        begin("rust-analyzer/flycheck/0", "cargo check"),
        {"method": "window/showMessage", "params": {"type": 1, "message": "began"}}
    ]));
    let path = case.path.clone();
    let (opened, _) = case.open(cx).await;
    opened.replace(cx, 0..0, "\n");
    std::fs::write(&path, format!("\n{UNUSED}")).unwrap();

    opened.session.saved(cx, &opened.editor);
    wait_until(cx, |_| {
        opened.notices().iter().any(|text| text.contains("began"))
    });

    assert_eq!(opened.offered(cx), [OWN_FIX]);
    // 前に調べた中身に戻せば使える。
    opened.replace(cx, 0..1, "");
    assert_eq!(opened.offered(cx), [RUSTC_FIX, OWN_FIX]);
}

#[gpui_kit::test]
async fn reopening_a_file_does_not_make_old_rustc_fixes_usable(cx: &mut TestAppContext) {
    let case = RustCase::with_both_fixes();
    let path = case.path.clone();
    let (mut opened, _) = case.open(cx).await;
    let changed = format!("\n{UNUSED}");
    opened.replace(cx, 0..0, "\n");
    std::fs::write(&path, &changed).unwrap();

    cx.update(|cx| {
        opened
            .session
            .servers
            .update(cx, |servers, cx| servers.close_document(&opened.editor, cx));
    });
    opened.editor = opened.session.open(cx, opened.window, &path, &changed);
    opened.wait_ready(cx);
    wait_until(cx, |cx| !diagnostics(cx, &opened.editor).is_empty());

    assert_eq!(opened.offered(cx), [OWN_FIX]);
    // 閉じる前に調べた中身は、覚えている。
    opened.replace(cx, 0..1, "");
    assert_eq!(opened.offered(cx), [RUSTC_FIX, OWN_FIX]);
}

#[gpui_kit::test]
async fn edits_of_other_servers_are_offered_after_editing(cx: &mut TestAppContext) {
    let path = Fixture::empty().root;
    let fix = json!([{"title": "fix", "kind": "quickfix", "edit": edit(&path, "x")}]);
    let opened = Opened::php(cx, &answering(&fix), "<?php\n").await;

    opened.insert(cx, "\n");

    assert_eq!(titles(&opened.list(cx, 0..0)), ["fix"]);
    assert_eq!(opened.notices(), [] as [String; 0]);
}

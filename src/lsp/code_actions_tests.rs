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
use super::multi_server_tests::{Fixture, Seen, Session, diagnostics};
use super::tests::{logged, open_window, wait_until};
use super::{LanguageServers, LanguageServersEvent, OfferedAction, uri};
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

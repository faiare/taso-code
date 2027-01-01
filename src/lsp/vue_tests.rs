//! 偽のサーバーを通す、Vue のファイルを 2 つのサーバー（Vue の言語サーバーと、プラグインを入れた
//! vtsls）で扱う流れのテスト。
//!
//! どちらのサーバーも Node.js で動くので、`PATH` の代わりのディレクトリに偽の `node`（渡された
//! スクリプトを実行するだけ）を置き、インストール先のスクリプトの場所に偽のサーバーを置く。

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Task, TestAppContext};
use lsp_types::{
    CompletionContext, CompletionResponse, CompletionTextEdit, CompletionTriggerKind,
    FormattingOptions,
};
use serde_json::{Value, json};

use super::multi_server_tests::{Fixture, OPEN, Seen, Session, arguments_file, opened, script};
use super::tests::{OnlyServers, Project, hold, logged, open_window, project, wait_until};
use super::{LanguageServers, Move, Package, ServerKind, uri};
use crate::file_ops::run_all;

const EXECUTE: &str = "workspace/executeCommand";
const RENAME: &str = "textDocument/rename";
const REFERENCES: &str = "textDocument/references";
const COMPLETION: &str = "textDocument/completion";
const FORMATTING: &str = "textDocument/formatting";
const CHANGE: &str = "textDocument/didChange";
const ANSWER: &str = "tsserver/response";

const VUE_SCRIPT: &str = "node_modules/@vue/language-server/bin/vue-language-server.js";
const VTSLS_SCRIPT: &str = "node_modules/@vtsls/language-server/bin/vtsls.js";

const COMPONENT: &str = "<script setup lang=\"ts\">\nconst count = 1;\n</script>\n\
    <template>\n  <p class=\"box\">{{ count }}</p>\n</template>\n\
    <style>\n.box { color: red }\n</style>\n";

/// 2 つのサーバーを置いたプロジェクト。
struct VueProject {
    fixture: Fixture,
    /// プロジェクトを `project` で作ったときの、消えないよう持っておくものと TypeScript 7 の
    /// `tsc` のログ。
    native: Option<Project>,
    vue_log: PathBuf,
    vtsls_log: PathBuf,
}

/// 実行できるファイルを置く。
fn write_program(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Node.js で動くサーバーを起動できるようにする。
fn add_node(fixture: &Fixture) {
    write_program(&fixture.bin.join("node"), "#!/bin/sh\nexec \"$@\"\n");
}

pub(super) fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// 使う能力をすべて宣言する設定。
fn capabilities() -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "completionProvider": {},
        "renameProvider": true,
        "referencesProvider": true,
        "documentFormattingProvider": true,
        "workspaceSymbolProvider": true
    })
}

/// [`capabilities`] を宣言して、何を尋ねられても空の答えを返すサーバー。
pub(super) fn server() -> Value {
    json!({
        "capabilities": capabilities(),
        "results": {
            RENAME: {"changes": {}},
            REFERENCES: [],
            COMPLETION: [],
            FORMATTING: [],
            "textDocument/definition": null,
            "workspace/symbol": []
        }
    })
}

/// [`server`] の `method` への答えを `result` にする。
pub(super) fn answering(method: &str, result: Value) -> Value {
    let mut config = server();
    config["results"][method] = result;
    config
}

/// [`server`] が、ファイルを開いたと知らされたら `messages` を送る。
fn sending(messages: &Value) -> Value {
    let mut config = server();
    config["send"] = json!({ OPEN: [messages] });
    config
}

/// Vue のサーバーが tsserver に尋ねる知らせ。
fn tsserver_request(id: u32, command: &str) -> Value {
    json!({
        "method": "tsserver/request",
        "params": [[id, command, {"file": "a.vue"}]]
    })
}

/// 偽の `node` と、偽の 2 つのサーバーを `fixture` に置く。返すのは Vue のサーバーと vtsls のログ。
pub(super) fn install_vue_servers(
    fixture: &Fixture,
    vue_config: &Value,
    vtsls_config: &Value,
) -> (PathBuf, PathBuf) {
    add_node(fixture);
    let installed =
        |file: &str| fixture.installed_file(Package::VueServers, "vue-language-server", file);
    let vue = fixture.root.join("vue.log");
    let vtsls = fixture.root.join("vtsls.log");
    script(&installed(VUE_SCRIPT), &vue, vue_config);
    script(&installed(VTSLS_SCRIPT), &vtsls, vtsls_config);
    (vue, vtsls)
}

impl VueProject {
    fn install(
        fixture: Fixture,
        native: Option<Project>,
        vue_config: &Value,
        vtsls_config: &Value,
    ) -> Self {
        let (vue, vtsls) = install_vue_servers(&fixture, vue_config, vtsls_config);
        Self {
            fixture,
            native,
            vue_log: vue,
            vtsls_log: vtsls,
        }
    }

    /// TypeScript の入っていないプロジェクト。
    fn new(vue_config: &Value, vtsls_config: &Value) -> Self {
        Self::install(Fixture::empty(), None, vue_config, vtsls_config)
    }

    /// TypeScript 6 以前の入った、`vue` に依存するプロジェクト。
    fn legacy(vue_config: &Value, vtsls_config: &Value) -> Self {
        let vue = Self::new(vue_config, vtsls_config);
        let root = &vue.fixture.root;
        write(
            &root.join("package.json"),
            r#"{"dependencies":{"vue":"^3.5.0"}}"#,
        );
        write(
            &root.join("node_modules/typescript/package.json"),
            r#"{"name":"typescript","version":"5.9.3"}"#,
        );
        vue
    }

    /// TypeScript 7 の入った、`vue` に依存するプロジェクト。`tsc` は `tsc_config` でふるまう。
    fn native(vue_config: &Value, vtsls_config: &Value, tsc_config: &Value) -> Self {
        let project = project("7.1.2");
        project.configure(tsc_config);
        write(
            &project.root.join("package.json"),
            r#"{"dependencies":{"vue":"^3.5.0"}}"#,
        );
        let mut fixture = Fixture::empty();
        fixture.root.clone_from(&project.root);
        Self::install(fixture, Some(project), vue_config, vtsls_config)
    }

    fn tsc_log(&self) -> &Path {
        &self.native.as_ref().unwrap().log
    }

    fn path(&self, name: &str) -> PathBuf {
        self.fixture.root.join(name)
    }
}

/// `log` のサーバーが受け取った `method` の `params`。
fn params(log: &Path, method: &str) -> Vec<Value> {
    logged(log, method)
        .into_iter()
        .map(|message| message["params"].clone())
        .collect()
}

/// 答えが届くまで待つ。`await` すると、サーバーが答える前に時計だけが進んで打ち切られる。
pub(super) fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    wait_until(cx, |_| task.is_ready());
    cx.foreground_executor().block_on(task)
}

fn put_cursor(cx: &mut TestAppContext, editor: &Entity<EditorState>, offset: usize) {
    cx.update(|cx| {
        editor.update(cx, |state, cx| state.set_selected_range(offset..offset, cx));
    });
}

/// クラス名のサーバーを使わず、Vue と TypeScript のものだけにする。
fn only_vue(cx: &mut TestAppContext) {
    let only = OnlyServers(&[
        ServerKind::Vue,
        ServerKind::VueTypeScript,
        ServerKind::TypeScript,
    ]);
    cx.update(|cx| cx.set_global(only));
}

/// `text` の中の `name` の 2 文字目の位置。
fn inside(text: &str, name: &str) -> usize {
    text.find(name).unwrap() + 1
}

#[gpui_kit::test]
async fn a_vue_file_is_shown_to_the_vue_server_and_to_vtsls(cx: &mut TestAppContext) {
    only_vue(cx);
    let vue = VueProject::new(&server(), &server());
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    session.open(cx, window, &vue.path("a.vue"), COMPONENT);
    wait_until(cx, |_| {
        !opened(&vue.vue_log).is_empty() && !opened(&vue.vtsls_log).is_empty()
    });

    for log in [&vue.vue_log, &vue.vtsls_log] {
        assert_eq!(opened(log), ["a.vue"]);
        assert_eq!(params(log, OPEN)[0]["textDocument"]["languageId"], "vue");
        assert_eq!(
            fs::read_to_string(arguments_file(log)).unwrap(),
            "--stdio\n"
        );
    }
    assert!(session.uses(cx, ServerKind::Vue));
    assert!(session.uses(cx, ServerKind::VueTypeScript));
    assert!(!session.uses(cx, ServerKind::TypeScript));
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

#[gpui_kit::test]
async fn the_download_of_the_two_vue_servers_is_asked_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    add_node(&fixture);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("a.vue"), COMPONENT);
    wait_until(cx, |_| !session.events.borrow().is_empty());
    session.open(cx, window, &fixture.root.join("b.vue"), COMPONENT);
    cx.run_until_parked();

    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![
            Package::VueServers,
            Package::HtmlClassTasoLsp
        ])]
    );
}

/// `fixture` の `name` を開き、出た知らせを返す。知らせはまとめて出るので、最初の 1 件を
/// 待てば、重ねて出たものも揃っている。
async fn notices_on_opening(cx: &mut TestAppContext, fixture: &Fixture, name: &str) -> Vec<Seen> {
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join(name), COMPONENT);
    wait_until(cx, |_| !session.events.borrow().is_empty());
    cx.run_until_parked();
    session.events.borrow().clone()
}

/// `seen` が、`name` を使えないという、`reason` の知らせ 1 件だけか。
fn assert_one_notice(seen: &[Seen], name: &str, reason: &str) {
    let [Seen::Notice(text)] = seen else {
        panic!("知らせが 1 件でない: {seen:?}");
    };
    assert!(
        text.starts_with(&format!("{name} を使えません: ")),
        "{text}"
    );
    assert!(text.contains(reason), "{text}");
}

#[gpui_kit::test]
async fn a_missing_nodejs_is_reported_once_for_a_component(cx: &mut TestAppContext) {
    only_vue(cx);
    let fixture = Fixture::empty();
    let seen = notices_on_opening(cx, &fixture, "a.vue").await;
    assert_one_notice(&seen, "Vue", "Node.js が見つかりません");
}

#[gpui_kit::test]
async fn a_missing_nodejs_is_reported_for_typescript_of_a_legacy_vue_project(
    cx: &mut TestAppContext,
) {
    only_vue(cx);
    let fixture = Fixture::empty();
    write(
        &fixture.root.join("package.json"),
        r#"{"dependencies":{"vue":"^3.5.0"}}"#,
    );
    write(
        &fixture.root.join("node_modules/typescript/package.json"),
        r#"{"name":"typescript","version":"5.9.3"}"#,
    );
    let seen = notices_on_opening(cx, &fixture, "main.ts").await;
    assert_one_notice(&seen, "vtsls", "Node.js が見つかりません");
}

#[gpui_kit::test]
async fn a_failed_download_of_the_vue_servers_is_reported_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    add_node(&fixture);
    write_program(&fixture.bin.join("npm"), "#!/bin/sh\nexit 1\n");
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("a.vue"), COMPONENT);
    wait_until(cx, |_| !session.events.borrow().is_empty());
    session.events.borrow_mut().clear();

    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.download(Package::VueServers, cx));
    });
    wait_until(cx, |_| !session.events.borrow().is_empty());
    cx.run_until_parked();

    assert_one_notice(&session.events.borrow(), "Vue", "ダウンロードできません");
}

/// Vue のサーバーが `messages` を送る `.vue` を開き、`count` 件の `tsserver/response` を待って返す。
async fn relayed(
    cx: &mut TestAppContext,
    messages: Value,
    vtsls_config: &Value,
    count: usize,
) -> (VueProject, Vec<Value>) {
    let vue = VueProject::new(&sending(&messages), vtsls_config);
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    session.open(cx, window, &vue.path("a.vue"), COMPONENT);
    wait_until(cx, |_| logged(&vue.vue_log, ANSWER).len() >= count);
    let answers = params(&vue.vue_log, ANSWER);
    (vue, answers)
}

#[gpui_kit::test]
async fn a_question_of_the_vue_server_is_passed_to_vtsls_and_the_body_comes_back(
    cx: &mut TestAppContext,
) {
    let body = json!({"configFileName": "tsconfig.json"});
    let (vue, answers) = relayed(
        cx,
        json!([tsserver_request(7, "_vue:projectInfo")]),
        &answering(EXECUTE, json!({"success": true, "body": body})),
        1,
    )
    .await;

    assert_eq!(answers, [json!([[7, body]])]);
    let asked = params(&vue.vtsls_log, EXECUTE);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["command"], "typescript.tsserverRequest");
    assert_eq!(
        asked[0]["arguments"],
        json!(["_vue:projectInfo", {"file": "a.vue"}])
    );
}

/// vtsls が `vtsls_config` でふるまうとき、尋ねたことに `null` が返る。
async fn check_answered_with_null(cx: &mut TestAppContext, vtsls_config: Value) {
    let (_vue, answers) = relayed(
        cx,
        json!([tsserver_request(3, "_vue:projectInfo")]),
        &vtsls_config,
        1,
    )
    .await;
    assert_eq!(answers, [json!([[3, null]])]);
}

#[gpui_kit::test]
async fn an_error_of_vtsls_is_answered_with_null(cx: &mut TestAppContext) {
    let error = json!({"error": {"code": -32603, "message": "broken"}});
    check_answered_with_null(cx, answering(EXECUTE, error)).await;
}

#[gpui_kit::test]
async fn an_answer_without_a_body_is_answered_with_null(cx: &mut TestAppContext) {
    check_answered_with_null(cx, answering(EXECUTE, json!({"success": false}))).await;
}

#[gpui_kit::test]
async fn a_null_answer_of_vtsls_is_answered_with_null(cx: &mut TestAppContext) {
    check_answered_with_null(cx, answering(EXECUTE, Value::Null)).await;
}

#[gpui_kit::test]
async fn vtsls_exiting_while_asked_is_answered_with_null(cx: &mut TestAppContext) {
    let mut config = server();
    config["exitOn"] = EXECUTE.into();
    check_answered_with_null(cx, config).await;
}

#[gpui_kit::test]
async fn a_vtsls_that_cannot_start_is_answered_with_null(cx: &mut TestAppContext) {
    let mut config = server();
    config["exitOn"] = "initialize".into();
    check_answered_with_null(cx, config).await;
}

#[gpui_kit::test]
async fn a_command_not_of_the_vue_plugin_is_not_passed_to_vtsls(cx: &mut TestAppContext) {
    let (vue, answers) = relayed(
        cx,
        json!([tsserver_request(5, "geterr")]),
        &answering(EXECUTE, json!({"body": "leaked"})),
        1,
    )
    .await;

    assert_eq!(answers, [json!([[5, null]])]);
    assert_eq!(logged(&vue.vtsls_log, EXECUTE), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn a_question_waits_until_vtsls_is_ready(cx: &mut TestAppContext) {
    // 2 件目は取り次がないのですぐ答える。1 件目がすぐ `null` を返されていれば、先に届く。
    let vue = VueProject::new(
        &sending(&json!([
            tsserver_request(1, "_vue:projectInfo"),
            tsserver_request(2, "geterr")
        ])),
        &answering(EXECUTE, json!({"body": "ready"})),
    );
    let held = hold(&vue.vtsls_log);
    fs::write(&held, "").unwrap();
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    session.open(cx, window, &vue.path("a.vue"), COMPONENT);
    wait_until(cx, |_| !logged(&vue.vue_log, ANSWER).is_empty());
    assert_eq!(params(&vue.vue_log, ANSWER), [json!([[2, null]])]);

    fs::remove_file(held).unwrap();
    wait_until(cx, |_| logged(&vue.vue_log, ANSWER).len() == 2);

    assert_eq!(params(&vue.vue_log, ANSWER)[1], json!([[1, "ready"]]));
}

#[gpui_kit::test]
async fn a_tsserver_request_of_another_server_is_ignored(cx: &mut TestAppContext) {
    let mut tsc = sending(&json!([
        tsserver_request(9, "geterr"),
        {"id": "after", "method": "workspace/diagnostic/refresh"}
    ]));
    tsc["results"][EXECUTE] = json!({"body": "x"});
    let vue = VueProject::native(&server(), &server(), &tsc);
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    let component = session.open(cx, window, &vue.path("a.vue"), COMPONENT);
    wait_until(cx, |_| !opened(&vue.vue_log).is_empty());
    session.open(cx, window, &vue.path("src/main.ts"), "let a = 1;\n");
    wait_until(cx, |_| !logged(vue.tsc_log(), "$response").is_empty());
    // 後から送るものが届くまでには、取り次いだ答えも届いている。
    cx.update_window(window, |_, window, cx| {
        component.update(cx, |editor, cx| editor.insert(" ", window, cx));
    })
    .unwrap();
    wait_until(cx, |_| !logged(&vue.vue_log, CHANGE).is_empty());

    assert_eq!(logged(&vue.vue_log, ANSWER), Vec::<Value>::new());
    assert_eq!(logged(vue.tsc_log(), ANSWER), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn typescript_of_a_legacy_vue_project_shares_vtsls_with_the_components(
    cx: &mut TestAppContext,
) {
    only_vue(cx);
    let vue = VueProject::legacy(&server(), &server());
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    session.open(cx, window, &vue.path("src/main.ts"), "let a = 1;\n");
    wait_until(cx, |_| !opened(&vue.vtsls_log).is_empty());
    assert!(!session.uses(cx, ServerKind::Vue));
    assert!(!session.uses(cx, ServerKind::TypeScript));

    session.open(cx, window, &vue.path("src/a.vue"), COMPONENT);
    wait_until(cx, |_| {
        opened(&vue.vtsls_log).len() == 2 && !opened(&vue.vue_log).is_empty()
    });

    assert_eq!(opened(&vue.vtsls_log), ["main.ts", "a.vue"]);
    assert_eq!(opened(&vue.vue_log), ["a.vue"]);
    assert_eq!(logged(&vue.vtsls_log, "initialize").len(), 1);
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

#[gpui_kit::test]
async fn typescript_7_of_a_vue_project_stays_with_tsc(cx: &mut TestAppContext) {
    let vue = VueProject::native(&server(), &server(), &server());
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    session.open(cx, window, &vue.path("src/main.ts"), "let a = 1;\n");
    wait_until(cx, |_| !opened(vue.tsc_log()).is_empty());

    assert!(session.uses(cx, ServerKind::TypeScript));
    assert!(!session.uses(cx, ServerKind::VueTypeScript));
    assert!(!session.uses(cx, ServerKind::Vue));
}

pub(super) fn format(
    cx: &mut TestAppContext,
    session: &Session,
    editor: &Entity<EditorState>,
) -> Option<Task<anyhow::Result<Option<String>>>> {
    let options = FormattingOptions {
        tab_size: 2,
        insert_spaces: true,
        ..Default::default()
    };
    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.format(editor, None, options, cx))
    })
}

#[gpui_kit::test]
async fn components_are_formatted_by_the_vue_server_only(cx: &mut TestAppContext) {
    let vue = VueProject::legacy(&server(), &server());
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    let component = session.open(cx, window, &vue.path("a.vue"), COMPONENT);
    let typescript = session.open(cx, window, &vue.path("main.ts"), "let a = 1;\n");
    wait_until(cx, |_| {
        !opened(&vue.vue_log).is_empty() && opened(&vue.vtsls_log).len() == 2
    });

    let task = format(cx, &session, &component).expect("整形できる");
    finish(cx, task).unwrap();
    assert_eq!(logged(&vue.vue_log, FORMATTING).len(), 1);
    assert_eq!(logged(&vue.vtsls_log, FORMATTING), Vec::<Value>::new());

    // Vue のプロジェクトの TypeScript は、vtsls が整形する。
    let task = format(cx, &session, &typescript).expect("整形できる");
    finish(cx, task).unwrap();
    assert_eq!(logged(&vue.vtsls_log, FORMATTING).len(), 1);
    assert_eq!(logged(&vue.vue_log, FORMATTING).len(), 1);
}

#[gpui_kit::test]
async fn a_component_is_not_formatted_when_only_vtsls_says_it_can(cx: &mut TestAppContext) {
    let mut unable = server();
    unable["capabilities"]["documentFormattingProvider"] = false.into();
    let vue = VueProject::new(&unable, &server());
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    let component = session.open(cx, window, &vue.path("a.vue"), COMPONENT);
    wait_until(cx, |_| {
        !opened(&vue.vue_log).is_empty() && !opened(&vue.vtsls_log).is_empty()
    });

    assert!(format(cx, &session, &component).is_none());
}

/// `.vue` を開いた、両方のサーバーが動いているプロジェクト。
async fn component(
    cx: &mut TestAppContext,
    vue_config: &Value,
    vtsls_config: &Value,
) -> (VueProject, AnyWindowHandle, Session, Entity<EditorState>) {
    let vue = VueProject::new(vue_config, vtsls_config);
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    let editor = session.open(cx, window, &vue.path("a.vue"), COMPONENT);
    wait_until(cx, |_| {
        !opened(&vue.vue_log).is_empty() && !opened(&vue.vtsls_log).is_empty()
    });
    (vue, window, session, editor)
}

/// `offset` の名前を `total` に変える編集を尋ねる。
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

#[gpui_kit::test]
async fn names_in_the_script_and_the_template_are_renamed_by_vtsls(cx: &mut TestAppContext) {
    let (vue, _, session, editor) = component(cx, &server(), &server()).await;

    rename_at(cx, &session, &editor, inside(COMPONENT, "count = 1"));
    rename_at(cx, &session, &editor, inside(COMPONENT, "count }}"));

    let asked = params(&vue.vtsls_log, RENAME);
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|params| params["newName"] == "total"));
    assert_eq!(logged(&vue.vue_log, RENAME), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn a_class_in_the_style_block_is_renamed_by_the_vue_server_with_its_mark(
    cx: &mut TestAppContext,
) {
    let (vue, _, session, editor) = component(cx, &server(), &server()).await;
    let offset = inside(COMPONENT, "box {");

    put_cursor(cx, &editor, offset);
    let name = cx.update(|cx| {
        let symbol = session.servers.read(cx).symbol_at_cursor(&editor, cx);
        symbol.expect("名前がある").name
    });
    assert_eq!(name, ".box");
    rename_at(cx, &session, &editor, offset);

    let asked = params(&vue.vue_log, RENAME);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["newName"], ".total");
    assert_eq!(logged(&vue.vtsls_log, RENAME), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn usages_in_the_style_block_come_from_the_vue_server(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let used = dir.path().join("a.vue");
    let found = json!([{
        "uri": uri::from_path(&used).unwrap().as_str(),
        "range": {
            "start": {"line": 7, "character": 0},
            "end": {"line": 7, "character": 4}
        }
    }]);
    let (vue, _, session, editor) = component(cx, &answering(REFERENCES, found), &server()).await;
    put_cursor(cx, &editor, inside(COMPONENT, "box {"));

    let task = cx.update(|cx| {
        let symbol = session
            .servers
            .read(cx)
            .symbol_to_find(&editor, cx)
            .unwrap()
            .expect("名前がある");
        assert_eq!(symbol.kind, ServerKind::Vue);
        assert_eq!(symbol.name, ".box");
        session
            .servers
            .update(cx, |_, cx| LanguageServers::find_references(symbol, cx))
    });
    let references = finish(cx, task).unwrap();

    assert_eq!(references.len(), 1);
    assert_eq!(references[0].path, used);
    assert_eq!(logged(&vue.vue_log, REFERENCES).len(), 1);
}

/// `offset` で補完したときに、候補 `run` が入れる文字。
pub(super) fn completed(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    offset: usize,
) -> String {
    put_cursor(cx, editor, offset);
    let task = cx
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
    let Ok(CompletionResponse::Array(items)) = finish(cx, task) else {
        panic!("補完の候補がない");
    };
    let item = items
        .into_iter()
        .find(|item| item.label == "run")
        .expect("`run` がある");
    let inserted = match item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => edit.new_text,
        Some(CompletionTextEdit::InsertAndReplace(edit)) => edit.new_text,
        None => item.insert_text.unwrap_or(item.label),
    };
    // カーソルより後ろに入る分は、別の編集に分かれる。
    let after = item.additional_text_edits.into_iter().flatten();
    after.fold(inserted, |inserted, edit| inserted + &edit.new_text)
}

#[gpui_kit::test]
async fn functions_get_parentheses_in_the_script_block_only(cx: &mut TestAppContext) {
    const TEXT: &str = "<script setup lang=\"ts\">\n\n</script>\n\
        <template>\n  <p>{{  }}</p>\n</template>\n<style>\n\n</style>\n";
    let function = json!([{"label": "run", "kind": 3}]);
    let vue = VueProject::new(&server(), &answering(COMPLETION, function));
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    let editor = session.open(cx, window, &vue.path("a.vue"), TEXT);
    wait_until(cx, |_| {
        !opened(&vue.vue_log).is_empty() && !opened(&vue.vtsls_log).is_empty()
    });

    let script = TEXT.find("\n</script>").unwrap();
    assert!(completed(cx, window, &editor, script).ends_with("run()"));
    let template = TEXT.find("{{ ").unwrap() + 3;
    assert!(completed(cx, window, &editor, template).ends_with("run"));
    let style = TEXT.find("\n</style>").unwrap();
    assert!(completed(cx, window, &editor, style).ends_with("run"));
}

pub(super) fn plan(cx: &mut TestAppContext, session: &Session, moves: &[(&Path, &Path)]) {
    let moves: Vec<Move> = moves
        .iter()
        .map(|(from, to)| Move {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
        })
        .collect();
    let task = cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.plan_move(moves, cx))
    });
    let plan = finish(cx, task);
    assert_eq!(plan.warnings, Vec::<String>::new());
}

/// vtsls の役。移すときの問い合わせには、直すところがないと答える。
fn no_imports() -> Value {
    answering(EXECUTE, json!({"body": []}))
}

/// `log` のサーバーが `getEditsForFileRename` で尋ねられた、移すものの元の場所。
fn asked_to_move(log: &Path) -> Vec<String> {
    params(log, EXECUTE)
        .iter()
        .map(|params| {
            assert_eq!(params["command"], "typescript.tsserverRequest");
            assert_eq!(params["arguments"][0], "getEditsForFileRename");
            let from = params["arguments"][1]["oldFilePath"].as_str().unwrap();
            from.rsplit('/').next().unwrap().to_owned()
        })
        .collect()
}

#[gpui_kit::test]
fn moving_a_component_asks_vtsls_and_not_tsc(cx: &mut TestAppContext) {
    let vue = VueProject::native(&server(), &no_imports(), &no_imports());
    let (from, to) = (vue.path("src/a.vue"), vue.path("src/b.vue"));
    write(&from, COMPONENT);
    let session = vue.fixture.start(cx);

    plan(cx, &session, &[(&from, &to)]);

    assert_eq!(asked_to_move(&vue.vtsls_log), ["a.vue"]);
    assert_eq!(logged(vue.tsc_log(), "initialize"), Vec::<Value>::new());
}

#[gpui_kit::test]
fn a_directory_of_components_and_typescript_is_asked_to_vtsls_once(cx: &mut TestAppContext) {
    let vue = VueProject::native(&server(), &no_imports(), &no_imports());
    let (from, to) = (vue.path("src/parts"), vue.path("src/widgets"));
    write(&from.join("a.vue"), COMPONENT);
    write(&from.join("b.ts"), "export {};\n");
    let session = vue.fixture.start(cx);

    plan(cx, &session, &[(&from, &to)]);

    assert_eq!(asked_to_move(&vue.vtsls_log), ["parts"]);
    assert_eq!(logged(vue.tsc_log(), "initialize"), Vec::<Value>::new());
}

#[gpui_kit::test]
fn files_moved_with_a_component_are_all_asked_to_vtsls_and_keep_their_imports(
    cx: &mut TestAppContext,
) {
    let mut vtsls = server();
    let vue = VueProject::native(&server(), &vtsls, &no_imports());
    let (a, b) = (vue.path("src/a.vue"), vue.path("src/b.ts"));
    let (new_a, new_b) = (vue.path("lib/a.vue"), vue.path("lib/b.ts"));
    let text = "<script setup lang=\"ts\">\nimport \"./b\";\n</script>\n";
    write(&a, text);
    write(&b, "export {};\n");
    fs::create_dir(vue.path("lib")).unwrap();
    // 移すものごとの答え。a だけを移すと移る前の b を、b だけを移すと移る前の a から見た
    // 移った後の b を指す。
    let answer = |import: &str| {
        json!({"body": [{"fileName": a, "textChanges": [{
            "start": {"line": 2, "offset": 9},
            "end": {"line": 2, "offset": 12},
            "newText": import
        }]}]})
    };
    vtsls["answers"][EXECUTE] = json!([answer("../src/b"), answer("../lib/b")]);
    script(
        &vue.fixture
            .installed_file(Package::VueServers, "vue-language-server", VTSLS_SCRIPT),
        &vue.vtsls_log,
        &vtsls,
    );
    let session = vue.fixture.start(cx);
    let moves = vec![
        Move {
            from: a.clone(),
            to: new_a.clone(),
        },
        Move { from: b, to: new_b },
    ];

    let task = cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.plan_move(moves, cx))
    });
    let planned = finish(cx, task);

    assert_eq!(planned.warnings, Vec::<String>::new());
    assert_eq!(asked_to_move(&vue.vtsls_log), ["a.vue", "b.ts"]);
    assert_eq!(logged(vue.tsc_log(), "initialize"), Vec::<Value>::new());
    let (_, failed) = run_all(planned.edit.into_operations().unwrap());
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(fs::read_to_string(new_a).unwrap(), text);
}

#[gpui_kit::test]
async fn moving_typescript_of_a_typescript_7_vue_project_asks_the_running_vtsls(
    cx: &mut TestAppContext,
) {
    let vue = VueProject::native(&server(), &no_imports(), &no_imports());
    let (from, to) = (vue.path("src/b.ts"), vue.path("src/c.ts"));
    write(&from, "export {};\n");
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    session.open(cx, window, &vue.path("src/a.vue"), COMPONENT);
    wait_until(cx, |_| !opened(&vue.vtsls_log).is_empty());

    plan(cx, &session, &[(&from, &to)]);

    assert_eq!(asked_to_move(&vue.vtsls_log), ["b.ts"]);
    assert_eq!(logged(vue.tsc_log(), "initialize"), Vec::<Value>::new());
}

#[gpui_kit::test]
fn moving_typescript_of_a_typescript_7_vue_project_asks_tsc_without_vtsls(cx: &mut TestAppContext) {
    let vue = VueProject::native(&server(), &no_imports(), &no_imports());
    let (from, to) = (vue.path("src/b.ts"), vue.path("src/c.ts"));
    write(&from, "export {};\n");
    let session = vue.fixture.start(cx);

    plan(cx, &session, &[(&from, &to)]);

    assert_eq!(asked_to_move(vue.tsc_log()), ["b.ts"]);
    assert_eq!(logged(&vue.vtsls_log, "initialize"), Vec::<Value>::new());
}

#[gpui_kit::test]
fn moving_typescript_of_a_legacy_vue_project_asks_vtsls_of_vue(cx: &mut TestAppContext) {
    let vue = VueProject::legacy(&server(), &no_imports());
    let (from, to) = (vue.path("src/b.ts"), vue.path("src/c.ts"));
    write(&from, "export {};\n");
    let session = vue.fixture.start(cx);

    plan(cx, &session, &[(&from, &to)]);

    assert_eq!(asked_to_move(&vue.vtsls_log), ["b.ts"]);
}

#[gpui_kit::test]
async fn the_same_symbol_answered_by_tsc_and_vtsls_is_listed_once(cx: &mut TestAppContext) {
    let vue = VueProject::native(&server(), &server(), &server());
    let symbol = |name: &str, line: u32| {
        json!({
            "name": name,
            "kind": 12,
            "location": {
                "uri": uri::from_path(&vue.path("src/main.ts")).unwrap().as_str(),
                "range": {
                    "start": {"line": line, "character": 0},
                    "end": {"line": line, "character": 1}
                }
            }
        })
    };
    // 名前か行のどちらかが違えば、別のもの。
    let tsc = json!([symbol("greet", 0), symbol("greet", 1), symbol("tsc", 0)]);
    let vtsls = json!([symbol("greet", 0), symbol("vtsls", 0)]);
    vue.native
        .as_ref()
        .unwrap()
        .configure(&answering("workspace/symbol", tsc));
    script(
        &vue.fixture
            .installed_file(Package::VueServers, "vue-language-server", VTSLS_SCRIPT),
        &vue.vtsls_log,
        &answering("workspace/symbol", vtsls),
    );
    let window = open_window(cx).await;
    let session = vue.fixture.start(cx);
    session.open(cx, window, &vue.path("src/main.ts"), "let a = 1;\n");
    session.open(cx, window, &vue.path("src/a.vue"), COMPONENT);
    wait_until(cx, |_| {
        !opened(vue.tsc_log()).is_empty()
            && !opened(&vue.vtsls_log).is_empty()
            && !opened(&vue.vue_log).is_empty()
    });

    let task = cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.find_symbols("g", cx))
    });
    let mut found: Vec<_> = finish(cx, task)
        .into_iter()
        .map(|symbol| (symbol.name, symbol.position.line))
        .collect();
    found.sort();

    assert_eq!(
        found,
        [("greet", 0), ("greet", 1), ("tsc", 0), ("vtsls", 0)]
            .map(|(name, line)| (name.to_owned(), line))
    );
}

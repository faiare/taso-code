//! Intelephense と Phpactor を併用する結合テスト。偽のサーバーと道具は
//! `super::multi_server_tests` のものを使う（Intelephense は偽の `node` を通す）。

use std::fs;
use std::path::Path;
use std::time::Duration;

use gpui_kit::component::input::EditorState;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions,
    point, px, size,
};
use serde_json::{Value, json};

use super::multi_server_tests::{
    Fixture, OPEN, Seen, Session, answering, argument_file, arguments_file, ask_definition,
    asks_again_when_ready, begin, completion_labels, diagnostic, diagnostics, end, first_line,
    make_app, opened, preparing, pulling, pushing, too_many_changes,
};
use super::tests::{hold, logged, open_window, wait_until};
use super::{
    DownloadItem, DownloadOffer, Package, Server, ServerKind, download, phpactor_stubs, uri,
};
use crate::file_watcher::FileChanges;
use crate::test_wait;

const DEFINITION: &str = "textDocument/definition";
/// 名前は、2 行目の先頭（6 バイト目）にある。
const TEXT: &str = "<?php\nfoo();\n";
const NAME: usize = 6;

/// 定義を「ない」と答え、`message` の診断と補完を返すサーバー。
fn server(message: &str) -> Value {
    let mut config = answering(pulling(&[diagnostic(0, message)]), message);
    config["results"][DEFINITION] = Value::Null;
    config
}

/// 定義を `path` の先頭と答える `server`。
fn defining(message: &str, path: &Path) -> Value {
    let mut config = server(message);
    config["results"][DEFINITION] = first_line(path);
    config
}

/// `node` と `php` があり、両方のサーバーをインストールしたプロジェクト。
fn both(intelephense: &Value, phpactor: &Value) -> Fixture {
    let fixture = Fixture::empty();
    fixture.add_node(intelephense);
    fixture.install_intelephense();
    fixture.add_php(phpactor);
    fixture.install_phpactor();
    fixture
}

fn state(cx: &mut TestAppContext, session: &Session, kind: ServerKind) -> &'static str {
    cx.read(|cx| match session.servers.read(cx).servers.get(&kind) {
        None => "none",
        Some(Server::Downloading) => "downloading",
        Some(Server::Starting) => "starting",
        Some(Server::Offered(_)) => "offered",
        Some(Server::Standby) => "standby",
        Some(Server::Running(_)) => "running",
        Some(Server::Unavailable) => "unavailable",
    })
}

/// ファイルを開き、準備が終わるまで待つ。
fn open_ready(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    session: &Session,
    path: &Path,
    log: &Path,
) -> Entity<EditorState> {
    let count = opened(log).len();
    let editor = session.open(cx, window, path, TEXT);
    wait_until(cx, |cx| {
        opened(log).len() > count && preparing(cx, session).is_empty()
    });
    cx.executor().allow_parking();
    editor
}

/// `offset` の定義を尋ね、答えの指すファイルを返す。
#[track_caller]
fn definitions(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    offset: usize,
) -> Vec<String> {
    let answer = ask_definition(cx, window, editor, offset);
    wait_until(cx, |_| answer.is_ready());
    let links = cx.foreground_executor().block_on(answer).unwrap();
    links
        .iter()
        .map(|link| link.target_uri.as_str().to_owned())
        .collect()
}

fn uri_of(path: &Path) -> String {
    uri::from_path(path).unwrap().as_str().to_owned()
}

/// `log` の Phpactor が受け取った `--config-extra`。
fn config_extra(log: &Path) -> Value {
    let arguments = fs::read_to_string(arguments_file(log)).unwrap();
    let mut lines = arguments
        .lines()
        .skip_while(|line| *line != "--config-extra");
    lines.next();
    serde_json::from_str(lines.next().expect("--config-extra がない")).unwrap()
}

fn makes_diagnostics(config: &Value) -> [Option<bool>; 3] {
    ["open", "update", "save"]
        .map(|moment| config[format!("language_server.diagnostics_on_{moment}")].as_bool())
}

/// Intelephense が Model のスタブとして渡すファイル。
fn model_stub(fixture: &Fixture) -> std::path::PathBuf {
    fixture
        .servers_dir
        .join("intelephense-projects")
        .join(phpactor_stubs::directory_name(&fixture.root))
        .join("model.php")
}

#[gpui_kit::test]
async fn phpactor_stands_by_while_intelephense_serves_the_file(cx: &mut TestAppContext) {
    let mut phpactor = server("phpactor");
    phpactor["publish"] = json!([diagnostic(1, "phpactor published")]);
    let fixture = both(&server("intelephense"), &phpactor);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );
    wait_until(cx, |cx| !diagnostics(cx, &editor).is_empty());

    assert_eq!(state(cx, &session, ServerKind::Intelephense), "running");
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");
    assert!(!argument_file(&fixture.phpactor_log).exists());
    assert_eq!(diagnostics(cx, &editor), [(0, "intelephense".to_owned())]);
    assert_eq!(
        completion_labels(cx, window, &editor).await,
        ["intelephense"]
    );
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);

    let params = &logged(&fixture.intelephense_log, "initialize")[0]["params"];
    let installation = fixture
        .servers_dir
        .join("intelephense")
        .join(download::artifact(Package::Intelephense).unwrap().version);
    assert_eq!(
        params["initializationOptions"]["storagePath"],
        installation.join("storage").to_str().unwrap()
    );
}

#[gpui_kit::test]
async fn blade_is_shown_only_to_laravel_lsp(cx: &mut TestAppContext) {
    let fixture = both(&server("intelephense"), &server("phpactor"));
    make_app(&fixture.root);
    fixture.install_laravel(&pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| opened(&fixture.laravel_log).len() == 1);
    session.open(cx, window, &fixture.root.join("routes/web.php"), TEXT);
    wait_until(cx, |_| {
        !opened(&fixture.intelephense_log).is_empty() && opened(&fixture.laravel_log).len() == 2
    });

    assert_eq!(opened(&fixture.intelephense_log), ["web.php"]);
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");
}

#[gpui_kit::test]
async fn intelephense_of_a_laravel_app_is_given_the_stubs(cx: &mut TestAppContext) {
    let mut intelephense = server("intelephense");
    intelephense["send"] = json!({"textDocument/didOpen": [[{
        "id": "configuration",
        "method": "workspace/configuration",
        "params": {"items": [{"section": "intelephense"}]}
    }]]});
    let fixture = both(&intelephense, &server("phpactor"));
    make_app(&fixture.root);
    fixture.install_laravel(&pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), TEXT);
    wait_until(cx, |_| {
        !logged(&fixture.intelephense_log, "$response").is_empty()
    });

    let settings = logged(&fixture.intelephense_log, "$response")[0]["result"][0].clone();
    let stubs = model_stub(&fixture);
    assert!(stubs.is_file());
    assert!(stubs.with_file_name("aliases.php").is_file());
    assert_eq!(
        settings["environment"]["includePaths"],
        json!([stubs.parent().unwrap()])
    );
    assert_eq!(settings["telemetry"]["enabled"], false);
    assert!(settings["environment"].get("phpVersion").is_none());
}

#[gpui_kit::test]
async fn a_definition_intelephense_cannot_find_starts_a_quiet_phpactor(cx: &mut TestAppContext) {
    let mut phpactor = server("phpactor");
    phpactor["publish"] = json!([diagnostic(1, "phpactor published")]);
    let fixture = both(&server("intelephense"), &phpactor);
    let target = fixture.root.join("Real.php");
    phpactor["results"][DEFINITION] = first_line(&target);
    fixture.add_php(&phpactor);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );

    assert_eq!(definitions(cx, window, &editor, NAME), [uri_of(&target)]);

    assert_eq!(state(cx, &session, ServerKind::Php), "running");
    assert_eq!(
        makes_diagnostics(&config_extra(&fixture.phpactor_log)),
        [Some(false); 3]
    );
    // 保存の知らせが届けば、起動してから送られたものは読み終えている。
    session.saved(cx, &editor);
    wait_until(cx, |cx| {
        !logged(&fixture.phpactor_log, "textDocument/didSave").is_empty()
            && preparing(cx, &session).is_empty()
    });
    assert_eq!(diagnostics(cx, &editor), [(0, "intelephense".to_owned())]);
    assert_eq!(
        completion_labels(cx, window, &editor).await,
        ["intelephense"]
    );
    assert_eq!(
        logged(&fixture.phpactor_log, "textDocument/completion"),
        [] as [Value; 0]
    );

    // 2 回目は、動いている Phpactor に尋ねる。
    // 別の語（`<?php` の `php`）を尋ねる。
    assert_eq!(definitions(cx, window, &editor, 3), [uri_of(&target)]);
    assert_eq!(logged(&fixture.phpactor_log, "initialize").len(), 1);
}

#[gpui_kit::test]
async fn a_definition_found_by_intelephense_does_not_start_phpactor(cx: &mut TestAppContext) {
    let fixture = both(&json!({}), &server("phpactor"));
    let target = fixture.root.join("Found.php");
    fixture.add_node(&defining("intelephense", &target));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );

    assert_eq!(definitions(cx, window, &editor, NAME), [uri_of(&target)]);
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");
}

#[gpui_kit::test]
async fn places_without_a_name_do_not_start_phpactor(cx: &mut TestAppContext) {
    let fixture = both(&server("intelephense"), &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let text = "<?php\n/** */\n\nfoo();\n";
    let editor = session.open(cx, window, &fixture.root.join("index.php"), text);
    wait_until(cx, |cx| {
        !opened(&fixture.intelephense_log).is_empty() && preparing(cx, &session).is_empty()
    });

    for offset in [text.find("**").unwrap(), text.find("\n\n").unwrap() + 1] {
        assert_eq!(definitions(cx, window, &editor, offset), [] as [String; 0]);
        assert_eq!(state(cx, &session, ServerKind::Php), "standby", "{offset}");
    }
}

#[gpui_kit::test]
async fn a_stub_definition_gives_way_to_the_answer_of_phpactor(cx: &mut TestAppContext) {
    let fixture = both(&json!({}), &json!({}));
    let target = fixture.root.join("Builder.php");
    fixture.add_node(&defining("intelephense", &model_stub(&fixture)));
    fixture.add_php(&defining("phpactor", &target));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );

    assert_eq!(definitions(cx, window, &editor, NAME), [uri_of(&target)]);
}

#[gpui_kit::test]
async fn a_stub_definition_is_kept_when_phpactor_has_no_answer(cx: &mut TestAppContext) {
    let fixture = both(&json!({}), &server("phpactor"));
    let stub = model_stub(&fixture);
    fixture.add_node(&defining("intelephense", &stub));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );

    assert_eq!(definitions(cx, window, &editor, NAME), [uri_of(&stub)]);
    // 索引を待つ間は尋ね直すので、回数は問わない。
    assert_ne!(logged(&fixture.phpactor_log, DEFINITION), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn without_phpactor_the_answer_of_intelephense_is_returned(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let stub = model_stub(&fixture);
    fixture.add_node(&defining("intelephense", &stub));
    fixture.install_intelephense();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );

    assert_eq!(definitions(cx, window, &editor, NAME), [uri_of(&stub)]);
}

#[gpui_kit::test]
async fn the_empty_answer_is_returned_when_phpactor_finds_nothing_or_fails(
    cx: &mut TestAppContext,
) {
    for phpactor in [server("phpactor"), json!({"exitOn": "initialize"})] {
        let fixture = both(&server("intelephense"), &phpactor);
        let window = open_window(cx).await;
        let session = fixture.start(cx);
        let editor = open_ready(
            cx,
            window,
            &session,
            &fixture.root.join("index.php"),
            &fixture.intelephense_log,
        );

        assert_eq!(definitions(cx, window, &editor, NAME), [] as [String; 0]);
        assert_eq!(logged(&fixture.phpactor_log, "initialize").len(), 1);
    }
}

#[gpui_kit::test]
async fn phpactor_is_not_started_until_laravel_lsp_has_also_answered(cx: &mut TestAppContext) {
    let fixture = both(&server("intelephense"), &server("phpactor"));
    make_app(&fixture.root);
    let target = fixture.root.join("config/app.php");
    let mut laravel = pushing(&[]);
    laravel["results"][DEFINITION] = first_line(&target);
    fixture.install_laravel(&laravel);
    fs::write(hold(&fixture.laravel_log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), TEXT);
    wait_until(cx, |cx| {
        !opened(&fixture.intelephense_log).is_empty() && preparing(cx, &session) == ["Laravel LSP"]
    });
    cx.executor().allow_parking();
    let answer = ask_definition(cx, window, &editor, NAME);
    wait_until(cx, |_| {
        logged(&fixture.intelephense_log, DEFINITION).len() == 1
    });
    cx.run_until_parked();
    assert!(!answer.is_ready());
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");

    fs::remove_file(hold(&fixture.laravel_log)).unwrap();
    wait_until(cx, |_| answer.is_ready());
    assert_eq!(answer.await.unwrap().len(), 1);
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");
}

#[gpui_kit::test]
async fn phpactor_is_asked_when_both_laravel_servers_find_nothing(cx: &mut TestAppContext) {
    let fixture = both(&server("intelephense"), &json!({}));
    make_app(&fixture.root);
    let target = fixture.root.join("app/User.php");
    fixture.add_php(&defining("phpactor", &target));
    let mut laravel = pushing(&[]);
    laravel["results"][DEFINITION] = Value::Null;
    fixture.install_laravel(&laravel);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), TEXT);
    wait_until(cx, |cx| {
        !opened(&fixture.intelephense_log).is_empty()
            && !opened(&fixture.laravel_log).is_empty()
            && preparing(cx, &session).is_empty()
    });
    cx.executor().allow_parking();

    assert_eq!(definitions(cx, window, &editor, NAME), [uri_of(&target)]);
}

/// Intelephense が起動して最初のファイルを受け取るまで、テストの時計を進めずに待つ。
fn open_without_advancing(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    fixture: &Fixture,
    session: &Session,
) -> Entity<EditorState> {
    let editor = session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    test_wait::wait_until(cx, |_| !opened(&fixture.intelephense_log).is_empty());
    editor
}

#[gpui_kit::test]
async fn intelephense_is_waited_for_until_indexing_could_have_begun(cx: &mut TestAppContext) {
    let fixture = both(&server("intelephense"), &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    open_without_advancing(cx, window, &fixture, &session);
    assert_eq!(preparing(cx, &session), ["Intelephense"]);

    cx.executor().advance_clock(Duration::from_millis(2900));
    cx.run_until_parked();
    assert_eq!(preparing(cx, &session), ["Intelephense"]);

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
}

#[gpui_kit::test]
async fn an_indexing_intelephense_keeps_definitions_waiting_until_it_ends(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_intelephense();
    asks_again_when_ready(
        cx,
        &fixture,
        (&fixture.bin.join("node"), &fixture.intelephense_log),
        ("web.php", "Intelephense"),
        begin("index", "Intelephense (1.18.5) indexing"),
        end("index"),
    )
    .await;
}

#[gpui_kit::test]
async fn a_backup_phpactor_is_also_waited_for_while_it_indexes(cx: &mut TestAppContext) {
    let fixture = both(&server("intelephense"), &json!({}));
    let target = fixture.root.join("Real.php");
    fixture.add_php(&json!({
        "capabilities": {"textDocumentSync": 2},
        "send": {
            "textDocument/didOpen": [[begin("index", "Indexing workspace")]],
            "textDocument/didSave": [[end("index")]],
        },
        "answers": {"textDocument/definition": [null, null, first_line(&target)]},
    }));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );
    let answer = ask_definition(cx, window, &editor, NAME);
    // 起動したときと、索引を作り始めたと知らせてきたときに尋ねる。時計を進めると、知らせが届く前に
    // 索引を待つ時間が過ぎることがある。
    test_wait::wait_until(cx, |_| logged(&fixture.phpactor_log, DEFINITION).len() == 2);
    // 索引を待つ時間が過ぎても、作り終えるまでは答えない。
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert!(!answer.is_ready());

    session.saved(cx, &editor);
    wait_until(cx, |_| answer.is_ready());
    assert_eq!(answer.await.unwrap().len(), 1);
}

#[gpui_kit::test]
async fn without_node_phpactor_takes_over_and_it_is_said_as_information(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.add_php(&server("phpactor"));
    fixture.install_phpactor();
    fixture.install_intelephense();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    wait_until(cx, |cx| !diagnostics(cx, &editor).is_empty());
    session.open(cx, window, &fixture.root.join("other.php"), TEXT);
    wait_until(cx, |_| opened(&fixture.phpactor_log).len() == 2);

    assert_eq!(diagnostics(cx, &editor), [(0, "phpactor".to_owned())]);
    assert_eq!(completion_labels(cx, window, &editor).await, ["phpactor"]);
    assert_eq!(
        makes_diagnostics(&config_extra(&fixture.phpactor_log)),
        [None; 3]
    );
    let shown = session.shown.borrow();
    let [notice] = shown.as_slice() else {
        panic!("{shown:?}");
    };
    assert!(notice.contains("kind: Info"), "{notice}");
    assert!(notice.contains("PHP には Phpactor を使います"), "{notice}");
}

#[gpui_kit::test]
async fn without_node_and_php_there_is_a_single_warning(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    wait_until(cx, |cx| {
        state(cx, &session, ServerKind::Php) == "unavailable"
    });

    let shown = session.shown.borrow();
    let [notice] = shown.as_slice() else {
        panic!("{shown:?}");
    };
    assert!(notice.contains("kind: Warning"), "{notice}");
    assert!(notice.contains("Node.js"), "{notice}");
    assert!(notice.contains("PHP"), "{notice}");
}

#[gpui_kit::test]
async fn without_php_only_nothing_is_said_about_phpactor(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.add_node(&server("intelephense"));
    fixture.install_intelephense();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    wait_until(cx, |cx| !diagnostics(cx, &editor).is_empty());

    assert_eq!(diagnostics(cx, &editor), [(0, "intelephense".to_owned())]);
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

#[gpui_kit::test]
async fn without_php_a_laravel_app_is_warned_once_about_laravel_lsp(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_node(&server("intelephense"));
    fixture.install_intelephense();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), TEXT);
    wait_until(cx, |_| !opened(&fixture.intelephense_log).is_empty());
    session.open(cx, window, &fixture.root.join("routes/api.php"), TEXT);
    cx.run_until_parked();

    let shown = session.shown.borrow();
    let [notice] = shown.as_slice() else {
        panic!("{shown:?}");
    };
    assert!(notice.contains("kind: Warning"), "{notice}");
    assert!(notice.contains("Laravel LSP を使えません"), "{notice}");
}

/// Phpactor が主として動き、診断も出している。
async fn assert_phpactor_is_primary(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    fixture: &Fixture,
    editor: &Entity<EditorState>,
) {
    wait_until(cx, |cx| {
        diagnostics(cx, editor) == [(0, "phpactor".to_owned())]
    });
    cx.executor().allow_parking();
    assert_eq!(completion_labels(cx, window, editor).await, ["phpactor"]);
    assert_eq!(
        makes_diagnostics(&config_extra(&fixture.phpactor_log)),
        [None; 3]
    );
}

#[gpui_kit::test]
async fn phpactor_takes_over_when_intelephense_fails_to_start(cx: &mut TestAppContext) {
    let fixture = both(&json!({"exitOn": "initialize"}), &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("index.php"), TEXT);

    assert_phpactor_is_primary(cx, window, &fixture, &editor).await;
    assert_eq!(state(cx, &session, ServerKind::Intelephense), "unavailable");
}

#[gpui_kit::test]
async fn phpactor_takes_over_when_intelephense_exits(cx: &mut TestAppContext) {
    let mut intelephense = server("intelephense");
    intelephense["exitOn"] = "textDocument/didSave".into();
    let fixture = both(&intelephense, &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );
    session.saved(cx, &editor);

    assert_phpactor_is_primary(cx, window, &fixture, &editor).await;
}

#[gpui_kit::test]
async fn a_running_backup_is_restarted_with_diagnostics_when_intelephense_exits(
    cx: &mut TestAppContext,
) {
    let mut intelephense = server("intelephense");
    intelephense["exitOn"] = "textDocument/didSave".into();
    let fixture = both(&intelephense, &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );
    definitions(cx, window, &editor, NAME);
    assert_eq!(logged(&fixture.phpactor_log, "initialize").len(), 1);

    session.saved(cx, &editor);
    wait_until(cx, |_| {
        logged(&fixture.phpactor_log, "initialize").len() == 2
            && logged(&fixture.phpactor_log, OPEN).len() == 2
    });

    assert_phpactor_is_primary(cx, window, &fixture, &editor).await;
}

#[gpui_kit::test]
async fn all_missing_servers_are_offered_at_once_in_order(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_node(&json!({}));
    fixture.add_php(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| !session.events.borrow().is_empty());
    session.open(cx, window, &fixture.root.join("routes/web.php"), TEXT);
    cx.run_until_parked();

    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![
            Package::Intelephense,
            Package::Phpactor,
            Package::LaravelLsp
        ])]
    );
    assert_eq!(*session.ready.borrow(), [false]);
}

/// Intelephense だけがなく、断られた（尋ねたままの）状態のプロジェクト。
fn declined(cx: &mut TestAppContext, window: AnyWindowHandle) -> (Fixture, Session) {
    let fixture = Fixture::empty();
    fixture.add_node(&server("intelephense"));
    fixture.add_php(&server("phpactor"));
    fixture.install_phpactor();
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    wait_until(cx, |_| {
        !session.events.borrow().is_empty() && !opened(&fixture.phpactor_log).is_empty()
    });
    (fixture, session)
}

#[gpui_kit::test]
async fn a_declined_intelephense_leaves_phpactor_primary_until_it_is_downloaded(
    cx: &mut TestAppContext,
) {
    let window = open_window(cx).await;
    let (fixture, session) = declined(cx, window);
    let editor = session.open(cx, window, &fixture.root.join("second.php"), TEXT);
    wait_until(cx, |cx| !diagnostics(cx, &editor).is_empty());

    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![Package::Intelephense])]
    );
    assert_eq!(*session.ready.borrow(), [true]);
    assert_phpactor_is_primary(cx, window, &fixture, &editor).await;

    // インストール済みのものは取得しないので、置いてから許可すると、ネットワークを使わない。
    fixture.install_intelephense();
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.download(Package::Intelephense, cx);
        });
    });
    wait_until(cx, |cx| {
        state(cx, &session, ServerKind::Php) == "standby"
            && opened(&fixture.intelephense_log).len() == 2
            && diagnostics(cx, &editor) == [(0, "intelephense".to_owned())]
    });
    cx.executor().allow_parking();
    assert_eq!(
        completion_labels(cx, window, &editor).await,
        ["intelephense"]
    );

    // 止めた後の定義は、補助として起動し直して尋ねる。
    wait_until(cx, |cx| preparing(cx, &session).is_empty());
    definitions(cx, window, &editor, NAME);
    assert_eq!(logged(&fixture.phpactor_log, "initialize").len(), 2);
    assert_eq!(
        makes_diagnostics(&config_extra(&fixture.phpactor_log)),
        [Some(false); 3]
    );
}

#[gpui_kit::test]
async fn a_primary_phpactor_still_starting_also_steps_back_for_intelephense(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    fixture.add_node(&server("intelephense"));
    fixture.add_php(&server("phpactor"));
    fixture.install_phpactor();
    fs::write(hold(&fixture.phpactor_log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    wait_until(cx, |_| !session.events.borrow().is_empty());

    fixture.install_intelephense();
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.download(Package::Intelephense, cx);
        });
    });
    wait_until(cx, |_| !opened(&fixture.intelephense_log).is_empty());
    fs::remove_file(hold(&fixture.phpactor_log)).unwrap();
    wait_until(cx, |cx| {
        state(cx, &session, ServerKind::Php) != "starting" && preparing(cx, &session).is_empty()
    });

    assert_eq!(state(cx, &session, ServerKind::Php), "standby");
    wait_until(cx, |cx| !diagnostics(cx, &editor).is_empty());
    assert_eq!(diagnostics(cx, &editor), [(0, "intelephense".to_owned())]);
}

#[gpui_kit::test]
async fn the_button_for_the_others_leaves_intelephense_unanswered(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.add_node(&server("intelephense"));
    fixture.add_php(&server("phpactor"));
    cx.update(gpui_kit::init);
    // ダイアログのボタンが画面に収まる大きさのウィンドウにする。
    let window: AnyWindowHandle = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(900.), px(900.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(crate::editor_tabs::EditorTabs::new),
            )
        })
        .await
        .expect("open test window")
        .0;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    wait_until(cx, |_| !session.events.borrow().is_empty());

    let item = |package| {
        let artifact = download::artifact(package).unwrap();
        DownloadItem {
            package,
            name: artifact.name,
            source: artifact.source,
            version: artifact.version,
            megabytes: artifact.megabytes,
            purpose: artifact.purpose,
            terms: artifact.terms,
        }
    };
    let offer = DownloadOffer {
        items: vec![item(Package::Intelephense), item(Package::Phpactor)],
        phpactor_ready: false,
        destination: fixture.servers_dir.clone(),
    };
    // インストール済みのものは取得しないので、押してもネットワークを使わない。
    fixture.install_phpactor();
    cx.update_window(window, |_, window, cx| {
        crate::download_dialog::open(session.servers.downgrade(), &offer, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("without-terms", cx);
    })
    .unwrap();
    wait_until(cx, |_| !opened(&fixture.phpactor_log).is_empty());

    assert_eq!(state(cx, &session, ServerKind::Intelephense), "offered");
    assert_eq!(state(cx, &session, ServerKind::Php), "running");
    assert!(!fixture.intelephense_log.exists());
}

#[gpui_kit::test]
async fn messages_of_a_server_are_always_shown_under_its_name(cx: &mut TestAppContext) {
    let mut intelephense = server("intelephense");
    intelephense["send"] = json!({"textDocument/didOpen": [[
        {"method": "window/showMessage", "params": {"type": 1, "message": "broken"}},
        {"method": "window/showMessage", "params": {"type": 2, "message": "careful"}},
        {"method": "window/showMessage", "params": {"type": 3, "message": "hello"}},
        {
            "id": "ask",
            "method": "window/showMessageRequest",
            "params": {"type": 3, "message": "upgrade?", "actions": [{"title": "Yes"}]}
        },
    ]]});
    let fixture = both(&intelephense, &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), TEXT);
    wait_until(cx, |_| {
        session.events.borrow().len() == 4
            && !logged(&fixture.intelephense_log, "$response").is_empty()
    });

    let shown = session.shown.borrow();
    for (notice, (kind, message)) in shown.iter().zip([
        ("Error", "broken"),
        ("Warning", "careful"),
        ("Info", "hello"),
        ("Info", "upgrade?"),
    ]) {
        assert!(notice.contains(&format!("kind: {kind}")), "{notice}");
        assert!(notice.contains(message), "{notice}");
        assert!(notice.contains("Intelephense"), "{notice}");
    }
    // 選択は返さないが、要求には応える。
    let response = &logged(&fixture.intelephense_log, "$response")[0];
    assert_eq!(response["id"], "ask");
    assert_eq!(response["result"], Value::Null);
}

#[gpui_kit::test]
async fn intelephense_and_laravel_lsp_are_told_about_changed_files(cx: &mut TestAppContext) {
    const CHANGED: &str = "workspace/didChangeWatchedFiles";
    let fixture = both(&server("intelephense"), &server("phpactor"));
    make_app(&fixture.root);
    fixture.install_laravel(&pushing(&[]));
    let root = fixture.root.clone();
    for file in ["app/User.php", "vendor/a/C.php", "storage/framework/v.php"] {
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), "<?php\n").unwrap();
    }
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &root.join("routes/web.php"), TEXT);
    wait_until(cx, |_| {
        !opened(&fixture.intelephense_log).is_empty() && !opened(&fixture.laravel_log).is_empty()
    });

    session.files_changed(
        cx,
        &FileChanges::of(
            [
                "app",
                "app/User.php",
                "app/Gone.php",
                "vendor/a/C.php",
                "storage/framework/v.php",
                ".git/index",
                "node_modules/a/b.php",
                "public/app.js",
            ]
            .map(|path| root.join(path)),
        ),
    );
    session.saved(cx, &editor);
    wait_until(cx, |_| {
        !logged(&fixture.intelephense_log, "textDocument/didSave").is_empty()
    });

    let sent = logged(&fixture.intelephense_log, CHANGED);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let mut changes: Vec<(String, u64)> = sent[0]["params"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            (
                change["uri"].as_str().unwrap().to_owned(),
                change["type"].as_u64().unwrap(),
            )
        })
        .collect();
    changes.sort();
    let mut expected = [
        ("app", 1),
        ("app/User.php", 2),
        ("app/Gone.php", 3),
        ("vendor/a/C.php", 2),
    ]
    .map(|(path, kind)| (uri_of(&root.join(path)), kind));
    expected.sort();
    assert_eq!(changes, expected);
    assert_eq!(logged(&fixture.phpactor_log, CHANGED), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn too_many_changes_restart_intelephense_and_keep_phpactor_standing_by(
    cx: &mut TestAppContext,
) {
    let fixture = both(&server("intelephense"), &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );

    session.files_changed(cx, &too_many_changes(&fixture.root));
    wait_until(cx, |cx| {
        opened(&fixture.intelephense_log).len() == 2
            && diagnostics(cx, &editor) == [(0, "intelephense".to_owned())]
    });

    assert_eq!(logged(&fixture.intelephense_log, "initialize").len(), 2);
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

/// Intelephense が Model のスタブを答えた後に、Laravel LSP が `laravel_answer` を答える
/// Laravel のアプリで、定義を尋ねる。返すのは、答えの指すファイルと、そのときのプロジェクト。
fn ask_after_the_stub(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    phpactor: &Value,
    laravel_answer: impl FnOnce(&Fixture) -> Value,
) -> (Vec<String>, Fixture, Session) {
    let fixture = both(&json!({}), phpactor);
    make_app(&fixture.root);
    fixture.add_node(&defining("intelephense", &model_stub(&fixture)));
    let gate = fixture.root.join("answer.hold");
    let mut laravel = pushing(&[]);
    laravel["results"][DEFINITION] = laravel_answer(&fixture);
    laravel["holdAnswer"][DEFINITION] = gate.to_str().unwrap().into();
    fixture.install_laravel(&laravel);
    fs::write(&gate, "").unwrap();
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), TEXT);
    wait_until(cx, |cx| {
        !opened(&fixture.intelephense_log).is_empty()
            && !opened(&fixture.laravel_log).is_empty()
            && preparing(cx, &session).is_empty()
    });
    cx.executor().allow_parking();
    let answer = ask_definition(cx, window, &editor, NAME);
    wait_until(cx, |_| {
        logged(&fixture.intelephense_log, DEFINITION).len() == 1
            && logged(&fixture.laravel_log, DEFINITION).len() == 1
    });
    // スタブが届くのを待つ。届いても、Laravel LSP が答えるまでは決めない。
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    assert!(!answer.is_ready());
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");

    fs::remove_file(&gate).unwrap();
    wait_until(cx, |_| answer.is_ready());
    let links = cx.foreground_executor().block_on(answer).unwrap();
    let targets = links
        .iter()
        .map(|link| link.target_uri.as_str().to_owned())
        .collect();
    (targets, fixture, session)
}

#[gpui_kit::test]
async fn a_later_answer_of_laravel_lsp_wins_over_an_earlier_stub(cx: &mut TestAppContext) {
    let window = open_window(cx).await;
    let (targets, fixture, session) =
        ask_after_the_stub(cx, window, &server("phpactor"), |fixture| {
            first_line(&fixture.root.join("config/app.php"))
        });

    assert_eq!(targets, [uri_of(&fixture.root.join("config/app.php"))]);
    assert_eq!(state(cx, &session, ServerKind::Php), "standby");
}

#[gpui_kit::test]
async fn phpactor_is_asked_when_laravel_lsp_adds_nothing_to_a_stub(cx: &mut TestAppContext) {
    let window = open_window(cx).await;
    let (targets, fixture, _session) =
        ask_after_the_stub(cx, window, &server("phpactor"), |_| Value::Null);

    assert_eq!(targets, [uri_of(&model_stub(&fixture))]);
    assert_ne!(logged(&fixture.phpactor_log, DEFINITION), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn a_backup_phpactor_is_never_asked_for_diagnostics(cx: &mut TestAppContext) {
    const PULL: &str = "textDocument/diagnostic";
    // 偽のサーバーは、既定で `diagnosticProvider` を宣言する。
    let fixture = both(&server("intelephense"), &server("phpactor"));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_ready(
        cx,
        window,
        &session,
        &fixture.root.join("index.php"),
        &fixture.intelephense_log,
    );
    definitions(cx, window, &editor, NAME);
    assert_eq!(state(cx, &session, ServerKind::Php), "running");

    let pulled = logged(&fixture.intelephense_log, PULL).len();
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| editor.insert(" ", window, cx));
    })
    .unwrap();
    wait_until(cx, |_| {
        logged(&fixture.intelephense_log, PULL).len() > pulled
    });
    // 保存の知らせが届けば、それより前に送ったものはすべて届いている。
    session.saved(cx, &editor);
    wait_until(cx, |_| {
        !logged(&fixture.phpactor_log, "textDocument/didSave").is_empty()
    });

    assert_eq!(
        logged(&fixture.phpactor_log, "textDocument/didChange").len(),
        1
    );
    assert_eq!(logged(&fixture.phpactor_log, PULL), [] as [Value; 0]);
}

//! 外部ファイルのツールウィンドウで、ファイルを足し、読み、置き換え、削除する流れ。

use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::PathBuf;

use gpui_kit::TestAppContext;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::shortcuts::{reformat, wait_notice};
use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window,
};
use crate::lsp::ServerKind;
use crate::lsp::tests::{FakeGraphQlServer, OnlyServers, logged};
use crate::windows;
use crate::workbench::tests::language_servers;

const BANNER: &str = "readonly-file-banner";

/// `project` の外部ファイル `name` の、仕様どおりの置き場所。
fn placed(data: &Dir, project: &Dir, name: &str) -> PathBuf {
    let mut hash = String::new();
    for byte in Sha256::digest(project.path.as_os_str().as_bytes()) {
        let _ = write!(hash, "{byte:02x}");
    }
    data.path
        .join("external-files")
        .join(hash)
        .join("files")
        .join(name)
}

fn row(name: &str) -> String {
    format!("external-file:{name}")
}

fn tab(path: &std::path::Path) -> String {
    format!("close:{}", path.display())
}

/// ボタン `button` でファイルの選択を出し、`sources` を選ぶ。
#[track_caller]
fn choose(cx: &mut TestAppContext, window: Win, button: &str, sources: &[PathBuf]) {
    window.click(cx, button);
    let sources = sources.to_vec();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.files && options.multiple && !options.directories);
        Some(sources)
    });
    cx.run_until_parked();
}

/// 外部ファイルの行をダブルクリックで開き、エディタに中身が出るまで待つ。
#[track_caller]
fn open_external(cx: &mut TestAppContext, window: Win, name: &str, path: &std::path::Path) {
    window.double_click(cx, &row(name));
    window.wait(cx, &tab(path));
    window.wait_editor(cx, &fs::read_to_string(path).unwrap());
}

/// 行をクリックして、一覧にフォーカスを置く。
#[track_caller]
fn select_row(cx: &mut TestAppContext, window: Win, name: &str, path: &std::path::Path) {
    window.click(cx, &row(name));
    window.wait(cx, &tab(path));
    // 1 回のクリックでは、フォーカスは一覧に残る。
    assert_eq!(window.editor_text(cx), None);
}

fn delete_key() -> String {
    if cfg!(target_os = "macos") {
        "cmd-backspace".to_owned()
    } else {
        "delete".to_owned()
    }
}

#[gpui_kit::test]
fn files_are_added_and_read_in_restricted_mode_without_becoming_editable(cx: &mut TestAppContext) {
    const YAML: &str = "key: value   \nother: 1";
    let project = Dir::with_files(&[("main.yaml", YAML)]);
    let sources = Dir::with_files(&[
        ("external.yaml", YAML),
        ("broken.json", "{"),
        (".env", "SECRET=1"),
        ("later.txt", "later\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    window.toggle_tool(cx, "external-files");

    // 空のときのボタンと、見出しのボタンから足せる。
    let chosen = ["external.yaml", "broken.json", ".env"].map(|name| sources.join(name));
    choose(cx, window, "choose-external-files", &chosen);
    window.wait(cx, &row("external.yaml"));
    window.wait(cx, &row("broken.json"));
    assert!(!window.has(cx, "choose-external-files"));
    assert!(!window.has(cx, &row(".env")));
    choose(
        cx,
        window,
        "add-external-files",
        &[sources.join("later.txt")],
    );
    window.wait(cx, &row("later.txt"));

    let path = placed(&data, &project, "external.yaml");
    assert_eq!(fs::read_to_string(&path).unwrap(), YAML);

    open_external(cx, window, "external.yaml", &path);
    window.wait(cx, BANNER);
    window.input(cx, "x");
    window.press(cx, &secondary("d"));
    reformat(cx, window);
    window.press(cx, &secondary("s"));
    cx.run_until_parked();
    assert_eq!(window.editor_text(cx).as_deref(), Some(YAML));
    assert_eq!(fs::read_to_string(&path).unwrap(), YAML);

    // ふつうのファイルは、同じ整形と入力で変わる。
    // 左のペインを、ツリーに戻す。
    window.toggle_tool(cx, "project");
    open_file(cx, window, &project, "main.yaml");
    assert!(!window.has(cx, BANNER));
    reformat(cx, window);
    window.wait_editor(cx, "key: value\nother: 1\n");
    window.input(cx, "x");
    window.wait_editor(cx, "xkey: value\nother: 1\n");

    wait_notice(cx, window, "broken.json");
    wait_notice(cx, window, "外部ファイルを追加できません");
}

#[gpui_kit::test]
fn adding_the_same_name_replaces_the_file_only_after_confirming(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("seed.txt", "")]);
    let old = Dir::with_files(&[("a.txt", "old\n")]);
    let new = Dir::with_files(&[("a.txt", "new\n"), ("b.txt", "other\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "external-files");
    choose(cx, window, "choose-external-files", &[old.join("a.txt")]);
    let path = placed(&data, &project, "a.txt");
    open_external(cx, window, "a.txt", &path);

    // 取り消すと、そのまま。ほかの名前のものは、尋ねる前に足してある。
    let chosen = [new.join("a.txt"), new.join("b.txt")];
    choose(cx, window, "add-external-files", &chosen);
    window.wait(cx, "ok");
    window.wait(cx, &row("b.txt"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "old\n");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert_eq!(fs::read_to_string(&path).unwrap(), "old\n");

    choose(cx, window, "add-external-files", &[new.join("a.txt")]);
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "置き換え", |_| {
        fs::read_to_string(&path).unwrap() == "new\n"
    });
    open_external(cx, window, "a.txt", &path);
    window.wait(cx, BANNER);
}

#[gpui_kit::test]
fn rows_are_chosen_opened_and_deleted_with_the_keyboard(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("seed.txt", "")]);
    let sources = Dir::with_files(&[("b.txt", "bee\n"), ("a.txt", "ay\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "external-files");
    let chosen = [sources.join("b.txt"), sources.join("a.txt")];
    choose(cx, window, "choose-external-files", &chosen);
    let (a, b) = (
        placed(&data, &project, "a.txt"),
        placed(&data, &project, "b.txt"),
    );

    select_row(cx, window, "a.txt", &a);
    window.press(cx, "down");
    window.press(cx, "enter");
    window.wait_editor(cx, "bee\n");
    select_row(cx, window, "b.txt", &b);
    window.press(cx, "up");
    window.press(cx, "enter");
    window.wait_editor(cx, "ay\n");

    // 取り消すと、消さない。
    select_row(cx, window, "a.txt", &a);
    window.press(cx, &delete_key());
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert!(a.is_file());
    assert!(window.has(cx, &tab(&a)));

    // 前面でないタブのファイルを消しても、そのタブは閉じる。
    select_row(cx, window, "b.txt", &b);
    window.press(cx, "up");
    window.press(cx, &delete_key());
    window.click(cx, "ok");
    window.wait_gone(cx, &row("a.txt"));
    window.wait_gone(cx, &tab(&a));
    assert!(!a.exists());
    assert!(b.is_file());
    assert!(window.has(cx, &row("b.txt")));
    assert!(window.has(cx, &tab(&b)));
    // 足したときの元のファイルは残る。
    assert_eq!(sources.read("a.txt"), "ay\n");
}

#[gpui_kit::test]
fn vim_commands_do_not_change_an_external_file(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("main.txt", "one\ntwo\n")]);
    let sources = Dir::with_files(&[("a.txt", "one\ntwo\n")]);
    let data = Dir::with_files(&[("settings.json", r#"{"keymap": "vim"}"#)]);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.toggle_tool(cx, "external-files");
    choose(
        cx,
        window,
        "choose-external-files",
        &[sources.join("a.txt")],
    );
    let path = placed(&data, &project, "a.txt");
    open_external(cx, window, "a.txt", &path);

    for keys in ["dd", "x", "yyp", "J", "~", "ox", "cwx", "u"] {
        window.input(cx, keys);
        window.press(cx, "escape");
        assert_eq!(
            window.editor_text(cx).as_deref(),
            Some("one\ntwo\n"),
            "{keys}"
        );
    }
    window.input(cx, ":%s/one/1/g");
    window.press(cx, "enter");
    window.wait_editor(cx, "one\ntwo\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\n");

    // ふつうのファイルは、同じキーで変わる。
    // 左のペインを、ツリーに戻す。
    window.toggle_tool(cx, "project");
    open_file(cx, window, &project, "main.txt");
    window.input(cx, "dd");
    window.wait_editor(cx, "two\n");
    window.input(cx, ":%s/two/2/g");
    window.press(cx, "enter");
    window.wait_editor(cx, "2\n");
}

/// `log` のサーバーに尋ねさせた `id` の要求への、最後の答えの中のスキーマ。
fn answered_schemas(server: &FakeGraphQlServer, id: &str) -> Option<Value> {
    logged(server.log(), "$response")
        .into_iter()
        .rfind(|response| response["id"] == id)
        .map(|response| response["result"][0]["schemas"].clone())
}

#[gpui_kit::test]
fn the_graphql_server_follows_the_external_files_of_the_project(cx: &mut TestAppContext) {
    const CONFIGURATION_CHANGED: &str = "workspace/didChangeConfiguration";
    const WATCHED: &str = "workspace/didChangeWatchedFiles";
    let ask = |id: &str| {
        json!({
            "id": id,
            "method": "workspace/configuration",
            "params": {"items": [{"section": "gql-taso-lsp"}]}
        })
    };
    let server = FakeGraphQlServer::new(&json!({"send": {
        "textDocument/didOpen": [[ask("opened")]],
        CONFIGURATION_CHANGED: [[ask("first")], [ask("second")], [ask("third")]]
    }}));
    let project = Dir::with_files(&[("q.graphql", "{ a }\n")]);
    let sources = Dir::with_files(&[
        ("new.graphql", "type Query { a: ID }\n"),
        ("notes.txt", "notes\n"),
    ]);
    let replaced = Dir::with_files(&[("new.graphql", "type Query { b: ID }\n")]);
    let data = Dir::empty();
    // 前に足したスキーマは、開いたときから渡す。
    let kept = placed(&data, &project, "kept.graphql");
    fs::create_dir_all(kept.parent().unwrap()).unwrap();
    fs::write(&kept, "scalar Kept\n").unwrap();
    start(cx, &data.path);
    cx.update(|cx| cx.set_global(OnlyServers(&[ServerKind::GraphQl])));
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| server.serve(servers)));
    open_file(cx, window, &project, "q.graphql");
    window.toggle_tool(cx, "external-files");
    window.wait(cx, &row("kept.graphql"));
    wait_for(cx, "起動したサーバーへの答え", |_| {
        answered_schemas(&server, "opened") == Some(json!([kept]))
    });

    let chosen = [sources.join("new.graphql"), sources.join("notes.txt")];
    choose(cx, window, "add-external-files", &chosen);
    let added = placed(&data, &project, "new.graphql");
    wait_for(cx, "足したスキーマ", |_| {
        answered_schemas(&server, "first") == Some(json!([kept, added]))
    });

    let sent = logged(server.log(), WATCHED).len();
    choose(
        cx,
        window,
        "add-external-files",
        &[replaced.join("new.graphql")],
    );
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "置き換えの知らせ", |_| {
        logged(server.log(), WATCHED).len() > sent
    });
    let changes = logged(server.log(), WATCHED)[sent]["params"]["changes"].clone();
    assert_eq!(changes.as_array().unwrap().len(), 1, "{changes}");
    let uri = changes[0]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/files/new.graphql"), "{uri}");

    window.click(cx, &row("new.graphql"));
    window.press(cx, &delete_key());
    window.click(cx, "ok");
    wait_for(cx, "削除したスキーマ", |_| {
        answered_schemas(&server, "second") == Some(json!([kept]))
    });
    // 変わったときのほかに、設定の知らせは送らない。消したファイルのタブは閉じる。
    assert_eq!(logged(server.log(), CONFIGURATION_CHANGED).len(), 2);
    window.wait_gone(cx, &tab(&added));
}

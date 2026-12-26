//! 名前の変更と、移すときの参照の書き換えを、サーバーに尋ねる結合テスト。
//!
//! 偽のサーバー（`super::tests::fake_language_server`）を動かす。TypeScript は `node_modules` の
//! 偽の `tsc`、PHP はインストール先の偽の php-taso-lsp、rust-analyzer は偽の実行ファイルを通す。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Task, TestAppContext};
use lsp_types::Position;
use serde_json::{Value, json};

use super::multi_server_tests::{
    Fixture, OPEN, Seen, Session, begin, end, opened, preparing, script,
};
use super::refactoring::MovePlan;
use super::tests::{Project, hold, logged, new_editor, open_window, project, wait_until};
use super::{LanguageServers, Move, ProjectEdit, uri};
use crate::file_ops::run_all;
use crate::test_wait;

const PREPARE: &str = "textDocument/prepareRename";
const RENAME: &str = "textDocument/rename";
const WILL_RENAME: &str = "workspace/willRenameFiles";
const EXECUTE: &str = "workspace/executeCommand";
const CLOSE: &str = "textDocument/didClose";
const SAVE: &str = "textDocument/didSave";

/// `willRenameFiles` に答えると宣言するサーバーの能力。
fn will_rename() -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "workspace": {"fileOperations": {"willRename": {"filters": [
            {"pattern": {"glob": "**/*"}}
        ]}}}
    })
}

fn uri_of(path: &Path) -> String {
    uri::from_path(path).unwrap().as_str().to_owned()
}

/// `line` 行目の `start` から `end` までを `text` にする編集。
fn replace(line: u32, start: u32, end: u32, text: &str) -> Value {
    json!({
        "range": {
            "start": {"line": line, "character": start},
            "end": {"line": line, "character": end}
        },
        "newText": text
    })
}

/// `changes` の形の答え。
fn changes(files: &[(&Path, Value)]) -> Value {
    let changes: serde_json::Map<String, Value> = files
        .iter()
        .map(|(path, edit)| (uri_of(path), json!([edit])))
        .collect();
    json!({ "changes": changes })
}

fn failure(message: &str) -> Value {
    json!({"error": {"code": -32603, "message": message}})
}

fn step(from: PathBuf, to: PathBuf) -> Move {
    Move { from, to }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

/// `edit` をディスクに行う。
fn apply(edit: ProjectEdit) {
    let (_, failed) = run_all(edit.into_operations().unwrap());
    assert!(failed.is_empty(), "{failed:?}");
}

fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    wait_until(cx, |_| task.is_ready());
    cx.foreground_executor().block_on(task)
}

/// `log` のサーバーが受け取った `method` の `params`。
fn params(log: &Path, method: &str) -> Vec<Value> {
    logged(log, method)
        .into_iter()
        .map(|message| message["params"].clone())
        .collect()
}

/// `log` のサーバーが受け取ったメソッドのうち、`wanted` にあるものを順に。
fn sequence(log: &Path, wanted: &[&str]) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|message| message["method"].as_str().map(str::to_owned))
        .filter(|method| wanted.contains(&method.as_str()))
        .collect()
}

fn servers_for(cx: &mut TestAppContext, root: &Path) -> Entity<LanguageServers> {
    cx.update(|cx| cx.new(|_| LanguageServers::new(root.to_path_buf(), None)))
}

fn open(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    servers: &Entity<LanguageServers>,
    path: &Path,
) -> Entity<EditorState> {
    let editor = new_editor(cx, window, &read(path));
    cx.update(|cx| {
        servers.update(cx, |servers, cx| {
            servers.open_document(path.to_path_buf(), editor.clone(), cx);
        });
    });
    editor
}

/// カーソルを `line` 行目の `column` 文字目に置いて、名前を `new_name` に変える編集を尋ねる。
fn ask_rename(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    servers: &Entity<LanguageServers>,
    editor: &Entity<EditorState>,
    (line, column): (u32, u32),
    new_name: &str,
) -> Task<Result<ProjectEdit>> {
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(line, column), window, cx);
        });
        let symbol = servers
            .read(cx)
            .symbol_at_cursor(editor, cx)
            .expect("名前がある");
        servers.update(cx, |_, cx| {
            LanguageServers::rename_symbol(symbol, new_name, cx)
        })
    })
    .unwrap()
}

fn plan(
    cx: &mut TestAppContext,
    servers: &Entity<LanguageServers>,
    moves: &[Move],
) -> Task<MovePlan> {
    cx.update(|cx| servers.update(cx, |servers, cx| servers.plan_move(moves.to_vec(), cx)))
}

fn insert(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    (line, column): (u32, u32),
) {
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(line, column), window, cx);
            editor.insert("x", window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
}

/// 偽の TypeScript サーバーを置いたプロジェクト。`src/main.ts` は `text`。
fn typescript(text: &str, config: &Value) -> Project {
    let project = project("7.1.2");
    fs::write(&project.file, text).unwrap();
    project.configure(config);
    project
}

#[gpui_kit::test]
async fn a_symbol_rename_asks_at_the_start_of_the_name_with_the_new_name(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    // 「😀」は UTF-16 で 2 なので、名前は 8 文字目で 9 の位置にある。
    fs::write(&project.file, "let a;\n/* 😀 */ count = 1;\n").unwrap();
    project.configure(&json!({"results": {RENAME: changes(&[
        (&project.file, replace(1, 9, 14, "total"))
    ])}}));
    let window = open_window(cx).await;
    let servers = servers_for(cx, &project.root);
    let editor = open(cx, window, &servers, &project.file);

    let task = ask_rename(cx, window, &servers, &editor, (1, 10), "total");
    let edit = finish(cx, task).unwrap();

    let asked = params(&project.log, RENAME);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["textDocument"]["uri"], uri_of(&project.file));
    assert_eq!(asked[0]["position"], json!({"line": 1, "character": 9}));
    assert_eq!(asked[0]["newName"], "total");
    apply(edit);
    assert_eq!(read(&project.file), "let a;\n/* 😀 */ total = 1;\n");
}

/// 名前を変えられるかを先に尋ねられると宣言するサーバーの能力。
fn prepares_rename() -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "renameProvider": {"prepareProvider": true}
    })
}

/// カーソルを `line` 行目の `column` 文字目に置いて、名前を変えられるかを尋ねる。
fn ask_prepare(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    servers: &Entity<LanguageServers>,
    editor: &Entity<EditorState>,
    (line, column): (u32, u32),
) -> Option<Task<Result<()>>> {
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(line, column), window, cx);
        });
        let servers = servers.read(cx);
        let symbol = servers.symbol_at_cursor(editor, cx).expect("名前がある");
        servers.prepare_rename(&symbol, cx)
    })
    .unwrap()
}

#[gpui_kit::test]
async fn whether_a_name_can_be_changed_is_asked_at_its_start(cx: &mut TestAppContext) {
    let range = json!({
        "start": {"line": 1, "character": 9},
        "end": {"line": 1, "character": 14}
    });
    let project = typescript(
        "let a;\n/* 😀 */ count = 1;\n",
        &json!({"capabilities": prepares_rename(), "answers": {PREPARE: [
            range,
            {"range": range, "placeholder": "count"},
            null,
            failure("a column of the database")
        ]}}),
    );
    let window = open_window(cx).await;
    let servers = servers_for(cx, &project.root);
    let editor = open(cx, window, &servers, &project.file);
    wait_until(cx, |_| !opened(&project.log).is_empty());

    let mut ask = || {
        let task = ask_prepare(cx, window, &servers, &editor, (1, 10)).expect("尋ねられる");
        finish(cx, task).map_err(|error| error.to_string())
    };
    assert_eq!(ask(), Ok(()));
    assert_eq!(ask(), Ok(()));
    assert_eq!(ask(), Err("ここにある名前は変えられません".to_owned()));
    let refused = ask().unwrap_err();
    assert!(refused.contains("a column of the database"), "{refused}");

    let asked = params(&project.log, PREPARE);
    assert_eq!(asked[0]["textDocument"]["uri"], uri_of(&project.file));
    assert_eq!(asked[0]["position"], json!({"line": 1, "character": 9}));
    assert_eq!(
        logged(&project.log, "initialize")[0]["params"]["capabilities"]["textDocument"]["rename"]["prepareSupport"],
        true
    );
}

#[gpui_kit::test]
async fn a_server_that_is_starting_or_cannot_tell_is_not_asked_first(cx: &mut TestAppContext) {
    for capabilities in [
        prepares_rename(),
        json!({"textDocumentSync": 2, "renameProvider": true}),
    ] {
        let can_tell = capabilities == prepares_rename();
        let project = typescript("count = 1;\n", &json!({"capabilities": capabilities}));
        fs::write(hold(&project.log), "").unwrap();
        let window = open_window(cx).await;
        let servers = servers_for(cx, &project.root);
        let editor = open(cx, window, &servers, &project.file);
        cx.run_until_parked();
        assert!(ask_prepare(cx, window, &servers, &editor, (0, 0)).is_none());

        fs::remove_file(hold(&project.log)).unwrap();
        wait_until(cx, |_| !opened(&project.log).is_empty());
        let asked = ask_prepare(cx, window, &servers, &editor, (0, 0));
        assert_eq!(asked.is_some(), can_tell);
    }
}

#[gpui_kit::test]
async fn names_can_be_taken_only_from_languages_whose_server_renames(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let mut name = |file: &str, text: &str, column: u32| {
        let editor = session.open(cx, window, &fixture.root.join(file), text);
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(0, column), window, cx);
            });
            session
                .servers
                .read(cx)
                .symbol_at_cursor(&editor, cx)
                .map(|symbol| symbol.name)
        })
        .unwrap()
    };

    assert_eq!(name("a.ts", "count = 1;\n", 2).as_deref(), Some("count"));
    assert_eq!(name("b.ts", "a =  1;\n", 4), None);
    assert_eq!(name("a.css", ".btn {}\n", 2).as_deref(), Some(".btn"));
    assert_eq!(name("a.json", "{\"key\": 1}\n", 3), None);
    assert_eq!(name("a.txt", "word\n", 1), None);
}

#[gpui_kit::test]
async fn a_php_rename_drops_the_dollar(cx: &mut TestAppContext) {
    let window = open_window(cx).await;
    let (fixture, session, editor) = php(
        cx,
        window,
        |file| json!({"results": {RENAME: changes(&[(file, replace(2, 1, 6, "total"))])}}),
    );
    let file = fixture.root.join("a.php");

    let task = ask_rename(cx, window, &session.servers, &editor, (2, 3), "$total");
    let edit = finish(cx, task).unwrap();

    let asked = params(&fixture.php_log, RENAME);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["newName"], "total");
    assert_eq!(asked[0]["position"], json!({"line": 2, "character": 1}));
    apply(edit);
    assert_eq!(read(&file), "<?php\nnamespace App;\n$total = 1;\n");
}

#[gpui_kit::test]
async fn editing_the_name_while_the_server_starts_fails_the_rename(cx: &mut TestAppContext) {
    let project = typescript("count = 1;\n", &json!({}));
    fs::write(hold(&project.log), "").unwrap();
    let window = open_window(cx).await;
    let servers = servers_for(cx, &project.root);
    let editor = open(cx, window, &servers, &project.file);
    let task = ask_rename(cx, window, &servers, &editor, (0, 0), "total");
    cx.run_until_parked();

    insert(cx, window, &editor, (0, 2));
    fs::remove_file(hold(&project.log)).unwrap();
    let error = finish(cx, task).map(drop).unwrap_err();

    assert!(
        error.to_string().contains("ファイルが編集されました"),
        "{error}"
    );
    assert_eq!(params(&project.log, RENAME), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn editing_a_file_while_the_server_answers_fails_the_rename(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    fs::write(&project.file, "count = 1;\n").unwrap();
    let held = project.root.join("answer.hold");
    fs::write(&held, "").unwrap();
    project.configure(&json!({
        "results": {RENAME: changes(&[(&project.file, replace(0, 0, 5, "total"))])},
        "holdAnswer": {RENAME: held}
    }));
    let window = open_window(cx).await;
    let servers = servers_for(cx, &project.root);
    let editor = open(cx, window, &servers, &project.file);
    let task = ask_rename(cx, window, &servers, &editor, (0, 0), "total");
    wait_until(cx, |_| !params(&project.log, RENAME).is_empty());

    insert(cx, window, &editor, (0, 10));
    fs::remove_file(&held).unwrap();
    let error = finish(cx, task).map(drop).unwrap_err();

    assert!(error.to_string().contains("main.ts"), "{error}");
    assert!(error.to_string().contains("編集されました"), "{error}");
}

#[gpui_kit::test]
async fn the_error_of_the_server_is_returned_by_a_rename(cx: &mut TestAppContext) {
    let project = typescript(
        "count = 1;\n",
        &json!({"results": {RENAME: failure("cannot rename this element")}}),
    );
    let window = open_window(cx).await;
    let servers = servers_for(cx, &project.root);
    let editor = open(cx, window, &servers, &project.file);

    let task = ask_rename(cx, window, &servers, &editor, (0, 0), "total");
    let error = finish(cx, task).map(drop).unwrap_err();

    assert!(
        format!("{error:#}").contains("cannot rename this element"),
        "{error:#}"
    );
}

#[gpui_kit::test]
fn moving_with_nothing_open_shows_the_file_only_while_asking(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    let (a, b) = (project.root.join("src/a.ts"), project.root.join("src/b.ts"));
    let moved = project.root.join("lib/b.ts");
    write(&a, "import \"./b\";\n");
    write(&b, "export {};\n");
    fs::create_dir(project.root.join("lib")).unwrap();
    project.configure(&json!({
        "capabilities": will_rename(),
        "results": {WILL_RENAME: changes(&[(&a, replace(0, 8, 11, "../lib/b"))])}
    }));
    let servers = servers_for(cx, &project.root);

    let task = plan(cx, &servers, &[step(b.clone(), moved.clone())]);
    let plan = finish(cx, task);
    wait_until(cx, |_| !logged(&project.log, CLOSE).is_empty());

    assert_eq!(plan.warnings, Vec::<String>::new());
    assert_eq!(
        sequence(&project.log, &[OPEN, WILL_RENAME, CLOSE]),
        [OPEN, WILL_RENAME, CLOSE]
    );
    let shown = &params(&project.log, OPEN)[0]["textDocument"];
    assert_eq!(shown["uri"], uri_of(&b));
    assert_eq!(shown["text"], "export {};\n");
    assert_eq!(
        params(&project.log, CLOSE)[0]["textDocument"]["uri"],
        uri_of(&b)
    );
    assert_eq!(
        params(&project.log, WILL_RENAME)[0]["files"],
        json!([{"oldUri": uri_of(&b), "newUri": uri_of(&moved)}])
    );
    // 尋ねるだけで、ディスクは変えない。
    assert!(b.exists());
    assert_eq!(read(&a), "import \"./b\";\n");
    apply(plan.edit);
    assert_eq!(read(&a), "import \"../lib/b\";\n");
    assert!(moved.exists() && !b.exists());
}

#[gpui_kit::test]
fn files_moved_together_are_asked_one_by_one_and_merged(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    let (a, b) = (project.root.join("src/a.ts"), project.root.join("src/b.ts"));
    write(&a, "import \"./b\";\n");
    write(&b, "import \"./a\";\n");
    fs::create_dir(project.root.join("src/lib")).unwrap();
    project.configure(&json!({
        "capabilities": will_rename(),
        "answers": {WILL_RENAME: [
            changes(&[
                (&a, replace(0, 8, 11, "../b")),
                (&b, replace(0, 8, 11, "./lib/a"))
            ]),
            changes(&[
                (&b, replace(0, 8, 11, "../a")),
                (&a, replace(0, 8, 11, "./lib/b"))
            ])
        ]}
    }));
    let servers = servers_for(cx, &project.root);
    let (new_a, new_b) = (
        project.root.join("src/lib/a.ts"),
        project.root.join("src/lib/b.ts"),
    );

    let task = plan(
        cx,
        &servers,
        &[
            step(a.clone(), new_a.clone()),
            step(b.clone(), new_b.clone()),
        ],
    );
    let plan = finish(cx, task);
    wait_until(cx, |_| !logged(&project.log, CLOSE).is_empty());

    assert_eq!(plan.warnings, Vec::<String>::new());
    assert_eq!(params(&project.log, WILL_RENAME).len(), 2);
    // 同じディレクトリのファイルは、1 つ見せれば足りる。
    assert_eq!(logged(&project.log, OPEN).len(), 1);
    assert_eq!(logged(&project.log, CLOSE).len(), 1);
    apply(plan.edit);
    assert_eq!(read(&new_a), "import \"./b\";\n");
    assert_eq!(read(&new_b), "import \"./a\";\n");
}

#[gpui_kit::test]
async fn an_already_open_file_is_neither_reopened_nor_closed_for_a_move(cx: &mut TestAppContext) {
    let project = typescript(
        "export {};\n",
        &json!({"capabilities": will_rename(), "results": {WILL_RENAME: null}}),
    );
    let window = open_window(cx).await;
    let servers = servers_for(cx, &project.root);
    let _editor = open(cx, window, &servers, &project.file);
    wait_until(cx, |_| !logged(&project.log, OPEN).is_empty());

    let to = project.root.join("src/renamed.ts");
    let task = plan(cx, &servers, &[step(project.file.clone(), to)]);
    let plan = finish(cx, task);

    assert_eq!(plan.warnings, Vec::<String>::new());
    assert_eq!(logged(&project.log, OPEN).len(), 1);
    assert_eq!(logged(&project.log, CLOSE), Vec::<Value>::new());
}

#[gpui_kit::test]
fn a_server_without_will_rename_is_asked_through_its_tsserver(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    let (a, b) = (project.root.join("src/a.ts"), project.root.join("src/b.ts"));
    let to = project.root.join("src/c.ts");
    write(&a, "x\n/* 😀 */ import \"./b\";\n");
    write(&b, "export {};\n");
    // 行も列も 1 から数える。列は UTF-16。
    project.configure(&json!({"results": {EXECUTE: {"body": [{
        "fileName": a,
        "textChanges": [{
            "start": {"line": 2, "offset": 18},
            "end": {"line": 2, "offset": 21},
            "newText": "./c"
        }]
    }]}}}));
    let servers = servers_for(cx, &project.root);

    let task = plan(cx, &servers, &[step(b.clone(), to.clone())]);
    let plan = finish(cx, task);

    assert_eq!(plan.warnings, Vec::<String>::new());
    assert_eq!(params(&project.log, WILL_RENAME), Vec::<Value>::new());
    let asked = &params(&project.log, EXECUTE)[0];
    assert_eq!(asked["command"], "typescript.tsserverRequest");
    assert_eq!(
        asked["arguments"],
        json!(["getEditsForFileRename", {"oldFilePath": b, "newFilePath": to}])
    );
    apply(plan.edit);
    assert_eq!(read(&a), "x\n/* 😀 */ import \"./c\";\n");
}

#[gpui_kit::test]
fn a_failed_question_leaves_a_plan_that_only_moves_and_says_why(cx: &mut TestAppContext) {
    let project = typescript(
        "export {};\n",
        &json!({
            "capabilities": will_rename(),
            "results": {WILL_RENAME: failure("broken project")}
        }),
    );
    let servers = servers_for(cx, &project.root);
    let moves = [step(project.file.clone(), project.root.join("src/b.ts"))];

    let task = plan(cx, &servers, &moves);
    let plan = finish(cx, task);
    wait_until(cx, |_| !logged(&project.log, CLOSE).is_empty());

    assert_eq!(plan.warnings.len(), 1);
    assert!(plan.warnings[0].starts_with("TypeScript: "));
    assert!(plan.warnings[0].contains("broken project"));
    assert_eq!(plan.edit.renames(), moves);
    assert_eq!(plan.edit.paths().count(), 0);
}

#[gpui_kit::test]
fn an_edit_outside_the_project_is_not_planned(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    let outside = project.root.parent().unwrap().join("outside.ts");
    project.configure(&json!({
        "capabilities": will_rename(),
        "results": {WILL_RENAME: changes(&[
            (&project.file, replace(0, 0, 0, "x")),
            (&outside, replace(0, 0, 0, "x"))
        ])}
    }));
    let servers = servers_for(cx, &project.root);
    let moves = [step(project.file.clone(), project.root.join("src/b.ts"))];

    let task = plan(cx, &servers, &moves);
    let plan = finish(cx, task);

    assert!(
        plan.warnings[0].contains("プロジェクトの外"),
        "{:?}",
        plan.warnings
    );
    assert_eq!(plan.edit.paths().count(), 0);
}

#[gpui_kit::test]
async fn editing_an_importer_while_a_move_is_asked_about_drops_the_edits(cx: &mut TestAppContext) {
    let project = project("7.1.2");
    let b = project.root.join("src/b.ts");
    write(&b, "export {};\n");
    let held = project.root.join("answer.hold");
    fs::write(&held, "").unwrap();
    project.configure(&json!({
        "capabilities": will_rename(),
        "results": {WILL_RENAME: changes(&[(&project.file, replace(0, 0, 3, "var"))])},
        "holdAnswer": {WILL_RENAME: held}
    }));
    let window = open_window(cx).await;
    let servers = servers_for(cx, &project.root);
    let editor = open(cx, window, &servers, &project.file);
    wait_until(cx, |_| !logged(&project.log, OPEN).is_empty());

    let task = plan(cx, &servers, &[step(b, project.root.join("src/c.ts"))]);
    wait_until(cx, |_| !params(&project.log, WILL_RENAME).is_empty());
    insert(cx, window, &editor, (0, 10));
    fs::remove_file(&held).unwrap();
    let plan = finish(cx, task);

    assert!(
        plan.warnings[0].contains("編集されました"),
        "{:?}",
        plan.warnings
    );
    assert_eq!(plan.edit.paths().count(), 0);
}

/// 偽の rust-analyzer を置いたプロジェクトと、そのログ。
fn rust(config: impl FnOnce(&Path) -> Value) -> (Fixture, PathBuf) {
    let fixture = Fixture::empty();
    write(&fixture.root.join("src/lib.rs"), "mod a;\n");
    write(&fixture.root.join("src/a.rs"), "");
    let log = fixture.root.with_file_name("rust.log");
    script(
        &fixture.bin.join("rust-analyzer"),
        &log,
        &config(&fixture.root),
    );
    (fixture, log)
}

#[gpui_kit::test]
fn rust_analyzer_is_asked_about_renaming_a_module_file(cx: &mut TestAppContext) {
    let (fixture, log) = rust(|root| {
        json!({"results": {WILL_RENAME: changes(&[
            (&root.join("src/lib.rs"), replace(0, 4, 5, "b"))
        ])}})
    });
    let session = fixture.start(cx);
    let (from, to) = (fixture.root.join("src/a.rs"), fixture.root.join("src/b.rs"));

    let task = plan(cx, &session.servers, &[step(from, to.clone())]);
    let plan = finish(cx, task);

    assert_eq!(plan.warnings, Vec::<String>::new());
    assert_eq!(params(&log, WILL_RENAME).len(), 1);
    apply(plan.edit);
    assert_eq!(read(&fixture.root.join("src/lib.rs")), "mod b;\n");
    assert!(to.exists());
}

#[gpui_kit::test]
fn moving_a_rust_file_to_another_directory_only_warns(cx: &mut TestAppContext) {
    let (fixture, log) = rust(|_| json!({}));
    let session = fixture.start(cx);
    let moves = [step(
        fixture.root.join("src/a.rs"),
        fixture.root.join("src/sub/a.rs"),
    )];

    let task = plan(cx, &session.servers, &moves);
    let plan = finish(cx, task);

    assert_eq!(plan.warnings.len(), 1);
    assert!(
        plan.warnings[0].contains("別のディレクトリへの移動"),
        "{:?}",
        plan.warnings
    );
    assert_eq!(plan.edit.renames(), moves);
    assert_eq!(plan.edit.paths().count(), 0);
    // 尋ねるものがないので、起動もしない。
    assert!(!log.exists());
}

#[gpui_kit::test]
async fn renaming_a_rust_module_symbol_also_asks_for_the_references(cx: &mut TestAppContext) {
    let (fixture, log) = rust(|root| {
        let uri = |name: &str| uri_of(&root.join(name));
        json!({"results": {
            RENAME: {"documentChanges": [
                {"kind": "rename", "oldUri": uri("src/a.rs"), "newUri": uri("src/b.rs")}
            ]},
            WILL_RENAME: changes(&[(&root.join("src/lib.rs"), replace(0, 4, 5, "b"))])
        }})
    });
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let lib = fixture.root.join("src/lib.rs");
    let editor = session.open(cx, window, &lib, "mod a;\n");

    let task = ask_rename(cx, window, &session.servers, &editor, (0, 4), "b");
    let edit = finish(cx, task).unwrap();

    assert_eq!(params(&log, WILL_RENAME).len(), 1);
    apply(edit);
    assert_eq!(read(&lib), "mod b;\n");
    assert!(fixture.root.join("src/b.rs").exists());
}

#[gpui_kit::test]
fn without_a_server_the_plan_only_moves_and_warns_for_each_language(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let moves: Vec<Move> = [
        ("a.ts", "export {};\n"),
        ("a.rs", ""),
        ("A.php", "<?php\nnamespace App;\nclass A {}\n"),
    ]
    .into_iter()
    .map(|(name, text)| {
        let from = fixture.root.join(name);
        write(&from, text);
        step(from, fixture.root.join(format!("new-{name}")))
    })
    .collect();
    let session = fixture.start(cx);

    let task = plan(cx, &session.servers, &moves);
    let plan = finish(cx, task);

    let languages: Vec<_> = plan
        .warnings
        .iter()
        .filter_map(|warning| warning.split_once(':'))
        .map(|(language, _)| language)
        .collect();
    assert_eq!(languages, ["TypeScript", "Rust", "PHP"]);
    assert_eq!(plan.edit.renames(), moves);
    assert_eq!(plan.edit.paths().count(), 0);
    // 使えないサーバーは、ダウンロードを尋ねる。
    assert!(session.count(|seen| matches!(seen, Seen::Offer(_))) > 0);
}

#[gpui_kit::test]
fn a_php_directory_is_asked_about_as_it_is_before_it_moves(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let user = fixture.root.join("app/User.php");
    let index = fixture.root.join("index.php");
    write(&user, "<?php\nnamespace App;\nclass User {}\n");
    write(&fixture.root.join("app/helpers.php"), "<?php\n");
    write(&index, "<?php\nuse App\\User;\n");
    // 答えは、移す前のパスで書かれる。
    fixture.install_php_server(&json!({"results": {WILL_RENAME: changes(&[
        (&index, replace(1, 4, 12, "Domain\\User")),
        (&user, replace(1, 10, 13, "Domain"))
    ])}}));
    let session = fixture.start(cx);
    let (app, domain) = (fixture.root.join("app"), fixture.root.join("domain"));

    let task = plan(cx, &session.servers, &[step(app.clone(), domain.clone())]);
    let plan = finish(cx, task);

    assert_eq!(plan.warnings, Vec::<String>::new());
    let asked = params(&fixture.php_log, WILL_RENAME);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0]["files"],
        json!([{"oldUri": uri_of(&app), "newUri": uri_of(&domain)}])
    );
    // 尋ねるだけで、ディスクは変えない。
    assert!(user.exists() && !domain.exists());
    apply(plan.edit);
    assert_eq!(read(&index), "<?php\nuse Domain\\User;\n");
    assert_eq!(
        read(&domain.join("User.php")),
        "<?php\nnamespace Domain;\nclass User {}\n"
    );
    assert!(!app.exists());
}

#[gpui_kit::test]
fn php_files_moved_together_are_asked_about_in_one_request(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let root = &fixture.root;
    for (name, text) in [
        ("A.php", "<?php\n"),
        ("sub/B.php", "<?php\n"),
        ("sub/C.php", "<?php\n"),
        ("notes.txt", ""),
        ("home.blade.php", "<div>\n"),
    ] {
        write(&root.join(name), text);
    }
    fixture.install_php_server(&json!({"results": {WILL_RENAME: null}}));
    let session = fixture.start(cx);
    let moves = ["A.php", "sub", "notes.txt", "home.blade.php"]
        .map(|name| step(root.join(name), root.join("lib").join(name)));

    let task = plan(cx, &session.servers, &moves);
    let plan = finish(cx, task);

    assert_eq!(plan.warnings, Vec::<String>::new());
    assert_eq!(plan.edit.renames(), moves);
    let asked = params(&fixture.php_log, WILL_RENAME);
    assert_eq!(asked.len(), 1);
    // PHP のファイルを含むものだけを、移すものの単位で渡す。
    let expected: Vec<Value> = moves[..2]
        .iter()
        .map(|step| json!({"oldUri": uri_of(&step.from), "newUri": uri_of(&step.to)}))
        .collect();
    assert_eq!(asked[0]["files"], Value::Array(expected));
}

#[gpui_kit::test]
fn moving_only_blade_files_asks_nothing(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let from = fixture.root.join("views/home.blade.php");
    write(&from, "<div>\n");
    fixture.install_php_server(&json!({}));
    let session = fixture.start(cx);
    let moves = [
        step(from.clone(), fixture.root.join("views/top.blade.php")),
        step(fixture.root.join("views"), fixture.root.join("templates")),
    ];

    for step in moves {
        let task = plan(cx, &session.servers, std::slice::from_ref(&step));
        let plan = finish(cx, task);

        assert_eq!(plan.warnings, Vec::<String>::new());
        assert_eq!(plan.edit.renames(), [step]);
        assert_eq!(plan.edit.paths().count(), 0);
    }
    // 尋ねるものがないので、起動もしない。
    assert!(!fixture.php_log.exists());
}

#[gpui_kit::test]
fn a_failed_question_about_php_files_leaves_a_plan_that_only_moves(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let from = fixture.root.join("A.php");
    write(&from, "<?php\n");
    fixture.install_php_server(&json!({"results": {WILL_RENAME: failure("indexing failed")}}));
    let session = fixture.start(cx);
    let moves = [step(from, fixture.root.join("B.php"))];

    let task = plan(cx, &session.servers, &moves);
    let plan = finish(cx, task);

    assert_eq!(plan.warnings.len(), 1);
    assert!(plan.warnings[0].starts_with("PHP: "), "{:?}", plan.warnings);
    assert!(
        plan.warnings[0].contains("indexing failed"),
        "{:?}",
        plan.warnings
    );
    assert_eq!(plan.edit.renames(), moves);
    assert_eq!(plan.edit.paths().count(), 0);
}

/// php-taso-lsp に `a.php` を見せたプロジェクト。
fn php(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    config: impl FnOnce(&Path) -> Value,
) -> (Fixture, Session, Entity<EditorState>) {
    let fixture = Fixture::empty();
    let file = fixture.root.join("a.php");
    let text = "<?php\nnamespace App;\n$count = 1;\n";
    write(&file, text);
    fixture.install_php_server(&config(&file));
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &file, text);
    // 時計を進めずに待つ。
    test_wait::wait_until(cx, |_| !opened(&fixture.php_log).is_empty());
    (fixture, session, editor)
}

#[gpui_kit::test]
async fn a_move_of_php_files_is_asked_about_as_soon_as_the_server_runs(cx: &mut TestAppContext) {
    let window = open_window(cx).await;
    let (fixture, session, _editor) = php(cx, window, |_| json!({"results": {WILL_RENAME: null}}));
    let (from, to) = (fixture.root.join("a.php"), fixture.root.join("b.php"));

    let task = plan(cx, &session.servers, &[step(from, to)]);
    // 索引を作り始めるのを待つ猶予はないので、時計を進めなくても尋ねる。
    test_wait::wait_until(cx, |_| task.is_ready());

    assert_eq!(params(&fixture.php_log, WILL_RENAME).len(), 1);
}

#[gpui_kit::test]
async fn a_php_rename_waits_while_the_index_is_built(cx: &mut TestAppContext) {
    let window = open_window(cx).await;
    let (fixture, session, editor) = php(cx, window, |file| {
        json!({
            "results": {RENAME: changes(&[(file, replace(2, 1, 6, "total"))])},
            "send": {
                "textDocument/didOpen": [[begin("index", "Indexing workspace")]],
                SAVE: [[end("index")]]
            }
        })
    });
    let log = &fixture.php_log;
    wait_until(cx, |cx| !preparing(cx, &session).is_empty());

    let task = ask_rename(cx, window, &session.servers, &editor, (2, 2), "total");
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert!(!task.is_ready());
    // 保存の知らせより前に送ったものは、ログでも前に並ぶ。
    session.saved(cx, &editor);
    let edit = finish(cx, task).unwrap();

    assert_eq!(sequence(log, &[SAVE, RENAME]), [SAVE, RENAME]);
    assert_eq!(edit.paths().count(), 1);
}

#[gpui_kit::test]
async fn rust_analyzer_is_asked_only_once_it_could_have_reported_loading(cx: &mut TestAppContext) {
    let (fixture, log) = rust(|_| json!({"results": {WILL_RENAME: null}}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("src/lib.rs"), "mod a;\n");
    // 時計を進めずに待つ。
    test_wait::wait_until(cx, |_| !opened(&log).is_empty());
    let src = fixture.root.join("src");

    let task = plan(
        cx,
        &session.servers,
        &[step(src.join("a.rs"), src.join("b.rs"))],
    );
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(2900));
    cx.run_until_parked();
    assert!(!task.is_ready());
    assert_eq!(params(&log, WILL_RENAME), Vec::<Value>::new());

    cx.executor().advance_clock(Duration::from_millis(200));
    test_wait::wait_until(cx, |_| task.is_ready());
    assert_eq!(params(&log, WILL_RENAME).len(), 1);
}

#[gpui_kit::test]
fn the_module_directory_is_asked_about_with_its_module_file(cx: &mut TestAppContext) {
    let (fixture, log) = rust(|_| json!({"results": {WILL_RENAME: null}}));
    write(&fixture.root.join("src/a/child.rs"), "");
    let session = fixture.start(cx);
    let src = fixture.root.join("src");

    let task = plan(
        cx,
        &session.servers,
        &[step(src.join("a.rs"), src.join("b.rs"))],
    );
    let plan = finish(cx, task);

    assert_eq!(plan.warnings, Vec::<String>::new());
    assert_eq!(
        params(&log, WILL_RENAME)[0]["files"],
        json!([
            {"oldUri": uri_of(&src.join("a")), "newUri": uri_of(&src.join("b"))},
            {"oldUri": uri_of(&src.join("a.rs")), "newUri": uri_of(&src.join("b.rs"))}
        ])
    );
    apply(plan.edit);
    assert!(src.join("b/child.rs").exists() && src.join("b.rs").exists());
}

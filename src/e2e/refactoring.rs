//! 名前の変更と、移したファイルへの参照の書き換えを、画面から行う流れ。
//!
//! 言語サーバーは、`node_modules` に置いた偽の TypeScript サーバー
//! （`lsp::tests::fake_language_server`）を動かす。

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext};
use serde_json::{Value, json};

use super::{
    Dir, Win, keep_restricted, open_trusted, secondary, start, wait_for, wait_for_project_window,
};
use crate::lsp::tests::{FakePhpServer, Project, logged, project};
use crate::test_wait;
use crate::windows;
use crate::workbench::tests::language_servers;

/// 偽のサーバーを置き、`src/main.ts` と `src/lib.ts` があるプロジェクト。
fn typescript(main: &str, lib: &str) -> (Project, PathBuf) {
    let project = project("7.1.2");
    fs::write(&project.file, main).expect("write main.ts");
    let lib_path = project.root.join("src/lib.ts");
    fs::write(&lib_path, lib).expect("write lib.ts");
    (project, lib_path)
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn row(path: &Path) -> String {
    path.display().to_string()
}

fn tab(path: &Path) -> String {
    format!("close:{}", path.display())
}

/// ツリーでファイルを開き、エディタに中身が出るまで待つ。
#[track_caller]
fn open_file(cx: &mut TestAppContext, window: Win, path: &Path) {
    window.double_click(cx, &row(path));
    window.wait(cx, &tab(path));
    window.wait_editor(cx, &read(path));
}

/// 名前を尋ねるダイアログに `name` を入れて、確定する。
#[track_caller]
fn answer_name(cx: &mut TestAppContext, window: Win, name: &str) {
    window.wait(cx, "ok");
    window.input(cx, name);
    window.press(cx, "enter");
    window.wait_dialog_closed(cx, "ok");
}

/// 通知の一覧に、`text` を含むものが出るまで待つ。一覧を開いたままにする。
#[track_caller]
pub(super) fn wait_notice(cx: &mut TestAppContext, window: Win, text: &str) {
    wait_for(cx, "知らせ", |cx| {
        window.frame(cx, |window, cx| !window.notifications(cx).is_empty())
    });
    if !window.tool_open(cx, "notifications") {
        window.toggle_tool(cx, "notifications");
    }
    wait_for(cx, &format!("「{text}」の知らせ"), |cx| {
        window.frame(cx, |window, _| {
            (0u64..10).any(|ix| {
                window
                    .try_find(ElementId::from(("notification", ix)))
                    .and_then(|element| element.label().map(|label| label.contains(text)))
                    .unwrap_or(false)
            })
        })
    });
}

fn uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn replace(line: u32, start: u32, end: u32, text: &str) -> Value {
    json!({
        "range": {
            "start": {"line": line, "character": start},
            "end": {"line": line, "character": end}
        },
        "newText": text
    })
}

/// vtsls の中の tsserver の形の、1 ファイル分の編集。行も列も 1 から数える。
fn ts_edit(path: &Path, start: u32, end: u32, text: &str) -> Value {
    json!({
        "fileName": path,
        "textChanges": [{
            "start": {"line": 1, "offset": start},
            "end": {"line": 1, "offset": end},
            "newText": text
        }]
    })
}

const MAIN: &str = "greet();\nimport { greet } from \"./lib\";\n";
const LIB: &str = "export function greet() {}\n";

#[gpui_kit::test]
fn renaming_a_symbol_in_the_editor_rewrites_files_and_the_tree_undoes_it(cx: &mut TestAppContext) {
    let (project, lib) = typescript(MAIN, LIB);
    let main = project.file.clone();
    let mut changes = serde_json::Map::new();
    changes.insert(
        uri(&main),
        json!([replace(0, 0, 5, "hello"), replace(1, 9, 14, "hello")]),
    );
    changes.insert(uri(&lib), json!([replace(0, 16, 21, "hello")]));
    project.configure(&json!({"results": {"textDocument/rename": {"changes": changes}}}));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &row(&project.root.join("src")));
    open_file(cx, window, &main);

    window.press(cx, "f2");
    answer_name(cx, window, "hello");

    let renamed = "hello();\nimport { hello } from \"./lib\";\n";
    wait_for(cx, "書き換え", |_| {
        read(&main) == renamed && read(&lib) == "export function hello() {}\n"
    });
    window.wait_editor(cx, renamed);
    // 開いていないファイルは、タブを増やさない。
    assert!(!window.has(cx, &tab(&lib)));
    assert_eq!(
        logged(&project.log, "textDocument/rename")[0]["params"]["newName"],
        "hello"
    );
    wait_notice(cx, window, "2 個のファイルを書き換えました");

    window.press(cx, "alt-f1");
    window.press(cx, &secondary("z"));

    wait_for(cx, "取り消し", |_| {
        read(&main) == MAIN && read(&lib) == LIB
    });
    window.press(cx, "enter");
    window.wait_editor(cx, MAIN);
}

/// 名前を変えられるかを先に尋ねられるサーバーの設定。`first` は 1 回目の答えで、2 回目は変えられる。
fn preparing(first: &Value) -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "renameProvider": {"prepareProvider": true}
        },
        "answers": {PREPARE: [first, {
            "start": {"line": 0, "character": 0},
            "end": {"line": 0, "character": 5}
        }]}
    })
}

const PREPARE: &str = "textDocument/prepareRename";

#[gpui_kit::test]
fn a_name_that_cannot_be_changed_is_refused_before_asking_for_a_new_one(cx: &mut TestAppContext) {
    let (project, _) = typescript(MAIN, LIB);
    project.configure(&preparing(
        &json!({"error": {"code": -32803, "message": "a column of the database"}}),
    ));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &row(&project.root.join("src")));
    open_file(cx, window, &project.file);
    wait_for(cx, "サーバーの起動", |_| {
        !logged(&project.log, "textDocument/didOpen").is_empty()
    });

    window.press(cx, "f2");
    wait_notice(cx, window, "a column of the database");
    assert!(!window.has(cx, "ok"));

    window.press(cx, "f2");
    window.wait(cx, "ok");
    assert_eq!(logged(&project.log, PREPARE).len(), 2);
}

/// `prepareRename` の答えを、返すファイルがある間は待たせるサーバーで、`src/main.ts` を開く。
fn open_with_held_answer(cx: &mut TestAppContext, data: &Dir, project: &Project) -> (Win, PathBuf) {
    let held = project.root.join("answer.hold");
    fs::write(&held, "").expect("hold the answer");
    let mut config = preparing(&json!({
        "start": {"line": 0, "character": 0},
        "end": {"line": 0, "character": 5}
    }));
    config["holdAnswer"] = json!({PREPARE: held});
    project.configure(&config);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &row(&project.root.join("src")));
    open_file(cx, window, &project.file);
    wait_for(cx, "サーバーの起動", |_| {
        !logged(&project.log, "textDocument/didOpen").is_empty()
    });
    window.press(cx, "f2");
    wait_for(cx, "問い合わせ", |_| {
        logged(&project.log, PREPARE).len() == 1
    });
    assert!(!window.has(cx, "ok"));
    (window, held)
}

#[gpui_kit::test]
fn the_answer_for_a_tab_that_was_left_opens_no_dialog(cx: &mut TestAppContext) {
    let (project, lib) = typescript(MAIN, LIB);
    let data = Dir::empty();
    let (window, held) = open_with_held_answer(cx, &data, &project);

    open_file(cx, window, &lib);
    fs::remove_file(&held).expect("release the answer");
    // サーバーは順に答えるので、次に進んだときには、前の答えを書き終えている。
    wait_for(cx, "前の答え", |_| {
        logged(&project.log, "textDocument/didOpen").len() == 2
    });
    assert!(!window.has(cx, "ok"));

    window.press(cx, "f2");
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert_eq!(logged(&project.log, PREPARE).len(), 2);
}

#[gpui_kit::test]
fn asking_twice_cancels_the_first_and_opens_one_dialog(cx: &mut TestAppContext) {
    let (project, _) = typescript(MAIN, LIB);
    let data = Dir::empty();
    let (window, held) = open_with_held_answer(cx, &data, &project);

    window.press(cx, "f2");
    fs::remove_file(&held).expect("release the answer");
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");

    let first = logged(&project.log, PREPARE)[0]["id"].clone();
    wait_for(cx, "取りやめ", |_| {
        logged(&project.log, "$/cancelRequest")
            .iter()
            .any(|cancel| cancel["params"]["id"] == first)
    });
}

#[gpui_kit::test]
fn renaming_a_file_in_the_tree_rewrites_imports_and_one_undo_restores_both(
    cx: &mut TestAppContext,
) {
    let main_before = "import \"./lib\";\n";
    let lib_before = "// lib\n";
    let (project, lib) = typescript(main_before, lib_before);
    let main = project.file.clone();
    let util = project.root.join("src/util.ts");
    project.configure(&json!({"results": {"workspace/executeCommand": {"body": [
        ts_edit(&main, 9, 14, "./util"),
        ts_edit(&lib, 4, 7, "util")
    ]}}}));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &row(&project.root.join("src")));
    open_file(cx, window, &main);
    open_file(cx, window, &lib);

    window.press(cx, "alt-f1");
    window.press(cx, "f2");
    answer_name(cx, window, "util");

    let main_after = "import \"./util\";\n";
    window.wait(cx, &tab(&util));
    window.wait_gone(cx, &tab(&lib));
    wait_for(cx, "書き換え", |_| {
        read(&main) == main_after && read(&util) == "// util\n"
    });
    assert!(!lib.exists());
    wait_notice(cx, window, "2 個のファイルの参照を書き換えました");
    // 開いているタブの中身も追従する。
    open_file(cx, window, &util);
    window.wait_editor(cx, "// util\n");
    open_file(cx, window, &main);
    window.wait_editor(cx, main_after);

    window.press(cx, "alt-f1");
    window.press(cx, &secondary("z"));

    wait_for(cx, "取り消し", |_| {
        read(&main) == main_before && read(&lib) == lib_before && !util.exists()
    });
    window.wait(cx, &tab(&lib));
    window.wait_gone(cx, &tab(&util));
    // 戻した名前のタブと、書き換えを戻したタブの中身。
    open_file(cx, window, &lib);
    window.wait_editor(cx, lib_before);
    open_file(cx, window, &main);
    window.wait_editor(cx, main_before);
}

#[gpui_kit::test]
fn in_restricted_mode_a_rename_only_moves_the_file(cx: &mut TestAppContext) {
    let main_before = "import \"./lib\";\n";
    let (project, lib) = typescript(main_before, "// lib\n");
    let main = project.file.clone();
    let util = project.root.join("src/util.ts");
    let data = Dir::empty();
    start(cx, &data.path);
    let before = cx.windows();
    cx.update(|cx| windows::open_project(&project.root, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);
    window.click(cx, &row(&project.root.join("src")));
    open_file(cx, window, &main);

    // エディタの名前の変更は使えない。
    window.press(cx, "f2");
    wait_notice(cx, window, "制限モードでは使えません");
    assert!(!window.has(cx, "ok"));

    open_file(cx, window, &lib);
    window.press(cx, "alt-f1");
    window.press(cx, "f2");
    answer_name(cx, window, "util");

    window.wait(cx, &tab(&util));
    wait_for(cx, "名前の変更", |_| util.exists() && !lib.exists());
    assert_eq!(read(&main), main_before);
    assert_eq!(read(&util), "// lib\n");
    // 言語サーバーは起動しない。
    assert!(!project.log.exists());
}

const A: &str = "<?php\nnamespace App;\n";
const B: &str = "<?php\nnamespace App;\n";
const INDEX: &str = "<?php\nuse App\\A;\nuse App\\B;\n";
const NAMESPACE_AFTER: &str = "<?php\nnamespace Dom;\n";
const INDEX_AFTER: &str = "<?php\nuse Dom\\A;\nuse Dom\\B;\n";

/// PHP のプロジェクトを開き、`src` を `domain` に改名すると参照を書き換える偽のサーバーを使わせる。
fn php_project(cx: &mut TestAppContext) -> (Dir, Dir, FakePhpServer, Win) {
    let project = Dir::with_files(&[("src/A.php", A), ("src/B.php", B), ("index.php", INDEX)]);
    // 移す前に尋ねるので、編集は移す前のパスで答える。
    let mut changes = serde_json::Map::new();
    for name in ["src/A.php", "src/B.php"] {
        changes.insert(uri(&project.join(name)), json!([replace(1, 10, 13, "Dom")]));
    }
    changes.insert(
        uri(&project.join("index.php")),
        json!([replace(1, 4, 7, "Dom"), replace(2, 4, 7, "Dom")]),
    );
    let config = json!({"results": {
        "workspace/willRenameFiles": {"changes": changes}
    }});
    open_with_php(cx, project, &config)
}

/// `project` を開き、`config` のとおりにふるまう偽の PHP のサーバーを使わせる。
fn open_with_php(
    cx: &mut TestAppContext,
    project: Dir,
    config: &Value,
) -> (Dir, Dir, FakePhpServer, Win) {
    let php = FakePhpServer::new(config);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| php.serve(servers)));
    (project, data, php, window)
}

fn renamed(project: &Dir) -> bool {
    project.read("domain/A.php") == NAMESPACE_AFTER
        && project.read("domain/B.php") == NAMESPACE_AFTER
        && project.read("index.php") == INDEX_AFTER
}

fn restored(project: &Dir) -> bool {
    project.read("src/A.php") == A
        && project.read("src/B.php") == B
        && project.read("index.php") == INDEX
        && !project.join("domain").exists()
}

#[gpui_kit::test]
fn renaming_a_php_directory_asks_once_and_one_undo_restores_everything(cx: &mut TestAppContext) {
    let (project, _data, php, window) = php_project(cx);

    window.click(cx, &project.row("src"));
    window.wait(cx, &project.row("src/A.php"));
    window.press(cx, "f2");
    answer_name(cx, window, "domain");

    wait_for(cx, "移動と書き換え", |_| renamed(&project));
    assert!(!project.join("src").exists());
    wait_notice(cx, window, "3 個のファイルの参照を書き換えました");
    let asked = logged(php.log(), "workspace/willRenameFiles");
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(
        asked[0]["params"]["files"],
        json!([{
            "oldUri": uri(&project.join("src")),
            "newUri": uri(&project.join("domain"))
        }])
    );

    window.click(cx, &project.row("domain"));
    window.press(cx, &secondary("z"));

    wait_for(cx, "取り消し", |_| restored(&project));
}

/// ツリーの `src` を `domain` に改名する。時計は進めない（ファイルの見張りは、時計が進むまで
/// 知らせをまとめたまま持つ）。
#[track_caller]
fn rename_src_without_advancing(cx: &mut TestAppContext, window: Win, project: &Dir) {
    window.click(cx, &project.row("src"));
    window.press(cx, "f2");
    test_wait::wait_until(cx, |cx| window.has(cx, "ok"));
    window.input(cx, "domain");
    window.press(cx, "enter");
}

#[gpui_kit::test]
fn the_php_server_is_told_about_moved_files_before_it_is_asked_again(cx: &mut TestAppContext) {
    let (project, _data, php, window) = php_project(cx);
    window.wait(cx, &project.row("src"));

    // ここからは時計を進めないので、ファイルの見張りからの知らせは届かない。
    rename_src_without_advancing(cx, window, &project);
    test_wait::wait_until(cx, |_| renamed(&project) && !project.join("src").exists());

    window.click(cx, &project.row("domain"));
    window.press(cx, &secondary("z"));
    test_wait::wait_until(cx, |_| restored(&project));

    rename_src_without_advancing(cx, window, &project);
    let asked = "workspace/willRenameFiles";
    test_wait::wait_until(cx, |_| logged(php.log(), asked).len() == 2);

    // 2 回の問い合わせの間に知らせた変更を、順に並べる。
    let told: Vec<(String, u64)> = read(php.log())
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .skip_while(|message| message["method"] != asked)
        .skip(1)
        .take_while(|message| message["method"] != asked)
        .filter(|message| message["method"] == "workspace/didChangeWatchedFiles")
        .flat_map(|message| message["params"]["changes"].as_array().cloned().unwrap())
        .map(|change| {
            (
                change["uri"].as_str().unwrap().to_owned(),
                change["type"].as_u64().unwrap(),
            )
        })
        .collect();
    let kinds = |name: &str| -> Vec<u64> {
        let uri = uri(&project.join(name));
        told.iter()
            .filter(|(told, _)| *told == uri)
            .map(|(_, kind)| *kind)
            .collect()
    };
    let (created, changed, deleted) = (1, 2, 3);
    // 移したときと、取り消したとき。
    assert_eq!(kinds("src"), [deleted, created], "{told:?}");
    assert_eq!(kinds("domain"), [created, deleted], "{told:?}");
    assert!(kinds("index.php").len() >= 2, "{told:?}");
    assert!(
        kinds("index.php").iter().all(|kind| *kind == changed),
        "{told:?}"
    );

    test_wait::wait_until(cx, |_| renamed(&project));
}

#[gpui_kit::test]
fn a_directory_moved_outside_the_app_is_told_as_the_php_server_registered(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("src/A.php", A), ("src/a.txt", ""), ("index.php", INDEX)]);
    let config = json!({"send": {"initialized": [[{
        "id": "watch",
        "method": "client/registerCapability",
        "params": {"registrations": [{
            "id": "watch",
            "method": "workspace/didChangeWatchedFiles",
            "registerOptions": {"watchers": [
                {"globPattern": "**/*.php"},
                {"globPattern": "**", "kind": 4}
            ]}
        }]}
    }]]}});
    let (project, _data, php, window) = open_with_php(cx, project, &config);
    window.wait(cx, &project.row("index.php"));
    open_file(cx, window, &project.join("index.php"));
    wait_for(cx, "見張りの登録", |_| {
        !logged(php.log(), "$response").is_empty()
    });

    fs::rename(project.join("src"), project.join("domain")).expect("move src");

    let told = || -> Vec<(String, u64)> {
        logged(php.log(), "workspace/didChangeWatchedFiles")
            .iter()
            .flat_map(|message| message["params"]["changes"].as_array().cloned().unwrap())
            .map(|change| {
                (
                    change["uri"].as_str().unwrap().to_owned(),
                    change["type"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    let (changed, deleted) = (2, 3);
    wait_for(cx, "移したディレクトリの知らせ", |_| {
        let told = told();
        told.contains(&(uri(&project.join("domain/A.php")), changed))
            && told.contains(&(uri(&project.join("src")), deleted))
    });
    // 登録していないものは知らせない。
    let told = told();
    assert!(
        !told
            .iter()
            .any(|(uri, _)| uri.ends_with("domain/a.txt") || uri.ends_with("domain")),
        "{told:?}"
    );
}

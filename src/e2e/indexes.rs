//! 言語サーバーの索引を消して作り直す流れ。

use gpui_kit::TestAppContext;
use serde_json::Value;

use super::shortcuts::{open_search, wait_first_result, wait_notice};
use super::{Dir, Win, keep_restricted, open_trusted, start, wait_for, wait_for_project_window};
use crate::lsp::tests::{Project, logged, project as typescript_project};
use crate::windows;

const CLEAR_PROJECT: &str = "このプロジェクトの索引を消して作り直す";
const CLEAR_ALL: &str = "すべての索引を消す…";

const INTELEPHENSE_INDEX: &str = "servers/intelephense/1.18.5/storage/1/data";
const PHPACTOR_STUBS: &str = "servers/phpactor-projects/abc/index/aliases.php";
const INTELEPHENSE: &str = "servers/intelephense/1.18.5/package/package.json";

/// どこでも検索から `name` の操作を行う。
#[track_caller]
fn run(cx: &mut TestAppContext, window: Win, name: &str) {
    open_search(cx, window);
    window.input(cx, name);
    wait_first_result(cx, window, name);
    window.press(cx, "enter");
    window.wait_gone(cx, "command");
}

/// `project` を開き、言語サーバーにファイルを見せる。
#[track_caller]
fn open_served(cx: &mut TestAppContext, project: &Project) -> Win {
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.click(cx, &project.file.display().to_string());
    wait_opened(cx, project, 1);
    window
}

#[track_caller]
fn wait_opened(cx: &mut TestAppContext, project: &Project, times: usize) {
    wait_for(
        cx,
        &format!("言語サーバーがファイルを {times} 回開くの"),
        |_| logged(&project.log, "textDocument/didOpen").len() == times,
    );
}

fn data_with_old_indexes() -> Dir {
    Dir::with_files(&[
        (INTELEPHENSE_INDEX, "0123456789"),
        (PHPACTOR_STUBS, "<?php"),
        (INTELEPHENSE, "{}"),
    ])
}

#[gpui_kit::test]
fn clearing_all_indexes_shows_them_and_restarts_the_servers_of_every_project(
    cx: &mut TestAppContext,
) {
    let (first, second) = (typescript_project("7.1.2"), typescript_project("7.1.2"));
    let data = data_with_old_indexes();
    start(cx, &data.path);
    open_served(cx, &first);
    let window = open_served(cx, &second);

    run(cx, window, CLEAR_ALL);
    window.wait_for_label(cx, "Intelephense の索引、10 バイト");
    window.wait_for_label(cx, "Phpactor の索引に足した定義、5 バイト");
    // 確かめるまでは、何も消さず、止めない。
    assert!(data.join(INTELEPHENSE_INDEX).exists());
    assert_eq!(logged(&second.log, "exit"), [] as [Value; 0]);
    window.click(cx, "clear-indexes");
    window.wait_dialog_closed(cx, "clear-indexes");

    wait_opened(cx, &first, 2);
    wait_opened(cx, &second, 2);
    for project in [&first, &second] {
        assert_eq!(logged(&project.log, "exit").len(), 1);
    }
    assert!(!data.join("servers/intelephense/1.18.5/storage").exists());
    assert!(!data.join("servers/phpactor-projects").exists());
    assert_eq!(data.read(INTELEPHENSE), "{}");
    wait_notice(cx, window, "15 バイト を消し");
}

#[gpui_kit::test]
fn cancelling_leaves_the_indexes_and_the_servers(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    let data = data_with_old_indexes();
    start(cx, &data.path);
    let window = open_served(cx, &project);

    run(cx, window, CLEAR_ALL);
    window.wait(cx, "clear-indexes");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "clear-indexes");

    assert_eq!(data.read(INTELEPHENSE_INDEX), "0123456789");
    assert_eq!(data.read(PHPACTOR_STUBS), "<?php");
    assert_eq!(logged(&project.log, "exit"), [] as [Value; 0]);
}

#[gpui_kit::test]
fn clearing_the_indexes_of_a_project_leaves_the_other_project_alone(cx: &mut TestAppContext) {
    let (other, project) = (typescript_project("7.1.2"), typescript_project("7.1.2"));
    let data = data_with_old_indexes();
    start(cx, &data.path);
    open_served(cx, &other);
    let window = open_served(cx, &project);

    run(cx, window, CLEAR_PROJECT);

    wait_opened(cx, &project, 2);
    assert_eq!(logged(&project.log, "exit").len(), 1);
    assert_eq!(logged(&other.log, "exit"), [] as [Value; 0]);
    assert_eq!(data.read(INTELEPHENSE_INDEX), "0123456789");
}

#[gpui_kit::test]
fn restricted_mode_tells_why_there_is_no_index_to_rebuild(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.ts", "")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);

    run(cx, window, CLEAR_PROJECT);

    wait_notice(cx, window, "制限モードでは言語サーバーが動かない");
}

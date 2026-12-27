//! GraphQL の設定を開き、確かめてからリモートのスキーマを取得する流れ。サーバーは偽物。

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
use gpui_kit::{MouseButton, TestAppContext};

use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, placed, secondary, start, wait_for,
    wait_for_project_window,
};
use crate::graphql_schemas::test_server::{Reply, TestServer};
use crate::windows;

const CONFIG: &str = ".graphqlrc.yml";
const BAR: &str = "graphql-schema-bar";
const FETCH: &str = "fetch-graphql-schema";

/// 外部ファイルに置かれたファイル。
fn fetched(data: &Dir, project: &Dir) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(placed(data, project, "")) else {
        return Vec::new();
    };
    entries.map(|entry| entry.unwrap().path()).collect()
}

/// `dir` の下の、すべてのファイル。
fn all_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            files.extend(all_files(&entry.path()));
        } else {
            files.push(entry.path());
        }
    }
    files
}

#[track_caller]
fn open_dialog(cx: &mut TestAppContext, window: Win) {
    window.click(cx, FETCH);
    window.wait(cx, "ok");
}

/// ラベル `label` の要素をクリックする。
#[track_caller]
fn click_label(cx: &mut TestAppContext, window: Win, label: &str) {
    window.wait_for_label(cx, label);
    window.frame(cx, |window, cx| {
        let center = window.find_by_label(label).bounds().center();
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_schema_is_fetched_only_after_confirming_and_is_replaced_the_next_time(
    cx: &mut TestAppContext,
) {
    let server = TestServer::start(Reply::schema("First"));
    let url = server.url("/graphql");
    let config = format!("schema: {url}\n");
    let project = Dir::with_files(&[(CONFIG, &config)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, CONFIG);

    window.wait_label(cx, BAR, &format!("GraphQL スキーマ: {url}（未取得）"));
    assert_eq!(server.connections(), 0);
    open_dialog(cx, window);
    assert_eq!(server.connections(), 0);
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert_eq!(server.connections(), 0);
    assert_eq!(fetched(&data, &project), Vec::<PathBuf>::new());

    open_dialog(cx, window);
    assert_eq!(server.connections(), 0);
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "取得の時刻", |cx| {
        let label = window.label(cx, BAR).unwrap_or_default();
        label.starts_with(&format!("GraphQL スキーマ: {url}（")) && label.ends_with(" に取得）")
    });
    assert_eq!(server.connections(), 1);
    let files = fetched(&data, &project);
    let [file] = &files[..] else {
        panic!("{files:?}");
    };
    assert!(fs::read_to_string(file).unwrap().contains("First"));

    server.set_reply(Reply::schema("Second"));
    open_dialog(cx, window);
    assert_eq!(server.connections(), 1);
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "スキーマの置き換え", |_| {
        fs::read_to_string(file).unwrap().contains("Second")
    });
    assert_eq!(server.connections(), 2);
    assert_eq!(fetched(&data, &project), files);
}

#[gpui_kit::test]
fn restricted_mode_offers_no_fetch(cx: &mut TestAppContext) {
    let server = TestServer::start(Reply::schema("Query"));
    let config = format!("schema: {}\n", server.url("/graphql"));
    let project = Dir::with_files(&[(CONFIG, &config)]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);

    open_file(cx, window, &project, CONFIG);
    cx.run_until_parked();

    assert!(!window.has(cx, BAR));
    assert!(!window.has(cx, FETCH));
    assert_eq!(server.connections(), 0);
}

#[gpui_kit::test]
fn a_missing_variable_is_asked_for_and_its_value_is_not_saved(cx: &mut TestAppContext) {
    // ほかと衝突せず、設定されていない名前。
    const VARIABLE: &str = "TASO_E2E_UNSET_GRAPHQL_TOKEN_7F3A";
    const TOKEN: &str = "tok3n-9c1e5b";
    assert!(std::env::var_os(VARIABLE).is_none());
    let server = TestServer::start(Reply::schema("Query"));
    let config = format!(
        "schema:\n  - {}:\n      headers:\n        Authorization: Bearer ${{{VARIABLE}}}\n",
        server.url("/graphql")
    );
    let project = Dir::with_files(&[(CONFIG, &config)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, CONFIG);

    open_dialog(cx, window);
    window.click(cx, "ok");
    cx.run_until_parked();
    assert!(window.has(cx, "ok"), "値がないのに閉じました");
    assert_eq!(server.connections(), 0);

    click_label(cx, window, VARIABLE);
    window.input(cx, TOKEN);
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "取得したスキーマ", |_| {
        !fetched(&data, &project).is_empty()
    });

    let requests = server.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    let expected = format!("Bearer {TOKEN}");
    assert_eq!(requests[0].header("authorization"), Some(&*expected));
    for path in all_files(&data.path) {
        assert!(!path.to_string_lossy().contains(TOKEN), "{path:?}");
        let contents = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
        assert!(!contents.contains(TOKEN), "{path:?}");
    }
}

#[gpui_kit::test]
fn the_bar_disappears_when_the_url_is_removed_from_the_configuration(cx: &mut TestAppContext) {
    let server = TestServer::start(Reply::schema("Query"));
    let config = format!("schema: {}", server.url("/graphql"));
    let project = Dir::with_files(&[(CONFIG, &config)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, CONFIG);
    window.wait(cx, BAR);

    window.press(cx, &secondary("a"));
    window.input(cx, "schema: ./schema.graphql");

    window.wait_gone(cx, BAR);
    assert_eq!(server.connections(), 0);
}

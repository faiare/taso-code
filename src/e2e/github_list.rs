//! issue とプルリクエストの一覧を見て、絞り込み、詳細と作成のタブを開く流れ。GitHub は偽物。

use std::sync::{Arc, Mutex};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
use gpui_kit::{MouseButton, TestAppContext};
use serde_json::{Value, json};

use super::{Dir, Win, keep_restricted, open_trusted, start, wait_for, wait_for_project_window};
use crate::git::test_repo::git;
use crate::github::client::{self, Failure, Request};
use crate::windows;

const ISSUES: &str = "issues";
const PULL_REQUESTS: &str = "pull-requests";

/// `github.com/them/repo` をリモートに持つプロジェクト。
fn project() -> Dir {
    let project = Dir::repository(&[("note.txt", "one\n")]);
    let url = "https://github.com/them/repo.git";
    git(&project.path, &["remote", "add", "origin", url]);
    project
}

/// どの検索にも 7 番の 1 件を返す GitHub に替える。返すのは、一覧が送った検索の文。
/// 一覧のほかの問い合わせには答えない。
fn fake_github(cx: &mut TestAppContext) -> Arc<Mutex<Vec<String>>> {
    let searches = Arc::new(Mutex::new(Vec::new()));
    let sent = searches.clone();
    cx.update(|cx| {
        client::init(
            Arc::new(move |request, _| {
                let Request::GraphQl { variables, .. } = request else {
                    return Err(Failure::NotFound(String::new()));
                };
                let Some(search) = variables["search"].as_str() else {
                    return Err(Failure::NotFound(String::new()));
                };
                sent.lock().unwrap().push(search.to_owned());
                Ok(found())
            }),
            cx,
        );
    });
    searches
}

fn found() -> Value {
    json!({
        "repository": { "nameWithOwner": "them/repo" },
        "search": {
            "issueCount": 1,
            "pageInfo": { "hasNextPage": false, "endCursor": null },
            "nodes": [{
                "number": 7, "title": "Seven", "updatedAt": "2026-12-27T17:05:43Z",
                "state": "OPEN", "author": { "__typename": "User", "login": "alice" },
                "labels": { "nodes": [] }, "assignees": { "nodes": [] },
            }],
        }
    })
}

/// ラベル `label` の要素に、ポインタを置いて押す。
#[track_caller]
fn click_label(cx: &mut TestAppContext, window: Win, label: &str) {
    window.wait_for_label(cx, label);
    window.frame(cx, |window, cx| {
        let center = window.find_by_label(label).bounds().center();
        window.pointer_move(center, None, cx);
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn an_item_is_found_by_its_author_and_opened(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start(cx, &data.path);
    let searches = fake_github(cx);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");
    assert_eq!(searches.lock().unwrap().len(), 0, "見せるまでは尋ねない");

    window.toggle_tool(cx, ISSUES);
    window.wait(cx, "github-item:7");
    assert_eq!(searches.lock().unwrap().len(), 1);

    // まだ読んでいない人の名前を入れて絞り込む。
    window.click(cx, "github-filter");
    click_label(cx, window, "作成者");
    click_label(cx, window, "名前を入力…");
    window.wait(cx, "ok");
    window.input(cx, "@carol");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "作成者での検索", |_| {
        let searches = searches.lock().unwrap();
        searches
            .last()
            .is_some_and(|it| it.contains(" author:\"carol\" "))
    });
    window.wait(cx, "clear-author");

    window.double_click(cx, "github-item:7");
    window.wait(cx, &opened("Detail(ItemId { repository: RepositoryId { owner: \"them\", name: \"repo\" }, kind: Issue, number: 7 })"));
    window.click(cx, "github-create");
    window.wait(
        cx,
        &opened("Create(RepositoryId { owner: \"them\", name: \"repo\" }, Issue)"),
    );
}

/// 画面 `key` のタブの、閉じるボタンの ID。
fn opened(key: &str) -> String {
    format!("close:github:{key}")
}

#[gpui_kit::test]
fn the_two_lists_ask_for_their_own_kind(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start(cx, &data.path);
    let searches = fake_github(cx);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");

    window.toggle_tool(cx, PULL_REQUESTS);
    window.wait(cx, "github-item:7");
    window.toggle_tool(cx, ISSUES);
    window.wait(cx, "github-item:7");
    let searches = searches.lock().unwrap();
    assert_eq!(searches.len(), 2, "{searches:?}");
    assert!(searches[0].contains(" is:pr "));
    assert!(searches[1].contains(" is:issue "));
}

#[gpui_kit::test]
fn restricted_mode_asks_nothing(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start(cx, &data.path);
    let searches = fake_github(cx);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    window.toggle_tool(cx, ISSUES);
    assert!(window.tool_open(cx, ISSUES));
    assert!(!window.has(cx, "github-search"));
    assert_eq!(searches.lock().unwrap().len(), 0);
}

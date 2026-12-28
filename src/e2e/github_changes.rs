//! プルリクエストの変更のタブを、アプリ全体で使うシナリオ。

use std::sync::{Arc, Mutex};

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;

use super::{Dir, open_trusted, secondary, start};
use crate::git::test_repo::git;
use crate::github::client::{self, Request};
use crate::github::{GithubEvent, ItemId, ItemKind, RepositoryId};
use crate::windows;

const TAB: &str = "close:github:Changes(ItemId { repository: RepositoryId { owner: \"me\", name: \"repo\" }, kind: PullRequest, number: 5 })";

#[gpui_kit::test]
fn a_line_is_commented_on_and_closing_asks_before_losing_it(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let sent = Arc::new(Mutex::new(Vec::new()));
    let log = sent.clone();
    cx.update(|cx| {
        client::init(
            Arc::new(move |request, _| {
                Ok(match request {
                    Request::Get { .. } => json!([{
                        "filename": "a.txt", "status": "modified",
                        "additions": 1, "deletions": 1, "patch": "@@ -1 +1 @@\n-one\n+two",
                    }]),
                    Request::GraphQl { query, variables } if query.starts_with("mutation") => {
                        log.lock().unwrap().push(variables["input"].clone());
                        json!({})
                    }
                    Request::GraphQl { .. } => {
                        json!({ "repository": { "pullRequest": {
                            "id": "PR", "title": "Improve", "headRefOid": "abc",
                            "changedFiles": 1, "viewerDidAuthor": false,
                            "reviews": { "nodes": [] },
                            "reviewThreads": {
                                "pageInfo": { "hasNextPage": false, "endCursor": null },
                                "nodes": [],
                            },
                        } } })
                    }
                })
            }),
            cx,
        );
    });
    let dir = Dir::repository(&[("a.txt", "one\n")]);
    git(
        &dir.path,
        &["remote", "add", "origin", "https://github.com/me/repo.git"],
    );
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, "branch");

    let github = cx
        .read(|cx| windows::github(window.0, cx))
        .expect("trusted project has GitHub");
    github.update(cx, |_, cx| {
        cx.emit(GithubEvent::OpenChanges(ItemId {
            repository: RepositoryId::parse("me/repo").unwrap(),
            kind: ItemKind::PullRequest,
            number: 5,
        }));
    });
    window.wait(cx, "pr-file:a.txt");

    // 行の横のボタンから書く。
    window.wait_for_label(cx, "1 行目に注釈を追加");
    window.frame(cx, |window, cx| {
        window.within(("new", 0usize)).hover("source", cx);
        window
            .within(("new", 0usize))
            .click(("add-annotation", 0usize), cx);
    });
    window.wait(cx, "queue:0");
    window.input(cx, "looks good");
    window.click(cx, "queue:0");
    window.wait(cx, "edit:0");

    // ⌘W でもウィンドウを閉じるときも、確かめる。
    window.press(cx, &secondary("w"));
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "ok");
    assert!(window.has(cx, "edit:0"));
    assert!(!window.request_close(cx));
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "ok");
    assert!(window.is_open(cx));

    // 送ったら、確かめずに閉じる。
    window.click(cx, "open-review");
    window.click(cx, "submit-review");
    window.wait_gone(cx, "review-form");
    window.wait_gone(cx, "edit:0");
    {
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["threads"][0]["body"], "looks good");
        assert_eq!(sent[0]["commitOID"], "abc");
    }
    window.click(cx, TAB);
    window.wait_gone(cx, TAB);
}

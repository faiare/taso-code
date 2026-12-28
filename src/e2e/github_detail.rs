//! 一覧から詳細のタブを開き、コメントを書いて、送るか捨てるまでの流れ。GitHub は偽物。

use std::sync::{Arc, Mutex};

use gpui_kit::TestAppContext;
use serde_json::{Value, json};

use super::{Dir, Win, open_trusted, secondary, start, wait_for};
use crate::git::test_repo::git;
use crate::github::client::{self, Failure, Request};

/// 送信のボタン。タブを出している間だけある。
const SEND: &str = "send-comment";
const TAB: &str = "close:github:Detail(ItemId { repository: RepositoryId { owner: \"me\", \
                   name: \"repo\" }, kind: Issue, number: 7 })";

fn item() -> Value {
    json!({
        "id": "I_7", "number": 7, "title": "Seven", "body": "", "state": "OPEN",
        "createdAt": "2026-12-27T17:05:43Z", "updatedAt": "2026-12-27T17:05:43Z",
        "author": { "__typename": "User", "login": "alice" },
        "labels": { "nodes": [] }, "assignees": { "nodes": [] },
        "timelineItems": {
            "filteredCount": 0, "nodes": [],
            "pageInfo": { "hasNextPage": false, "endCursor": null },
        },
    })
}

/// 7 番だけがある GitHub に替え、一覧から 7 番を開く。返すのは、投稿された文。
fn open_item(cx: &mut TestAppContext, data: &Dir) -> (Dir, Win, Arc<Mutex<Vec<String>>>) {
    start(cx, &data.path);
    let posted = Arc::new(Mutex::new(Vec::new()));
    let sent = posted.clone();
    cx.update(|cx| {
        client::init(
            Arc::new(move |request, _| {
                let Request::GraphQl { variables, .. } = request else {
                    return Err(Failure::NotFound(String::new()));
                };
                if let Some(body) = variables["body"].as_str() {
                    sent.lock().unwrap().push(body.to_owned());
                    Ok(json!({}))
                } else if variables["search"].is_string() {
                    Ok(json!({
                        "repository": { "nameWithOwner": "me/repo" },
                        "search": {
                            "issueCount": 1, "nodes": [item()],
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                        },
                    }))
                } else if variables["number"] == 7 {
                    Ok(json!({ "repository": { "viewerPermission": "READ", "item": item() } }))
                } else {
                    Err(Failure::NotFound(String::new()))
                }
            }),
            cx,
        );
    });
    let project = Dir::repository(&[("a.txt", "a\n")]);
    let url = "https://github.com/me/repo.git";
    git(&project.path, &["remote", "add", "origin", url]);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, "branch", "main");
    window.toggle_tool(cx, "issues");
    window.wait(cx, "github-item:7");
    window.double_click(cx, "github-item:7");
    window.wait(cx, "detail-title");
    (project, window, posted)
}

/// コメントの欄に打つ。欄は、送信のボタンのすぐ上にある。
fn write(cx: &mut TestAppContext, window: Win, text: &str) {
    window.frame(cx, |window, cx| {
        use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
        use gpui_kit::{MouseButton, point, px};
        let button = window.find(SEND).bounds();
        let field = point(button.left(), button.top() - px(30.));
        window.pointer_down(field, MouseButton::Left, cx);
        window.pointer_up(field, MouseButton::Left, cx);
    });
    window.input(cx, text);
}

#[gpui_kit::test]
fn a_comment_is_written_and_posted(cx: &mut TestAppContext) {
    let data = Dir::empty();
    let (_project, window, posted) = open_item(cx, &data);
    write(cx, window, "一行目");
    window.press(cx, "enter");
    window.input(cx, "二行目");
    window.press(cx, &secondary("enter"));
    wait_for(cx, "投稿", |_| !posted.lock().unwrap().is_empty());
    assert_eq!(*posted.lock().unwrap(), ["一行目\n二行目"]);

    // 送った後は、確かめずに閉じる。
    window.click(cx, TAB);
    window.wait_gone(cx, SEND);
    assert!(!window.has(cx, "ok"));
}

#[gpui_kit::test]
fn closing_an_unsent_comment_asks_first(cx: &mut TestAppContext) {
    let data = Dir::empty();
    let (_project, window, posted) = open_item(cx, &data);
    write(cx, window, "書きかけ");

    window.press(cx, &secondary("w"));
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert!(window.has(cx, SEND));
    assert!(!window.request_close(cx));
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");

    window.click(cx, TAB);
    window.wait(cx, "ok");
    window.click(cx, "ok");
    window.wait_gone(cx, SEND);
    window.wait_dialog_closed(cx, "ok");
    // 捨てたので、開き直しても戻らず、閉じるときも確かめない。
    window.double_click(cx, "github-item:7");
    window.wait(cx, SEND);
    assert!(window.request_close(cx));
    assert!(posted.lock().unwrap().is_empty());
}

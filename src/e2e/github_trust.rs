//! GitHub に 2 回以上に分けて送る途中で、プロジェクトの信頼を取り消す流れ。すでに送った分は終わるのを
//! 待ち、続きは送らず、途中まで届いたことを知らせる。

use std::sync::{Arc, Mutex};

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

use super::{Dir, Win, element_id, github, open_trusted, screen_labels, start, wait_for};
use crate::git::test_repo::git;
use crate::github::client::{self, Failure, Request};
use crate::github::{GithubEvent, ItemId, ItemKind, RepositoryId};
use crate::trust::TrustStore;
use crate::windows::RevokeTrust;

/// 送った変更の名前。
#[derive(Clone, Default)]
struct Sent(Arc<Mutex<Vec<&'static str>>>);

impl Sent {
    fn names(&self) -> Vec<&'static str> {
        self.0.lock().unwrap().clone()
    }
}

/// 書き込める `me/repo` のあるプロジェクトを開く。
fn open(cx: &mut TestAppContext, data: &Dir) -> (Dir, Win, Sent) {
    start(cx, &data.path);
    let sent = Sent::default();
    let log = sent.clone();
    cx.update(|cx| client::init(Arc::new(move |request, _| answer(request, &log)), cx));
    let dir = Dir::repository(&[("a.txt", "one\n")]);
    let url = "https://github.com/me/repo.git";
    git(&dir.path, &["remote", "add", "origin", url]);
    let window = open_trusted(cx, &dir.path);
    wait_for(cx, "GitHub のリポジトリ", |cx| {
        github(cx, window)
            .is_some_and(|github| cx.read(|cx| github.read(cx).repository().is_some()))
    });
    window.toggle_tool(cx, "notifications");
    (dir, window, sent)
}

fn answer(request: &Request, sent: &Sent) -> client::Result<Value> {
    let label = |id: &str| json!({ "id": id, "name": id, "color": "ff0000" });
    let last = json!({ "hasNextPage": false, "endCursor": null });
    let (query, variables) = match request {
        Request::Get { .. } => {
            return Ok(json!([{
                "filename": "a.txt", "status": "modified",
                "additions": 1, "deletions": 1, "patch": "@@ -1 +1 @@\n-one\n+two",
            }]));
        }
        Request::GraphQl { query, variables } => (*query, variables),
    };
    if query.trim_start().starts_with("mutation") {
        let name = [
            "createIssue",
            "addLabelsToLabelable",
            "removeLabelsFromLabelable",
            "addPullRequestReviewThread",
            "submitPullRequestReview",
        ]
        .into_iter()
        .find(|name| query.contains(&format!("{name}(")))
        .unwrap_or("ほか");
        sent.0.lock().unwrap().push(name);
        return Ok(json!({ "created": { "item": { "id": "NEW", "number": 7 } } }));
    }
    if query.contains("found:labels") {
        let nodes = [label("bug"), label("idea")];
        return Ok(json!({ "repository": { "found": { "totalCount": 2, "nodes": nodes } } }));
    }
    if query.contains("issueTemplates") {
        return Ok(json!({ "repository": { "id": "R", "viewerPermission": "WRITE" } }));
    }
    if query.contains("headRefOid") {
        return Ok(json!({ "repository": { "pullRequest": {
            "id": "PR", "title": "Improve", "headRefOid": "abc",
            "changedFiles": 1, "viewerDidAuthor": false,
            // 未送信のレビューがあるので、コメントを足してから送る。
            "reviews": { "nodes": [{ "id": "REVIEW", "comments": { "totalCount": 1 } }] },
            "reviewThreads": { "pageInfo": last, "nodes": [] },
        } } }));
    }
    if variables["number"] == 7 {
        return Ok(
            json!({ "repository": { "viewerPermission": "WRITE", "item": {
            "id": "I_7", "number": 7, "title": "Seven", "body": "", "state": "OPEN",
            "createdAt": "2026-12-27T17:05:43Z", "updatedAt": "2026-12-27T17:05:43Z",
            "author": { "__typename": "User", "login": "alice" },
            "labels": { "nodes": [label("bug")] }, "assignees": { "nodes": [] },
            "timelineItems": { "filteredCount": 0, "nodes": [], "pageInfo": last },
        } } }),
        );
    }
    Err(Failure::NotFound("nothing".into()))
}

fn show(cx: &mut TestAppContext, window: Win, event: GithubEvent) {
    let github = github(cx, window).expect("trusted project has GitHub");
    github.update(cx, |_, cx| cx.emit(event));
}

fn item(kind: ItemKind, number: u64) -> ItemId {
    ItemId {
        repository: RepositoryId::parse("me/repo").unwrap(),
        kind,
        number,
    }
}

/// 1 つ目の変更が届いた直後（続きを送る前）に、信頼を取り消す。書きかけの確認が出れば、捨てる。
/// `start` は送り始める操作で、終わるまで待たないこと。
#[track_caller]
fn revoke_after_the_first(
    cx: &mut TestAppContext,
    window: Win,
    sent: &Sent,
    start: impl FnOnce(&mut TestAppContext),
) {
    assert_eq!(sent.names(), [] as [&str; 0]);
    start(cx);
    while sent.names().is_empty() {
        assert!(cx.executor().tick(), "何も送られません");
    }
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RevokeTrust), cx);
    });
    if window.has(cx, "ok") {
        window.frame(cx, |window, cx| window.click(element_id("ok"), cx));
    }
    assert!(github(cx, window).is_none());
    assert_eq!(sent.names().len(), 1);
}

#[track_caller]
fn wait_notice(cx: &mut TestAppContext, text: &str) {
    wait_for(cx, &format!("知らせ「{text}」"), |cx| {
        screen_labels(cx).contains(text)
    });
}

#[gpui_kit::test]
fn a_review_is_not_submitted_after_trust_is_revoked(cx: &mut TestAppContext) {
    let data = Dir::empty();
    let (_dir, window, sent) = open(cx, &data);
    show(
        cx,
        window,
        GithubEvent::OpenChanges(item(ItemKind::PullRequest, 5)),
    );
    window.wait(cx, "pr-file:a.txt");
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
    window.click(cx, "open-review");
    window.wait(cx, "submit-review");

    revoke_after_the_first(cx, window, &sent, |cx| {
        window.frame(cx, |window, cx| {
            window.click(element_id("submit-review"), cx);
        });
    });

    cx.run_until_parked();
    assert_eq!(sent.names(), ["addPullRequestReviewThread"]);
    wait_notice(cx, "レビューの送信を途中でやめました");
}

/// issue を作るタブで、ラベルを 1 つ選び、題を書く。
fn write_an_issue(cx: &mut TestAppContext, window: Win) {
    show(cx, window, GithubEvent::Create(ItemKind::Issue));
    window.click(cx, "create-item");
    window.input(cx, "題");
    choose_labels(cx, window, &["enter"]);
    window.press(cx, "escape");
}

/// ラベルの一覧を開き、`keys` を打つ。
fn choose_labels(cx: &mut TestAppContext, window: Win, keys: &[&str]) {
    window.click(cx, "choose-labels");
    wait_for(cx, "ラベルの候補", |cx| {
        screen_labels(cx).contains("idea")
    });
    for key in keys {
        window.press(cx, key);
    }
}

#[gpui_kit::test]
fn fields_are_not_set_after_trust_is_revoked(cx: &mut TestAppContext) {
    let data = Dir::empty();
    let (_dir, window, sent) = open(cx, &data);
    write_an_issue(cx, window);

    revoke_after_the_first(cx, window, &sent, |cx| {
        window.frame(cx, |window, cx| {
            window.click(element_id("create-item"), cx);
        });
    });

    cx.run_until_parked();
    assert_eq!(sent.names(), ["createIssue"]);
    wait_notice(cx, "#7 を作りましたが、設定できなかった項目があります");
    // 制限モードで、作ったものの詳細を開かない。
    assert!(!screen_labels(cx).contains("Seven"));
}

#[gpui_kit::test]
fn the_rest_of_a_field_is_not_changed_after_trust_is_revoked(cx: &mut TestAppContext) {
    let data = Dir::empty();
    let (_dir, window, sent) = open(cx, &data);
    show(cx, window, GithubEvent::Open(item(ItemKind::Issue, 7)));
    window.wait(cx, "detail-title");
    // `bug` を外し、`idea` を付ける。
    choose_labels(cx, window, &["enter", "down", "enter"]);

    revoke_after_the_first(cx, window, &sent, |cx| {
        window.frame(cx, |window, cx| window.press("escape", cx));
    });

    cx.run_until_parked();
    assert_eq!(sent.names(), ["addLabelsToLabelable"]);
    wait_notice(cx, "ラベルの変更は、途中までしか届いていません");
}

#[gpui_kit::test]
fn trusting_again_does_not_resume_what_was_stopped(cx: &mut TestAppContext) {
    let data = Dir::empty();
    let (dir, window, sent) = open(cx, &data);
    write_an_issue(cx, window);

    revoke_after_the_first(cx, window, &sent, |cx| {
        window.frame(cx, |window, cx| {
            window.click(element_id("create-item"), cx);
        });
    });
    // 続きを送る前に、もう一度信頼する。
    cx.update(|cx| TrustStore::trust(dir.path.clone(), cx));

    cx.run_until_parked();
    assert_eq!(sent.names(), ["createIssue"]);
    wait_notice(cx, "#7 を作りましたが、設定できなかった項目があります");
}

/// 詳細は開かないので、作れたことは知らせで伝える。
#[gpui_kit::test]
fn an_item_that_arrived_after_revoking_trust_is_told(cx: &mut TestAppContext) {
    let data = Dir::empty();
    let (_dir, window, sent) = open(cx, &data);
    show(cx, window, GithubEvent::Create(ItemKind::Issue));
    window.click(cx, "create-item");
    window.input(cx, "題");

    revoke_after_the_first(cx, window, &sent, |cx| {
        window.frame(cx, |window, cx| {
            window.click(element_id("create-item"), cx);
        });
    });

    wait_notice(cx, "#7 を作りました");
    assert_eq!(sent.names(), ["createIssue"]);
}

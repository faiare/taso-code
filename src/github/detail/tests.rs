use std::sync::{Arc, Mutex};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::test::TestEventExt as _;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, ListOffset, MouseButton,
    TestAppContext, WindowBounds, WindowOptions, point, px, size,
};
use serde_json::{Value, json};

use super::data::{self, FailedCheck, ReviewState};
use super::draft::Draft;
use super::{DetailPage, KEPT_BODIES, LEADING_ROWS};
use crate::editor_tabs::EditorTabs;
use crate::editor_tabs::tests::{render, setup};
use crate::git::Repository;
use crate::git::test_repo::init;
use crate::git_state::GitState;
use crate::github::body::Body;
use crate::github::client::{self, Failure, Request, Result};
use crate::github::fields::Field;
use crate::github::{Github, GithubEvent, GithubStore, ItemId, ItemKind, PageKey, RepositoryId};
use crate::settings::{KeymapScheme, Settings};
use crate::trust::TrustStore;

/// `key` に、macOS なら ⌘、ほかは Ctrl を付ける。
fn secondary(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

fn id(kind: ItemKind) -> ItemId {
    ItemId {
        repository: RepositoryId::parse("me/repo").unwrap(),
        kind,
        number: 7,
    }
}

fn comment(ix: usize, body: &str) -> Value {
    json!({
        "__typename": "IssueComment", "id": format!("c{ix}"), "body": body,
        "createdAt": "2026-12-04T14:02:14Z", "author": { "login": "you" },
    })
}

fn timeline(total: usize, nodes: &[Value], next: Option<&str>) -> Value {
    json!({
        "filteredCount": total,
        "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
        "nodes": nodes,
    })
}

fn issue(timeline: &Value) -> Value {
    json!({ "repository": { "viewerPermission": "TRIAGE", "item": {
        "id": "I_1", "title": "題", "body": "本文", "state": "OPEN", "stateReason": null,
        "createdAt": "2026-12-04T14:02:14Z", "author": null,
        "labels": { "nodes": [{ "id": "L1", "name": "bug", "color": "ff0000" }] },
        "assignees": { "nodes": [] }, "milestone": null, "timelineItems": timeline,
    } } })
}

fn pull_request() -> Value {
    let mut data = issue(&timeline(
        1,
        &[json!({
            "__typename": "PullRequestReview", "id": "r1", "body": "",
            "createdAt": "2026-12-04T14:02:14Z", "submittedAt": null, "state": "COMMENTED",
            "author": { "login": "you" }, "comments": { "totalCount": 2 },
        })],
        None,
    ));
    let pull = json!({
        "isDraft": false, "baseRefName": "main", "headRefName": "fix", "isCrossRepository": true,
        "headRepositoryOwner": { "login": "you" }, "additions": 3, "deletions": 1,
        "changedFiles": 2, "mergeable": "CONFLICTING",
        "reviewRequests": { "nodes": [
            { "requestedReviewer": { "__typename": "User", "id": "U1", "login": "later" } },
            { "requestedReviewer": { "__typename": "Team", "id": "T1", "name": "team" } },
            { "requestedReviewer": null },
        ] },
        "latestOpinionatedReviews": { "nodes": [
            { "author": { "login": "strict" }, "state": "CHANGES_REQUESTED" },
        ] },
        "latestReviews": { "nodes": [
            { "author": { "login": "strict" }, "state": "COMMENTED" },
            { "author": { "login": "later" }, "state": "APPROVED" },
            { "author": { "login": "chatty" }, "state": "COMMENTED" },
        ] },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
            "state": "FAILURE",
            "contexts": { "totalCount": 4, "nodes": [
                { "__typename": "CheckRun", "databaseId": 11, "name": "ok", "conclusion": "SUCCESS" },
                { "__typename": "CheckRun", "databaseId": 12, "name": "lint", "conclusion": "FAILURE" },
                { "__typename": "CheckRun", "databaseId": 13, "name": "runs", "conclusion": null },
                { "__typename": "StatusContext", "context": "outside", "state": "ERROR",
                  "targetUrl": "javascript:alert(1)" },
            ] },
        } } }] },
    });
    let item = data["repository"]["item"].as_object_mut().unwrap();
    item.extend(pull.as_object().unwrap().clone());
    data
}

type Answer = Box<dyn Fn(&Value) -> Result<Value> + Send>;

/// 決めた答えを返し、送られたものの `variables` を残す、偽の通信。
#[derive(Clone)]
struct Fake {
    answer: Arc<Mutex<Answer>>,
    sent: Arc<Mutex<Vec<Value>>>,
}

impl Fake {
    fn init(
        cx: &mut TestAppContext,
        answer: impl Fn(&Value) -> Result<Value> + Send + 'static,
    ) -> Self {
        let fake = Self {
            answer: Arc::new(Mutex::new(Box::new(answer))),
            sent: Arc::default(),
        };
        let used = fake.clone();
        cx.update(|cx| {
            client::init(
                Arc::new(move |request, _| {
                    let Request::GraphQl { variables, .. } = request else {
                        panic!("{request:?}");
                    };
                    used.sent.lock().unwrap().push(variables.clone());
                    (used.answer.lock().unwrap())(variables)
                }),
                cx,
            );
        });
        fake
    }

    fn answer(&self, answer: impl Fn(&Value) -> Result<Value> + Send + 'static) {
        *self.answer.lock().unwrap() = Box::new(answer);
    }

    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }

    /// 送られた投稿の本文。
    fn posted(&self) -> Vec<String> {
        let sent = self.take();
        let bodies = sent.iter().filter_map(|it| it["body"].as_str());
        bodies.map(str::to_owned).collect()
    }
}

fn github(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Github>) {
    let project = init();
    let repository = Repository::discover(project.path()).unwrap();
    let github = cx.update(|cx| {
        GithubStore::init_with_file(None, cx);
        TrustStore::init_trusting(project.path(), cx);
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.new(|cx| Github::new(project.path().to_path_buf(), state, cx))
    });
    (project, github)
}

/// エディタのタブに出した詳細。
struct Shown {
    handle: AnyWindowHandle,
    tabs: Entity<EditorTabs>,
    github: Entity<Github>,
    key: PageKey,
    _project: tempfile::TempDir,
}

impl Shown {
    async fn open(cx: &mut TestAppContext, kind: ItemKind) -> Self {
        let (handle, tabs) = setup(cx).await;
        let (project, github) = github(cx);
        let shown = Self {
            handle,
            tabs,
            github,
            key: PageKey::Detail(id(kind)),
            _project: project,
        };
        shown.show(cx);
        shown
    }

    fn show(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            self.tabs.update(cx, |tabs, cx| {
                tabs.open_github(&self.key, &self.github, window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, self.handle);
    }

    fn close(&self, cx: &mut TestAppContext) {
        cx.update_window(self.handle, |_, window, cx| {
            self.tabs
                .update(cx, |tabs, cx| tabs.close_github(window, cx));
        })
        .unwrap();
        render(cx, self.handle);
    }

    fn label(&self, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            let found = window.try_find(ElementId::from(id))?;
            found.label().map(str::to_owned)
        })
        .unwrap()
    }

    fn has(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(ElementId::from(id)).is_some()
        })
        .unwrap()
    }

    fn click(&self, cx: &mut TestAppContext, id: &'static str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.handle, |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
    }

    /// コメントの欄にフォーカスを移して打つ。
    fn write(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            // 送信のボタンの上が、入力欄。
            let button = window.find("send-comment").bounds();
            let above = point(button.left(), button.top() - px(30.));
            window.pointer_down(above, MouseButton::Left, cx);
            window.pointer_up(above, MouseButton::Left, cx);
            window.input(text, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// フォーカスのある欄に続けて打つ。
    fn write_more(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.handle, |_, window, cx| window.input(text, cx))
            .unwrap();
        cx.run_until_parked();
    }

    /// フォーカスのある、コメントの欄の中身。
    fn written(&self, cx: &mut TestAppContext) -> Option<String> {
        cx.update_window(self.handle, |_, window, cx| {
            match window.focused_input(cx) {
                Some(AnyInputState::Textarea(state)) => Some(state.read(cx).value().to_string()),
                _ => None,
            }
        })
        .unwrap()
    }
}

/// 詳細だけのウィンドウを開く。
async fn open_page(
    cx: &mut TestAppContext,
    kind: ItemKind,
) -> (
    tempfile::TempDir,
    Entity<Github>,
    AnyWindowHandle,
    Entity<DetailPage>,
) {
    cx.update(gpui_kit::init);
    let (project, github) = github(cx);
    let shown = github.clone();
    let (handle, page) = cx
        .update(|cx| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(900.), px(600.)));
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| DetailPage::new(id(kind), shown, window, cx)),
            )
        })
        .await
        .unwrap();
    cx.run_until_parked();
    render(cx, handle);
    (project, github, handle, page)
}

#[test]
fn a_pull_request_tells_who_reviewed_and_which_checks_failed() {
    let item = data::read_item(ItemKind::PullRequest, Ok(pull_request())).unwrap();
    let pull = item.pull.as_ref().unwrap();

    // 頼み直された人は、前の結果を出さない。コメントは、前の要求を消さない。
    let requested = item.chosen(Field::Reviewers);
    let ids: Vec<_> = requested.iter().map(|choice| choice.id.as_str()).collect();
    assert_eq!(ids, ["U1", "T1"]);
    let reviews: Vec<_> = pull
        .reviews(requested)
        .into_iter()
        .map(|(name, state)| (name.to_string(), state))
        .collect();
    assert_eq!(
        reviews,
        [
            ("strict".to_owned(), ReviewState::ChangesRequested),
            ("chatty".to_owned(), ReviewState::Commented),
        ]
    );
    let (head, base) = pull.branches();
    assert_eq!((head.as_ref(), base.as_ref()), ("you:fix", "main"));
    assert_eq!(
        pull.checks().unwrap().failed(&id(ItemKind::PullRequest)),
        [
            FailedCheck {
                name: "lint".into(),
                url: Some("https://github.com/me/repo/runs/12".into())
            },
            FailedCheck {
                name: "outside".into(),
                url: None
            },
        ]
    );
}

#[test]
fn only_what_can_be_changed_safely_is_editable() {
    let editable = |data: Value| {
        let item = data::read_item(ItemKind::PullRequest, Ok(data)).unwrap();
        (item.editable, item.has_hidden_reviewers)
    };
    let mut data = pull_request();
    // 見えない相手がいる間は、レビュー担当者を変えない。
    assert_eq!(
        editable(data.clone()),
        (vec![Field::Assignees, Field::Labels], true)
    );
    let requests = &mut data["repository"]["item"]["reviewRequests"]["nodes"];
    requests.as_array_mut().unwrap().pop();
    assert_eq!(
        editable(data.clone()),
        (
            vec![Field::Reviewers, Field::Assignees, Field::Labels],
            false
        )
    );
    data["repository"]["viewerPermission"] = "READ".into();
    assert_eq!(editable(data), (vec![], false));
}

#[test]
fn an_unexpected_response_is_a_failure() {
    let read = |data: Value| data::read_item(ItemKind::PullRequest, Ok(data)).err();
    assert!(matches!(
        read(json!({ "repository": null })),
        Some(Failure::Other(_))
    ));
    // issue の形では、プルリクエストとして読めない。
    assert!(matches!(
        read(issue(&timeline(0, &[], None))),
        Some(Failure::Other(_))
    ));
}

#[gpui_kit::test]
async fn a_title_cannot_reorder_the_heading_or_the_tab(cx: &mut TestAppContext) {
    let mut data = issue(&timeline(0, &[], None));
    data["repository"]["item"]["title"] = "a\u{202e}b".into();
    let _fake = Fake::init(cx, move |_| Ok(data.clone()));
    let shown = Shown::open(cx, ItemKind::Issue).await;

    let title = shown.label(cx, "detail-title");
    assert_eq!(title.as_deref(), Some("a‹U+202E›b #7"));
    let tabs = cx
        .update_window(shown.handle, |_, window, _| {
            window.find_all_by_label("#7 a‹U+202E›b").len()
        })
        .unwrap();
    assert_eq!(tabs, 1);
}

#[gpui_kit::test]
async fn a_pull_request_is_shown_and_its_changes_can_be_opened(cx: &mut TestAppContext) {
    let fake = Fake::init(cx, |_| Ok(pull_request()));
    let shown = Shown::open(cx, ItemKind::PullRequest).await;
    let opened = std::rc::Rc::new(std::cell::RefCell::new(0));
    cx.update(|cx| {
        let opened = opened.clone();
        cx.subscribe(&shown.github, move |_, event, _| {
            if matches!(event, GithubEvent::OpenChanges(it) if *it == id(ItemKind::PullRequest)) {
                *opened.borrow_mut() += 1;
            }
        })
        .detach();
    });

    assert_eq!(shown.label(cx, "detail-title").as_deref(), Some("題 #7"));
    assert_eq!(shown.label(cx, "detail-state").as_deref(), Some("未解決"));
    assert_eq!(fake.take()[0]["number"], 7);

    shown.click(cx, "show-changes");
    assert_eq!(*opened.borrow(), 1);
    shown.click(cx, "failed-check-0");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/me/repo/runs/12")
    );
    shown.click(cx, "open-on-github");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/me/repo/pull/7")
    );
    shown.click(cx, "copy-url");
    let copied = cx.update(|cx| cx.read_from_clipboard()?.text());
    assert_eq!(copied.as_deref(), Some("https://github.com/me/repo/pull/7"));
}

#[gpui_kit::test]
async fn it_is_read_again_only_when_asked_or_changed(cx: &mut TestAppContext) {
    let fake = Fake::init(cx, |_| Err(Failure::RateLimited));
    let shown = Shown::open(cx, ItemKind::Issue).await;
    assert_eq!(fake.take().len(), 1);
    assert_eq!(shown.label(cx, "detail-title"), None);

    fake.answer(|_| Ok(issue(&timeline(0, &[], None))));
    shown.press(
        cx,
        &if cfg!(target_os = "macos") {
            secondary("r")
        } else {
            "f5".into()
        },
    );
    assert_eq!(fake.take().len(), 1);
    assert_eq!(shown.label(cx, "detail-title").as_deref(), Some("題 #7"));

    // 読み直しに失敗しても、前に読んだものは残す。
    fake.answer(|_| Err(Failure::RateLimited));
    let change = |cx: &mut TestAppContext, id: ItemId| {
        shown
            .github
            .update(cx, |_, cx| cx.emit(GithubEvent::Changed(id)));
        cx.run_until_parked();
    };
    change(cx, id(ItemKind::Issue));
    assert_eq!(fake.take().len(), 1);
    assert!(shown.has(cx, "load-failure") && shown.has(cx, "detail-title"));
    change(cx, id(ItemKind::PullRequest));
    assert_eq!(fake.take(), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn a_long_conversation_is_read_by_pages_and_drawn_only_where_visible(
    cx: &mut TestAppContext,
) {
    let fake = Fake::init(cx, |variables| {
        let page = |range: std::ops::Range<usize>| {
            range
                .map(|ix| comment(ix, &format!("{ix}\n\n").repeat(5)))
                .collect::<Vec<_>>()
        };
        Ok(issue(&if variables["after"].is_null() {
            timeline(60, &page(0..50), Some("next"))
        } else {
            timeline(60, &page(50..60), None)
        }))
    });
    let (_project, _github, handle, page) = open_page(cx, ItemKind::Issue).await;
    let bodies = |cx: &mut TestAppContext| {
        page.read_with(cx, |page, _| {
            let made = page.entries.iter().filter(|it| it.body.is_some()).count();
            (made, page.entries.len(), page.next.is_some())
        })
    };
    let (made, read, more) = bodies(cx);
    assert!(made > 0 && made < 15, "{made}");
    assert_eq!((read, more), (50, true));
    assert_eq!(fake.take().len(), 1);

    page.read_with(cx, |page, _| page.list.scroll_to_end());
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("load-more", cx);
    })
    .unwrap();
    cx.run_until_parked();
    render(cx, handle);

    let (made, read, more) = bodies(cx);
    assert!(made < 30, "{made}");
    assert_eq!((read, more), (60, false));
    assert_eq!(fake.take()[0]["after"], "next");

    // 読み直しでは、読んであった数をまとめて読み、本文の部品を引き継ぐ。
    let top = |cx: &mut TestAppContext| {
        page.read_with(cx, |page, _| {
            let top = page.list.logical_scroll_top().item_ix - LEADING_ROWS;
            page.entries[top].body.clone().unwrap()
        })
    };
    let first = top(cx);
    page.update(cx, DetailPage::load);
    cx.run_until_parked();
    assert_eq!(fake.take()[0]["first"], 60);
    let kept = top(cx);
    assert_eq!(first, kept);

    // 空白だけなら、書きかけとしない。
    for (text, expected) in [("", false), (" \n", false), ("a", true)] {
        let draft = page.read_with(cx, |page, _| page.draft.clone());
        draft.update(cx, |draft, cx| draft.set_text(text.to_owned(), cx));
        assert_eq!(page.read_with(cx, DetailPage::has_draft), expected);
    }
}

#[gpui_kit::test]
async fn a_comment_is_sent_once_and_kept_when_it_fails(cx: &mut TestAppContext) {
    let answer = |posting: Result<Value>| {
        move |variables: &Value| {
            if variables["subject"].is_null() {
                Ok(issue(&timeline(1, &[comment(1, "a")], None)))
            } else {
                posting.clone()
            }
        }
    };
    let fake = Fake::init(cx, answer(Err(Failure::Other("切れた".into()))));
    let shown = Shown::open(cx, ItemKind::Issue).await;
    let send = secondary("enter");

    // 空白だけでは送らない。
    shown.write(cx, " ");
    shown.press(cx, &send);
    assert_eq!(fake.posted(), Vec::<String>::new());

    shown.write(cx, "一つ目");
    // 送っている間は、もう一度押しても、打っても、送るものは変わらない。
    for key in [&send, &send, "x"] {
        cx.update_window(shown.handle, |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
    }
    cx.run_until_parked();
    assert_eq!(fake.posted(), [" 一つ目"]);
    assert_eq!(shown.written(cx).as_deref(), Some(" 一つ目"));
    assert_eq!(
        shown.label(cx, "comment-failure").as_deref(),
        Some("切れた")
    );

    // 読み直して確かめたら、失敗の知らせを消す。
    shown.click(cx, "check-comment");
    assert!(!shown.has(cx, "comment-failure"));
    fake.answer(answer(Ok(json!({}))));
    fake.take();
    shown.click(cx, "send-comment");

    let requests = fake.take();
    assert_eq!(requests[0], json!({ "subject": "I_1", "body": " 一つ目" }));
    // 投稿の後に、読み直す。
    assert_eq!(requests[1]["number"], 7);
    assert_eq!(requests.len(), 2);
    shown.write(cx, "");
    assert_eq!(shown.written(cx).as_deref(), Some(""));

    // 確かめて閉じたら、書きかけは捨てる。
    shown.write(cx, "二つ目");
    shown.close(cx);
    shown.show(cx);
    shown.write(cx, "");
    assert_eq!(shown.written(cx).as_deref(), Some(""));
}

/// ラベルの一覧を開き、先頭の、選んである `bug` を外して閉じる。
fn remove_label(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    let frame = |cx: &mut TestAppContext, key: Option<&str>| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            match key {
                Some(key) => window.press(key, cx),
                None => window.click("choose-labels", cx),
            }
        })
        .unwrap();
    };
    frame(cx, None);
    cx.run_until_parked();
    frame(cx, Some("enter"));
    cx.run_until_parked();
    // 変更の答えは、次に進めるまで届かない。
    frame(cx, Some("escape"));
}

#[gpui_kit::test]
async fn labels_are_changed_from_the_page(cx: &mut TestAppContext) {
    let answer = |changing: Result<Value>, permission: &'static str| {
        move |variables: &Value| {
            if !variables["ids"].is_null() {
                changing.clone()
            } else if !variables["query"].is_null() {
                Ok(json!({ "repository": { "found": { "totalCount": 0, "nodes": [] } } }))
            } else {
                let mut data = issue(&timeline(0, &[], None));
                data["repository"]["viewerPermission"] = permission.into();
                Ok(data)
            }
        }
    };
    let fake = Fake::init(cx, answer(Err(Failure::RateLimited), "TRIAGE"));
    let (_project, github, handle, page) = open_page(cx, ItemKind::Issue).await;
    let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    cx.update(|cx| {
        let told = told.clone();
        cx.subscribe(&github, move |_, event, _| match event {
            GithubEvent::Changed(changed) => {
                assert_eq!(*changed, id(ItemKind::Issue));
                told.borrow_mut().push("changed");
            }
            GithubEvent::Notice(_) => told.borrow_mut().push("notice"),
            _ => {}
        })
        .detach();
    });
    let labels = |cx: &mut TestAppContext| {
        page.read_with(cx, |page, cx| {
            let (_, picker) = page
                .pickers
                .iter()
                .find(|(field, _)| *field == Field::Labels)
                .unwrap();
            picker.read(cx).selected().len()
        })
    };
    let change = json!({ "id": "I_1", "ids": ["L1"] });
    fake.take();

    // 失敗したら元に戻して知らせ、読み直す。
    remove_label(cx, handle);
    assert_eq!(labels(cx), 0);
    // 送っている間は、開けない。
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("choose-labels", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let sent = fake.take();
    assert_eq!(sent[0]["query"], "");
    assert_eq!(sent[1], change);
    assert_eq!(sent[2]["number"], 7);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(labels(cx), 1);
    assert_eq!(std::mem::take(&mut *told.borrow_mut()), ["notice"]);

    // 変えられたら、ほかの画面にも伝えて、読み直す。
    fake.answer(answer(Ok(json!({})), "TRIAGE"));
    remove_label(cx, handle);
    cx.run_until_parked();
    let sent = fake.take();
    assert_eq!(sent[1], change);
    assert_eq!(sent[2]["number"], 7);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(std::mem::take(&mut *told.borrow_mut()), ["changed"]);

    // 権限がなければ、開けない。
    fake.answer(answer(Ok(json!({})), "READ"));
    page.update(cx, DetailPage::load);
    cx.run_until_parked();
    fake.take();
    remove_label(cx, handle);
    cx.run_until_parked();
    assert_eq!(fake.take(), Vec::<Value>::new());
}

#[gpui_kit::test]
async fn a_comment_sent_from_a_closed_tab_does_not_come_back(cx: &mut TestAppContext) {
    let fake = Fake::init(cx, |variables| {
        Ok(if variables["subject"].is_null() {
            issue(&timeline(0, &[], None))
        } else {
            json!({})
        })
    });
    let shown = Shown::open(cx, ItemKind::Issue).await;
    shown.write(cx, "a");
    cx.update_window(shown.handle, |_, window, cx| {
        window.press(&secondary("enter"), cx);
    })
    .unwrap();
    // 答えが届く前に閉じる。
    cx.update_window(shown.handle, |_, window, cx| {
        shown
            .tabs
            .update(cx, |tabs, cx| tabs.close_github(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let sent = fake.take();
    assert_eq!(sent.last().unwrap()["body"], "a");

    shown.show(cx);
    shown.write(cx, "");
    assert_eq!(shown.written(cx).as_deref(), Some(""));
}

/// エディタのキー（`EditorTabs > Input` の割り当て）は、コメントの欄にも届く。
#[gpui_kit::test]
async fn the_keys_of_the_editor_do_not_change_the_comment_field(cx: &mut TestAppContext) {
    let fake = Fake::init(cx, |variables| {
        if variables["subject"].is_null() {
            Ok(issue(&timeline(0, &[], None)))
        } else {
            Err(Failure::RateLimited)
        }
    });
    let settings = tempfile::tempdir().unwrap();
    cx.update(|cx| Settings::init_with_file(Some(settings.path().join("settings.json")), cx));
    let shown = Shown::open(cx, ItemKind::Issue).await;
    shown.write(cx, "one");
    shown.press(cx, "enter");
    shown.write_more(cx, "two");
    for scheme in KeymapScheme::ALL {
        cx.update(|cx| Settings::set_keymap(scheme, cx));
        cx.run_until_parked();
        // エディタの「行の複製」「コメント」「選択範囲の拡張」「行の移動」。
        for key in [
            secondary("d"),
            secondary("/"),
            "alt-up".into(),
            "alt-shift-up".into(),
        ] {
            shown.press(cx, &key);
            assert_eq!(
                shown.written(cx).as_deref(),
                Some("one\ntwo"),
                "{scheme:?} {key}"
            );
        }
        shown.press(cx, &secondary("end"));
        // エディタでは行を消すキー。欄では、部品のとおり行の始めまで消す。
        if cfg!(target_os = "macos") {
            shown.press(cx, "cmd-down");
            shown.press(cx, "cmd-backspace");
            assert_eq!(shown.written(cx).as_deref(), Some("one\n"), "{scheme:?}");
            shown.press(cx, "cmd-z");
            assert_eq!(shown.written(cx).as_deref(), Some("one\ntwo"), "{scheme:?}");
        }
        // VS Code の組の、エディタの「次の行に改行を入れる」と同じキー。
        shown.press(cx, &secondary("enter"));
        assert_eq!(fake.posted(), ["one\ntwo"], "{scheme:?}");
        assert_eq!(shown.written(cx).as_deref(), Some("one\ntwo"), "{scheme:?}");
    }
}

/// 番号の本文。`large` なら、部品が画面のスレッドでは解析しない大きさ。
fn numbered(ix: usize, large: bool) -> String {
    let words = format!("{ix} word ").repeat(if large { 150 } else { 6 });
    format!("{words}\n\n").repeat(5)
}

/// 会話 `count` 件をすべて読んだ詳細を、`count` 件まで順に見せる。
async fn read_through(
    cx: &mut TestAppContext,
    count: usize,
    large: bool,
) -> (tempfile::TempDir, AnyWindowHandle, Entity<DetailPage>) {
    let nodes: Vec<Value> = (0..count)
        .map(|ix| {
            let mut body = numbered(ix, large);
            if ix == 1 {
                // 「続きを表示」が出る長さ。
                body.push_str(&"line\n\n".repeat(200));
            }
            comment(ix, &body)
        })
        .collect();
    Fake::init(cx, move |_| Ok(issue(&timeline(count, &nodes, None))));
    let (project, _github, handle, page) = open_page(cx, ItemKind::Issue).await;
    scroll_to_end(cx, handle, &page);
    (project, handle, page)
}

/// 会話を `distance` だけ進めて描く。描くまで、別のスレッドの仕事は進めない。
fn scroll(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    page: &Entity<DetailPage>,
    distance: f32,
) {
    page.update(cx, |page, cx| {
        page.list.scroll_by(px(distance));
        cx.notify();
    });
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

/// 終わりまで、少しずつ見せる。
fn scroll_to_end(cx: &mut TestAppContext, handle: AnyWindowHandle, page: &Entity<DetailPage>) {
    let mut last = None;
    loop {
        let top = page.read_with(cx, |page, _| page.list.logical_scroll_top());
        let top = (top.item_ix, top.offset_in_item);
        if last == Some(top) {
            return;
        }
        last = Some(top);
        scroll(cx, handle, page, 300.);
        cx.run_until_parked();
    }
}

fn made_bodies(cx: &mut TestAppContext, page: &Entity<DetailPage>) -> Vec<usize> {
    page.read_with(cx, |page, _| {
        let entries = page.entries.iter().enumerate();
        entries
            .filter(|(_, entry)| entry.body.is_some())
            .map(|(ix, _)| ix)
            .collect()
    })
}

#[gpui_kit::test]
async fn bodies_far_from_the_view_are_released(cx: &mut TestAppContext) {
    let (_project, handle, page) = read_through(cx, 160, false).await;
    let made = made_bodies(cx, &page);
    assert!(made.len() < KEPT_BODIES + 10, "{made:?}");
    assert!(made.contains(&159) && !made.contains(&80));

    // 開いた続きと、フォーカスのある本文は、離れても残す。
    page.read_with(cx, |page, _| page.list.scroll_to(ListOffset::default()));
    scroll(cx, handle, &page, 0.);
    cx.run_until_parked();
    let body = |cx: &mut TestAppContext, ix: usize| {
        page.read_with(cx, |page, _| page.entries[ix].body.clone())
    };
    let (focused, opened) = (body(cx, 0).unwrap(), body(cx, 1).unwrap());
    cx.update_window(handle, |_, window, cx| {
        focused.update(cx, |body, cx| body.focus(window, cx));
    })
    .unwrap();
    opened.update(cx, Body::show_whole);
    scroll_to_end(cx, handle, &page);
    assert_eq!(body(cx, 0), Some(focused));
    assert_eq!(body(cx, 1), Some(opened));
    assert_eq!(body(cx, 2), None);
}

/// 1 度に見える件数が残しておく件数より多くても、本文を作り直し続けないこと。
#[gpui_kit::test]
async fn bodies_in_a_tall_view_are_not_made_again_and_again(cx: &mut TestAppContext) {
    // 見えるのは 1 行だけで、解析は別のスレッドになる大きさ。
    let body = format!("LGTM\n\n<!-- {} -->", "a".repeat(6 * 1024));
    let nodes: Vec<Value> = (0..150).map(|ix| comment(ix, &body)).collect();
    Fake::init(cx, move |_| Ok(issue(&timeline(150, &nodes, None))));
    let (_project, _github, handle, page) = open_page(cx, ItemKind::Issue).await;
    cx.simulate_window_resize(handle, size(px(900.), px(6000.)));

    let bodies = |cx: &mut TestAppContext| -> Vec<_> {
        page.read_with(cx, |page, _| {
            let bodies = page.entries.iter().map(|entry| entry.body.as_ref());
            bodies.map(|body| body.map(Entity::entity_id)).collect()
        })
    };
    // 終わらないときに止まらないよう、進める回数を限る。
    let settle = |cx: &mut TestAppContext| (0..20_000).any(|_| !cx.executor().tick());
    for distance in [0., 1500., 1500., -900., 100_000., -100_000.] {
        scroll(cx, handle, &page, distance);
        assert!(settle(cx), "{distance}");
        let made = bodies(cx);
        assert!(made.iter().flatten().count() > KEPT_BODIES, "{distance}");
        for _ in 0..5 {
            scroll(cx, handle, &page, 0.);
            assert!(settle(cx), "{distance}");
        }
        assert_eq!(bodies(cx), made, "{distance}");
        // 見えているものは、どれも解析が済んで描けている。
        page.read_with(cx, |page, cx| {
            let shown: Vec<_> = page.shown_entries().collect();
            assert!(shown.len() > KEPT_BODIES, "{shown:?}");
            for ix in shown {
                let body = page.entries[ix].body.as_ref();
                assert!(
                    body.is_some_and(|body| !body.read(cx).is_pending(cx)),
                    "{ix}"
                );
            }
        });
    }
}

/// 大きい本文は別のスレッドで解析されるので、その間も高さが変わらないこと。
#[gpui_kit::test]
async fn going_back_to_released_bodies_does_not_move_the_page(cx: &mut TestAppContext) {
    let (_project, handle, page) = read_through(cx, 100, true).await;
    let made = made_bodies(cx, &page);
    assert!(made.len() < KEPT_BODIES + 10, "{made:?}");
    let height = |cx: &mut TestAppContext| {
        page.read_with(cx, |page, _| page.list.max_offset_for_scrollbar().y)
    };
    let expected = height(cx);
    while page.read_with(cx, |page, _| page.list.logical_scroll_top().item_ix) > 0 {
        // 描いた直後（解析の前）も、解析の後も、全体の高さは同じ。
        scroll(cx, handle, &page, -300.);
        assert_eq!(height(cx), expected);
        // 見えるときには、もう解析が済んでいる。
        page.read_with(cx, |page, cx| {
            let top = page
                .list
                .logical_scroll_top()
                .item_ix
                .saturating_sub(LEADING_ROWS);
            let body = page.entries[top].body.as_ref().unwrap();
            assert!(!body.read(cx).is_pending(cx), "{top}");
        });
        cx.run_until_parked();
        scroll(cx, handle, &page, 0.);
        assert_eq!(height(cx), expected);
    }
}

#[gpui_kit::test]
async fn refreshing_while_reading_does_not_start_another(cx: &mut TestAppContext) {
    let fake = Fake::init(cx, |_| Ok(issue(&timeline(0, &[], None))));
    let shown = Shown::open(cx, ItemKind::Issue).await;
    fake.take();
    let key = if cfg!(target_os = "macos") {
        secondary("r")
    } else {
        "f5".into()
    };
    cx.update_window(shown.handle, |_, window, cx| {
        for _ in 0..20 {
            window.press(&key, cx);
        }
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(fake.take().len(), 1);
    // 読み終えたら、また読める。
    shown.press(cx, &key);
    assert_eq!(fake.take().len(), 1);
}

#[gpui_kit::test]
async fn a_hidden_page_is_read_again_only_when_it_is_shown(cx: &mut TestAppContext) {
    let fake = Fake::init(cx, |variables| {
        Ok(if variables["number"] == 7 {
            issue(&timeline(0, &[], None))
        } else {
            json!({})
        })
    });
    let shown = Shown::open(cx, ItemKind::Issue).await;
    let front = PageKey::Create(id(ItemKind::Issue).repository, ItemKind::Issue);
    cx.update_window(shown.handle, |_, window, cx| {
        shown.tabs.update(cx, |tabs, cx| {
            tabs.open_github(&front, &shown.github, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    render(cx, shown.handle);
    fake.take();

    for _ in 0..3 {
        shown.github.update(cx, |_, cx| {
            cx.emit(GithubEvent::Changed(id(ItemKind::Issue)));
        });
        cx.run_until_parked();
        render(cx, shown.handle);
    }
    let reads = |fake: &Fake| fake.take().iter().filter(|it| it["number"] == 7).count();
    assert_eq!(reads(&fake), 0);
    shown.show(cx);
    assert_eq!(reads(&fake), 1);
}

#[gpui_kit::test]
async fn closed_drafts_are_forgotten(cx: &mut TestAppContext) {
    let fake = Fake::init(cx, |variables| {
        Ok(if variables["subject"].is_null() {
            issue(&timeline(0, &[], None))
        } else {
            json!({})
        })
    });
    let shown = Shown::open(cx, ItemKind::Issue).await;
    shown.write(cx, "a");
    shown.close(cx);
    assert_eq!(cx.update(Draft::count), 0);

    // 送っている途中で閉じたら、届くまでは残す。
    shown.show(cx);
    shown.write(cx, "b");
    cx.update_window(shown.handle, |_, window, cx| {
        window.press(&secondary("enter"), cx);
    })
    .unwrap();
    cx.update_window(shown.handle, |_, window, cx| {
        shown
            .tabs
            .update(cx, |tabs, cx| tabs.close_github(window, cx));
    })
    .unwrap();
    assert_eq!(cx.update(Draft::count), 1);
    cx.run_until_parked();
    assert_eq!(fake.posted(), ["b"]);
    assert_eq!(cx.update(Draft::count), 0);
}

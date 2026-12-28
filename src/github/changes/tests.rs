//! 偽の通信で、変更のタブを操作する。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gpui_kit::component::diff::{DiffLineRange, DiffSide};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, ElementId, Entity, SharedString,
    Subscription, TestAppContext, Window, WindowBounds, WindowOptions, point, px, size,
};
use serde_json::{Value, json};

use super::api::Verdict;
use super::{ChangesPage, Content};
use crate::git::Repository;
use crate::git::test_repo::init;
use crate::git_state::GitState;
use crate::github::client::{self, Failure, Request};
use crate::github::{Github, GithubEvent, GithubStore, ItemId, ItemKind, Refresh, RepositoryId};
use crate::trust::TrustStore;

const HEAD: &str = "1111111111111111111111111111111111111111";
const NEWER: &str = "2222222222222222222222222222222222222222";
const BEFORE: &str = "0000000000000000000000000000000000000000";
const PATCH: &str = "@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n@@ -20 +20 @@\n-old\n+new";

/// 応答の中身と、届いた問い合わせ。
struct Server {
    head: &'static str,
    is_own: bool,
    files: Vec<Value>,
    threads: Vec<Value>,
    /// GitHub にためてあるレビューのコメントの数。
    pending: Option<usize>,
    /// 変更のうち、断るものの名前。
    refuse: Option<&'static str>,
    /// ファイルを読まれる直前に、1 つずつ届くプッシュ。新しい版と、そのファイル。
    pushes: VecDeque<(&'static str, Vec<Value>)>,
    /// `pushes` が、ファイルを読まれた直後に届くか。
    is_push_after: bool,
    /// プッシュが続き、ファイルがいつも、版を読んだときと違う版になるか。
    is_unstable: bool,
    requests: Vec<Request>,
}

#[derive(Clone)]
struct FakeGithub(Arc<Mutex<Server>>);

impl FakeGithub {
    fn new(files: Vec<Value>, threads: Vec<Value>) -> Self {
        Self(Arc::new(Mutex::new(Server {
            head: HEAD,
            is_own: false,
            files,
            threads,
            pending: None,
            refuse: None,
            pushes: VecDeque::new(),
            is_push_after: false,
            is_unstable: false,
            requests: Vec::new(),
        })))
    }

    fn set(&self, change: impl FnOnce(&mut Server)) {
        change(&mut self.0.lock().unwrap());
    }

    fn answer(&self, request: &Request) -> client::Result<Value> {
        let mut server = self.0.lock().unwrap();
        server.requests.push(request.clone());
        let query = match request {
            Request::Get { path } => {
                let page: usize = path.rsplit('=').next().unwrap().parse().unwrap();
                let push = server.pushes.pop_front();
                let is_push_after = server.is_push_after;
                if let Some((head, files)) = push.clone().filter(|_| !is_push_after) {
                    (server.head, server.files) = (head, files);
                }
                let head = if server.is_unstable {
                    NEWER
                } else {
                    server.head
                };
                let files = server.files.chunks(100).nth(page - 1).unwrap_or_default();
                let answer = files.iter().map(|file| with_version(file, head)).collect();
                if let Some((head, files)) = push.filter(|_| is_push_after) {
                    (server.head, server.files) = (head, files);
                }
                return Ok(answer);
            }
            Request::GraphQl { query, .. } => *query,
        };
        if let Some(name) = mutation_name(request) {
            if server.refuse == Some(name) {
                return Err(Failure::Other("connection reset".into()));
            }
            return Ok(match name {
                "addPullRequestReview" => {
                    json!({ name: { "pullRequestReview": { "id": "REVIEW" } } })
                }
                "addPullRequestReviewThreadReply" => {
                    json!({ name: { "comment": { "state": "SUBMITTED" } } })
                }
                _ => json!({}),
            });
        }
        if !query.contains("pullRequest(") {
            return Err(Failure::Other("unexpected query".into()));
        }
        let pending = server
            .pending
            .map(|count| json!({ "id": "PENDING", "comments": { "totalCount": count } }));
        let pull_request = json!({
            "id": "PR", "title": "Improve", "headRefOid": server.head,
            "changedFiles": server.files.len(), "viewerDidAuthor": server.is_own,
            "reviews": { "nodes": pending.into_iter().collect::<Vec<_>>() },
            "reviewThreads": {
                "pageInfo": { "hasNextPage": false, "endCursor": null },
                "nodes": server.threads,
            },
        });
        Ok(json!({ "repository": { "pullRequest": pull_request } }))
    }

    /// 送った変更の名前と入力。
    fn mutations(&self) -> Vec<(&'static str, Value)> {
        let server = self.0.lock().unwrap();
        server
            .requests
            .iter()
            .filter_map(|request| {
                let Request::GraphQl { variables, .. } = request else {
                    return None;
                };
                Some((mutation_name(request)?, variables["input"].clone()))
            })
            .collect()
    }

    fn mutation_names(&self) -> Vec<&'static str> {
        self.mutations().into_iter().map(|(name, _)| name).collect()
    }
}

/// 実物と同じように、版の入った URL を付ける。消したファイルの URL は、消す前の版を指す。
fn with_version(file: &Value, head: &str) -> Value {
    let version = if file["status"] == "removed" {
        BEFORE
    } else {
        head
    };
    let mut file = file.clone();
    file["contents_url"] =
        format!("https://api.github.com/repos/me/repo/contents/a?ref={version}").into();
    file
}

fn mutation_name(request: &Request) -> Option<&'static str> {
    let Request::GraphQl { query, .. } = request else {
        return None;
    };
    let body = query.strip_prefix("mutation")?;
    Some(body.split_once("{\n  ")?.1.split_once('(')?.0)
}

fn file(name: &str, status: &str, patch: Option<&str>) -> Value {
    let mut json = json!({ "filename": name, "status": status, "additions": 2, "deletions": 2 });
    if let Some(patch) = patch {
        json["patch"] = patch.into();
    }
    json
}

fn thread(id: &str, path: &str, line: Option<usize>, resolved: bool) -> Value {
    json!({
        "id": id, "isResolved": resolved, "isOutdated": line.is_none(), "path": path,
        "line": line, "startLine": line, "originalLine": 7, "originalStartLine": 5,
        "diffSide": "RIGHT", "startDiffSide": "RIGHT", "subjectType": "LINE",
        "viewerCanReply": true,
        "comments": { "totalCount": 1, "nodes": [{
            "id": format!("C-{id}"), "author": null, "body": format!("body of {id}"),
            "createdAt": "2026-01-02T03:04:05Z", "state": "SUBMITTED",
        }] },
    })
}

struct Screen {
    handle: AnyWindowHandle,
    page: Entity<ChangesPage>,
    notices: Arc<Mutex<Vec<String>>>,
    /// 画面が変わるたびの、見せているファイルとスレッドの数。
    progress: Arc<Mutex<Vec<(usize, usize)>>>,
    _notices: Subscription,
    repository: tempfile::TempDir,
}

async fn open(cx: &mut TestAppContext, server: &FakeGithub) -> Screen {
    let repository = init();
    let root = repository.path().to_path_buf();
    let server = server.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
        GithubStore::init_with_file(None, cx);
        client::init(Arc::new(move |request, _| server.answer(request)), cx);
    });
    let git = Repository::discover(&root).unwrap();
    let github = cx.update(|cx| {
        TrustStore::init_trusting(&root, cx);
        let git = cx.new(|cx| GitState::new(git, cx));
        cx.new(|cx| Github::new(root, git, cx))
    });
    let notices = Arc::new(Mutex::new(Vec::new()));
    let subscription = cx.update(|cx| {
        let notices = notices.clone();
        cx.subscribe(&github, move |_, event: &GithubEvent, _| {
            if let GithubEvent::Notice(notice) = event {
                notices.lock().unwrap().push(notice.text());
            }
        })
    });
    let id = ItemId {
        repository: RepositoryId::parse("me/repo").unwrap(),
        kind: ItemKind::PullRequest,
        number: 5,
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(1200.), px(1200.)),
        ))),
        ..Default::default()
    };
    let progress = Arc::new(Mutex::new(Vec::new()));
    let seen = progress.clone();
    let (handle, page) = cx
        .update(|cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                let page = cx.new(|cx| ChangesPage::new(id, github, window, cx));
                cx.observe(&page, move |page, cx| {
                    let page = page.read(cx);
                    seen.lock()
                        .unwrap()
                        .push((page.files.len(), page.threads.len()));
                })
                .detach();
                page
            })
        })
        .await
        .expect("open test window");
    let screen = Screen {
        handle,
        page,
        notices,
        progress,
        _notices: subscription,
        repository,
    };
    screen.settle(cx);
    screen
}

impl Screen {
    /// 描き、読み直しも終える。
    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            self.frame(cx, |_, _| ());
        }
    }

    fn frame<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .expect("window is open")
    }

    fn has(&self, cx: &mut TestAppContext, id: &str) -> bool {
        self.frame(cx, |window, _| window.try_find(name(id)).is_some())
    }

    #[track_caller]
    fn click(&self, cx: &mut TestAppContext, id: &str) {
        self.frame(cx, |window, cx| window.click(name(id), cx));
        self.settle(cx);
    }

    fn update<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut ChangesPage, &mut Window, &mut Context<ChangesPage>) -> R,
    ) -> R {
        let page = self.page.clone();
        self.frame(cx, |window, cx| {
            page.update(cx, |page, cx| f(page, window, cx))
        })
    }

    /// `range` にコメント `text` を書く。
    fn write(&self, cx: &mut TestAppContext, range: &DiffLineRange, text: &str) {
        self.update(cx, |page, window, cx| page.comment_on(range, window, cx));
        self.type_text(cx, text);
    }

    fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        self.frame(cx, |window, cx| window.input(text, cx));
        self.settle(cx);
    }

    /// レビューの種類を、キーだけで選ぶ。
    fn choose_verdict(&self, cx: &mut TestAppContext, label: &str) {
        self.click(cx, "verdict");
        let downs = match label {
            "承認" => 2,
            "変更を要求" => 3,
            _ => 1,
        };
        for _ in 0..downs {
            self.frame(cx, |window, cx| window.press("down", cx));
        }
        self.frame(cx, |window, cx| window.press("enter", cx));
        self.settle(cx);
        let shown = self.frame(cx, |window, _| {
            window.find("verdict").label().unwrap().to_owned()
        });
        assert_eq!(shown, format!("レビューの種類: {label}"));
    }

    fn drafts(&self, cx: &TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            let page = self.page.read(cx);
            page.drafts
                .iter()
                .map(|draft| draft.text(cx).to_string())
                .collect()
        })
    }

    fn notices(&self) -> Vec<String> {
        self.notices.lock().unwrap().clone()
    }
}

fn name(id: &str) -> ElementId {
    ElementId::Name(SharedString::from(id.to_owned()))
}

fn lines(path: &str, start: usize, end: usize) -> DiffLineRange {
    DiffLineRange::new(path.to_owned(), DiffSide::Modified, start, end)
}

fn one_file() -> Vec<Value> {
    vec![file("src/a.rs", "modified", Some(PATCH))]
}

#[gpui_kit::test]
async fn files_and_their_threads_are_shown(cx: &mut TestAppContext) {
    let server = FakeGithub::new(
        vec![
            file("src/a.rs", "modified", Some(PATCH)),
            file("src/big.json", "modified", None),
        ],
        vec![
            thread("open", "src/a.rs", Some(2), false),
            thread("resolved", "src/a.rs", Some(3), true),
            thread("outdated", "src/a.rs", None, false),
            thread("gone", "src/gone.rs", None, false),
        ],
    );
    let screen = open(cx, &server).await;

    // 最初のファイルを出し、解決済みと、この版の行にないものは閉じておく。
    assert!(screen.has(cx, "comment:C-open"));
    assert!(!screen.has(cx, "comment:C-outdated"));
    screen.click(cx, "toggle-loose-threads");
    assert!(screen.has(cx, "comment:C-outdated"));
    assert!(!screen.has(cx, "comment:C-resolved"));
    screen.click(cx, "toggle:resolved");
    assert!(screen.has(cx, "comment:C-resolved"));

    // パッチのないファイルと、この版の変更にないファイル。
    screen.click(cx, "pr-file:src/big.json");
    let notice = |cx: &mut TestAppContext| {
        screen.frame(cx, |window, _| {
            let notice = window.find("pr-file-notice");
            notice.label().unwrap().to_owned()
        })
    };
    assert_eq!(notice(cx), "差分が大きいため、GitHub が省きました");
    screen.frame(cx, |window, cx| window.click("open-file-on-github", cx));
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/me/repo/pull/5/files")
    );
    screen.click(cx, "pr-file:src/gone.rs");
    assert_eq!(
        notice(cx),
        "見ている版では、このファイルは変更されていません"
    );
    screen.click(cx, "toggle-loose-threads");
    assert!(screen.has(cx, "comment:C-gone"));

    // 矢印キーでも選べる。
    screen.frame(cx, |window, cx| window.press("home", cx));
    screen.update(cx, |page, window, cx| {
        page.select_previous(&crate::git_log::SelectPrevious, window, cx);
    });
    screen.settle(cx);
    let shown = cx.read(|cx| {
        let shown = screen.page.read(cx).shown.as_ref().unwrap();
        assert!(matches!(shown.content, Content::Diff(_)));
        shown.file.path.clone()
    });
    assert_eq!(shown.as_ref(), "src/big.json");
}

#[gpui_kit::test]
async fn every_page_of_files_is_read(cx: &mut TestAppContext) {
    let files = (0..250)
        .map(|ix| file(&format!("{ix:03}.txt"), "added", None))
        .collect();
    let server = FakeGithub::new(files, Vec::new());
    let screen = open(cx, &server).await;

    assert_eq!(cx.read(|cx| screen.page.read(cx).rows.len()), 250);
    let server = server.0.lock().unwrap();
    let pages = server.requests.iter().filter_map(|request| match request {
        Request::Get { path } => Some(path.as_str()),
        Request::GraphQl { .. } => None,
    });
    assert_eq!(
        pages.collect::<Vec<_>>(),
        [1, 2, 3].map(|page| format!("repos/me/repo/pulls/5/files?per_page=100&page={page}"))
    );
}

#[gpui_kit::test]
async fn queued_comments_go_in_one_review_of_the_version_in_view(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    let screen = open(cx, &server).await;

    screen.write(cx, &lines("src/a.rs", 2, 2), "single");
    screen.click(cx, "queue:0");
    let across =
        DiffLineRange::new("src/a.rs", DiffSide::Original, 2, 3).with_end_side(DiffSide::Modified);
    screen.write(cx, &across, "range");
    screen.click(cx, "queue:1");
    assert_eq!(server.mutations(), []);

    screen.click(cx, "open-review");
    screen.type_text(cx, "summary");
    screen.choose_verdict(cx, "変更を要求");
    screen.click(cx, "submit-review");

    assert_eq!(
        server.mutations(),
        [(
            "addPullRequestReview",
            json!({
                "pullRequestId": "PR", "commitOID": HEAD,
                "event": "REQUEST_CHANGES", "body": "summary",
                "threads": [
                    { "path": "src/a.rs", "line": 2, "side": "RIGHT", "body": "single" },
                    {
                        "path": "src/a.rs", "line": 3, "side": "RIGHT",
                        "startLine": 2, "startSide": "LEFT", "body": "range",
                    },
                ],
            })
        )]
    );
    assert_eq!(screen.drafts(cx), [] as [&str; 0]);
    assert!(!screen.has(cx, "review-form"));
    assert!(!cx.read(|cx| screen.page.read(cx).has_draft(cx)));
    assert_eq!(screen.notices(), ["レビューを送りました"]);
}

#[gpui_kit::test]
async fn a_comment_and_a_reply_can_be_sent_at_once(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), vec![thread("open", "src/a.rs", Some(2), false)]);
    let screen = open(cx, &server).await;

    screen.write(cx, &lines("src/a.rs", 1, 3), "now");
    screen.click(cx, "send-now:0");
    screen.click(cx, "reply:open");
    screen.type_text(cx, "answer");
    screen.click(cx, "send-now:1");

    let sent = server.mutations();
    assert_eq!(
        server.mutation_names(),
        ["addPullRequestReview", "addPullRequestReviewThreadReply"]
    );
    assert_eq!(sent[0].1["event"], "COMMENT");
    assert_eq!(sent[0].1["threads"][0]["startLine"], 1);
    assert_eq!(
        sent[1].1,
        json!({ "pullRequestReviewThreadId": "open", "body": "answer" })
    );
    assert_eq!(screen.drafts(cx), [] as [&str; 0]);
}

#[gpui_kit::test]
async fn a_failed_comment_is_kept_and_not_sent_again(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    server.set(|server| server.refuse = Some("addPullRequestReview"));
    let screen = open(cx, &server).await;

    screen.write(cx, &lines("src/a.rs", 2, 2), "kept");
    screen.update(cx, |page, window, cx| {
        page.send_now(0, window, cx);
        // 送っている間は、もう一度押しても送らない。
        page.send_now(0, window, cx);
    });
    screen.settle(cx);

    assert_eq!(server.mutations().len(), 1);
    assert_eq!(screen.drafts(cx), ["kept"]);
    assert!(screen.has(cx, "send-now:0"));
    let notices = screen.notices();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("connection reset"), "{notices:?}");
    assert!(cx.read(|cx| screen.page.read(cx).has_draft(cx)));
}

#[gpui_kit::test]
async fn a_review_with_replies_continues_from_where_it_failed(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), vec![thread("open", "src/a.rs", Some(2), false)]);
    let screen = open(cx, &server).await;
    screen.write(cx, &lines("src/a.rs", 2, 2), "line");
    screen.click(cx, "queue:0");
    screen.click(cx, "reply:open");
    screen.type_text(cx, "answer");
    screen.click(cx, "queue:1");

    server.set(|server| server.refuse = Some("addPullRequestReviewThreadReply"));
    screen.click(cx, "open-review");
    // GitHub には、行へのコメントだけがたまっている。
    server.set(|server| server.pending = Some(1));
    screen.click(cx, "submit-review");
    assert_eq!(
        server.mutation_names(),
        ["addPullRequestReview", "addPullRequestReviewThreadReply"]
    );
    assert_eq!(server.mutations()[0].1.get("event"), None);
    assert_eq!(screen.drafts(cx), ["answer"]);

    server.set(|server| {
        server.refuse = None;
        server.requests.clear();
    });
    screen.click(cx, "submit-review");
    let sent = server.mutations();
    assert_eq!(
        server.mutation_names(),
        ["addPullRequestReviewThreadReply", "submitPullRequestReview"]
    );
    assert_eq!(sent[0].1["pullRequestReviewId"], "PENDING");
    assert_eq!(
        sent[1].1,
        json!({ "pullRequestReviewId": "PENDING", "event": "COMMENT" })
    );
    assert_eq!(screen.drafts(cx), [] as [&str; 0]);
}

#[gpui_kit::test]
async fn with_a_pending_review_comments_join_it(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    server.set(|server| server.pending = Some(2));
    let screen = open(cx, &server).await;

    screen.write(cx, &lines("src/a.rs", 2, 2), "line");
    screen.update(cx, |page, window, cx| page.send_now(0, window, cx));
    screen.settle(cx);
    assert_eq!(server.mutations(), []);

    screen.click(cx, "queue:0");
    screen.click(cx, "open-review");
    screen.choose_verdict(cx, "承認");
    screen.click(cx, "submit-review");
    assert_eq!(
        server.mutation_names(),
        ["addPullRequestReviewThread", "submitPullRequestReview"]
    );
    assert_eq!(server.mutations()[1].1["event"], "APPROVE");
}

#[gpui_kit::test]
async fn an_own_pull_request_can_only_be_commented_on(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    server.set(|server| server.is_own = true);
    let screen = open(cx, &server).await;

    screen.click(cx, "open-review");
    assert!(!screen.has(cx, "verdict"));
    // 送るものがなければ、理由を知らせる。
    screen.click(cx, "submit-review");
    assert_eq!(server.mutations(), []);
    assert_eq!(
        screen.notices(),
        ["本文を書くか、コメントをレビューにためてください"]
    );
}

#[gpui_kit::test]
async fn a_comment_stays_on_the_version_it_was_written_for(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    let screen = open(cx, &server).await;
    screen.write(cx, &lines("src/a.rs", 2, 2), "old");
    screen.click(cx, "queue:0");

    // コメントだけを読み直しても、見ている版は変わらない。
    server.set(|server| server.head = NEWER);
    screen.update(cx, ChangesPage::reload_review);
    screen.settle(cx);
    assert!(screen.has(cx, "behind"));

    screen.update(cx, ChangesPage::reload);
    screen.settle(cx);
    assert!(!screen.has(cx, "behind"));
    assert!(screen.has(cx, "draft-content:0"));

    // 新しい版の行へのコメントとは、1 つのレビューにまとめない。
    screen.write(cx, &lines("src/a.rs", 20, 20), "new");
    screen.click(cx, "queue:1");
    screen.click(cx, "open-review");
    screen.click(cx, "submit-review");
    assert_eq!(server.mutations(), []);

    screen.click(cx, "edit:1");
    screen.click(cx, "submit-review");
    let sent = server.mutations();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["commitOID"], HEAD);
    assert_eq!(screen.drafts(cx), ["new"]);
    cx.read(|cx| assert_eq!(screen.page.read(cx).verdict, Verdict::Comment));
}

#[gpui_kit::test]
async fn a_range_across_hunks_and_a_blank_comment_are_not_accepted(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    let screen = open(cx, &server).await;

    screen.write(cx, &lines("src/a.rs", 2, 20), "");
    assert_eq!(screen.drafts(cx), [] as [&str; 0]);
    assert_eq!(
        screen.notices(),
        ["離れた変更にまたがる範囲には、コメントを付けられません"]
    );

    screen.write(cx, &lines("src/a.rs", 2, 2), " ");
    screen.click(cx, "queue:0");
    screen.click(cx, "send-now:0");
    assert_eq!(server.mutations(), []);
    assert!(screen.has(cx, "send-now:0"));

    // 空のコメントは、確かめずに捨てる。
    screen.click(cx, "discard:0");
    assert_eq!(screen.drafts(cx), [] as [&str; 0]);
}

#[gpui_kit::test]
async fn a_failed_load_says_why(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    let screen = open(cx, &server).await;
    cx.update(|cx| client::init(Arc::new(|_, _| Err(Failure::RateLimited)), cx));

    screen.click(cx, "refresh");

    // 読めていたものは残す。
    assert!(screen.has(cx, "failure"));
    assert!(screen.has(cx, "pr-file:src/a.rs"));
}

/// 行がずれた、新しい版のファイル。
fn moved_file() -> Vec<Value> {
    let patch = "@@ -101,3 +101,3 @@\n one\n-two\n+2\n three";
    vec![file("src/a.rs", "modified", Some(patch))]
}

#[gpui_kit::test]
async fn a_push_while_files_are_read_never_mixes_versions(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    server.set(|server| server.pushes = [(NEWER, moved_file())].into());
    let screen = open(cx, &server).await;

    screen.write(cx, &lines("src/a.rs", 102, 102), "moved");
    screen.click(cx, "send-now:0");

    assert_eq!(server.mutations()[0].1["commitOID"], NEWER);
}

/// 版とファイルは並行して読むので、どちらが先に読まれても確かめられるように、順を変えて試す。
#[gpui_kit::test(iterations = 16)]
async fn a_push_before_deleted_files_are_read_is_noticed(cx: &mut TestAppContext) {
    push_around_deleted_files(false, cx).await;
}

#[gpui_kit::test(iterations = 16)]
async fn a_push_after_deleted_files_are_read_is_noticed(cx: &mut TestAppContext) {
    push_around_deleted_files(true, cx).await;
}

async fn push_around_deleted_files(is_push_after: bool, cx: &mut TestAppContext) {
    // 消したファイルの応答には、読んだ版が入っていない。
    let deleted = |patch| vec![file("src/a.rs", "removed", Some(patch))];
    let server = FakeGithub::new(deleted("@@ -1,2 +0,0 @@\n-one\n-two"), Vec::new());
    let moved = deleted("@@ -1,3 +0,0 @@\n-zero\n-one\n-two");
    server.set(|server| {
        server.pushes = [(NEWER, moved)].into();
        server.is_push_after = is_push_after;
    });
    let screen = open(cx, &server).await;

    // 見ている差分と同じ版に送る。
    let is_new = cx.read(|cx| {
        let patch = screen.page.read(cx).files[0].patch.clone().unwrap();
        patch.contains("zero")
    });
    let line = if is_new { 3 } else { 2 };
    let range = DiffLineRange::new("src/a.rs", DiffSide::Original, line, line);
    screen.write(cx, &range, "two");
    screen.click(cx, "send-now:0");

    let expected = if is_new { NEWER } else { HEAD };
    assert_eq!(server.mutations()[0].1["commitOID"], expected);
}

#[gpui_kit::test]
async fn files_of_an_unknown_version_are_not_shown(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    server.set(|server| server.is_unstable = true);
    let screen = open(cx, &server).await;

    // 読むたびに版が変われば、決めた回数でやめる。
    assert!(!screen.has(cx, "pr-file:src/a.rs"));
    assert!(server.0.lock().unwrap().requests.len() < 10);

    // 落ち着いてから読み直せば出る。
    server.set(|server| server.is_unstable = false);
    screen.click(cx, "refresh");
    assert!(screen.has(cx, "pr-file:src/a.rs"));

    // 読み直しで確かめられなければ、見ていた版のままにし、その版に送る。
    server.set(|server| server.is_unstable = true);
    screen.click(cx, "refresh");
    assert!(screen.has(cx, "failure"));
    screen.write(cx, &lines("src/a.rs", 2, 2), "same version");
    screen.click(cx, "send-now:0");
    assert_eq!(server.mutations()[0].1["commitOID"], HEAD);
}

#[gpui_kit::test]
async fn text_that_hides_or_reorders_characters_is_pointed_out(cx: &mut TestAppContext) {
    let hidden = "@@ -1,2 +1,2 @@\n let a = 1;\n-old\n+if admin\u{202e} \u{2066}// check\u{2069}";
    let fine = "@@ -1 +1,2 @@\n-\u{feff}one\n+שלום \u{200f}(1)\n+👨\u{200d}👩\u{200d}👧 ❤\u{fe0f}";
    let server = FakeGithub::new(
        vec![
            file("a.rs", "modified", Some(hidden)),
            file("b.rs", "modified", Some(fine)),
            file("c\u{202e}txt.exe", "modified", Some(PATCH)),
        ],
        Vec::new(),
    );
    let screen = open(cx, &server).await;

    let warning = screen.frame(cx, |window, _| {
        window
            .try_find("hidden-text")
            .and_then(|warning| warning.label().map(str::to_owned))
    });
    let warning = warning.expect("警告が出る");
    assert!(warning.contains("+2"), "{warning}");
    screen.click(cx, "pr-file:b.rs");
    assert!(!screen.has(cx, "hidden-text"));

    // 名前は、並びを変えられない形で出す。
    screen.frame(cx, |window, _| {
        let row = window.find(name("pr-file:c\u{202e}txt.exe"));
        assert_eq!(row.label(), Some("c‹U+202E›txt.exe"));
    });
}

#[gpui_kit::test]
async fn threads_without_a_line_are_drawn_a_few_at_a_time(cx: &mut TestAppContext) {
    for count in [300, 2000] {
        let threads = (0..count)
            .map(|ix| thread(&format!("{ix}"), "src/a.rs", None, false))
            .collect();
        let server = FakeGithub::new(one_file(), threads);
        let screen = open(cx, &server).await;
        let drawn = |cx: &mut TestAppContext| -> Vec<usize> {
            screen.frame(cx, |window, _| {
                (0..count)
                    .filter(|ix| window.try_find(name(&format!("comment:C-{ix}"))).is_some())
                    .collect()
            })
        };

        // 閉じている間は、数だけを出す。
        assert_eq!(drawn(cx), [] as [usize; 0]);
        let label = screen.frame(cx, |window, _| {
            window.find("loose-threads").label().unwrap().to_owned()
        });
        assert!(label.contains(&count.to_string()), "{label}");

        screen.click(cx, "toggle-loose-threads");
        assert_eq!(drawn(cx), [0, 1, 2, 3, 4]);
        screen.click(cx, "next-loose-threads");
        assert_eq!(drawn(cx), [5, 6, 7, 8, 9]);

        // 書きかけの返信は、ページを替えても閉じても、そのスレッドと一緒に見える。
        screen.click(cx, "reply:7");
        screen.type_text(cx, "answer");
        screen.click(cx, "next-loose-threads");
        assert_eq!(drawn(cx), [7, 10, 11, 12, 13, 14]);
        screen.click(cx, "toggle-loose-threads");
        assert_eq!(drawn(cx), [7]);
        assert!(screen.has(cx, "draft-content:0") || screen.has(cx, "send-now:0"));
        assert_eq!(screen.drafts(cx), ["answer"]);
    }
}

#[gpui_kit::test]
async fn refreshing_by_key_while_loading_does_not_start_again(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), Vec::new());
    let screen = open(cx, &server).await;
    server.set(|server| server.requests.clear());

    let sent = || server.0.lock().unwrap().requests.len();
    let refresh = |cx: &mut TestAppContext| {
        screen.frame(cx, |window, cx| {
            window.focus(&screen.page.read(cx).focus_handle.clone(), cx);
            window.dispatch_action(Box::new(Refresh), cx);
        });
    };
    refresh(cx);
    // 1 つ送るたびに、読み終えていなければもう一度押す。
    for _ in 0..20 {
        let before = sent();
        while sent() == before && cx.executor().tick() {}
        if cx.read(|cx| screen.page.read(cx).load.is_none()) {
            break;
        }
        refresh(cx);
    }
    screen.settle(cx);
    let first = sent();
    assert!(first <= 3, "{first}");

    // 読み終えたら、また読み直せる。
    refresh(cx);
    screen.settle(cx);
    assert!(sent() > first);
}

#[gpui_kit::test]
async fn a_small_pull_request_takes_two_requests(cx: &mut TestAppContext) {
    let server = FakeGithub::new(one_file(), vec![thread("a", "src/a.rs", Some(2), false)]);
    let screen = open(cx, &server).await;
    assert!(screen.has(cx, "comment:C-a"));
    assert_eq!(server.0.lock().unwrap().requests.len(), 2);
}

#[gpui_kit::test]
async fn comments_are_shown_before_every_file_is_read(cx: &mut TestAppContext) {
    let files = (0..250)
        .map(|ix| file(&format!("{ix:03}.txt"), "added", None))
        .collect();
    let threads = vec![
        thread("first", "000.txt", None, false),
        thread("last", "249.txt", None, false),
    ];
    let server = FakeGithub::new(files, threads);
    let screen = open(cx, &server).await;

    let progress = screen.progress.lock().unwrap().clone();
    // まだ読んでいないファイルを、変更にないファイルとして出さない。
    assert!(progress.contains(&(100, 2)), "{progress:?}");
    assert_eq!(progress.last(), Some(&(250, 2)));
}

#[gpui_kit::test(iterations = 8)]
async fn reading_does_not_go_on_with_a_later_trust(cx: &mut TestAppContext) {
    // 並行して読む間（1）と、続きのファイルを読む間（2・3）に取り消す。
    for stop in 1..=3 {
        let files = (0..250)
            .map(|ix| file(&format!("{ix:03}.txt"), "added", None))
            .collect();
        let server = FakeGithub::new(files, Vec::new());
        let screen = open(cx, &server).await;
        let root = screen.repository.path().to_path_buf();
        let sent = || server.0.lock().unwrap().requests.len();
        assert_eq!(sent(), 4);

        server.set(|server| server.requests.clear());
        screen.update(cx, ChangesPage::reload);
        while sent() < stop && cx.executor().tick() {}
        cx.update(|cx| {
            TrustStore::revoke(&root, cx);
            TrustStore::trust(root, cx);
        });
        screen.settle(cx);
        assert_eq!(sent(), stop);
        cx.read(|cx| {
            let page = screen.page.read(cx);
            assert!(matches!(page.failure, Some(Failure::Revoked)));
            assert!(page.load.is_none());
        });
    }
}

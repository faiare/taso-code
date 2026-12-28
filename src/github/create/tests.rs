use std::path::Path;
use std::sync::{Arc, Mutex};

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Entity, TestAppContext, Window,
    WindowBounds, WindowOptions, point, px, size,
};
use serde_json::{Value, json};

use super::CreatePage;
use crate::git::Repository;
use crate::git::test_repo::{commit, git, init};
use crate::git_state::GitState;
use crate::github::client::{self, Failure, Request};
use crate::github::fields::{Choice, ChoiceValue, Field};
use crate::github::{Github, GithubEvent, GithubStore, ItemId, ItemKind, RepositoryId};
use crate::test_wait::wait_until;
use crate::trust::TrustStore;

type Answer = Box<dyn Fn(&str, &Value) -> Option<client::Result<Value>> + Send + Sync>;

struct Opened {
    handle: AnyWindowHandle,
    page: Entity<CreatePage>,
    git: Entity<GitState>,
    /// 送った変更の、文と値。
    sent: Arc<Mutex<Vec<(String, Value)>>>,
    /// 作ったもの（`None`）と、知らせ。
    events: Arc<Mutex<Vec<Result<ItemId, String>>>>,
}

/// `them/repo` に作る画面を開く。`answer` が答えない問い合わせには、書き込めるリポジトリとして答える。
async fn open(
    cx: &mut TestAppContext,
    dir: &Path,
    kind: ItemKind,
    repository: Value,
    answer: Answer,
) -> Opened {
    cx.update(gpui_kit::init);
    cx.update(crate::keymap::init);
    cx.update(|cx| GithubStore::init_with_file(None, cx));
    cx.update(|cx| TrustStore::init_trusting(dir, cx));
    let sent = Arc::<Mutex<Vec<(String, Value)>>>::default();
    let log = sent.clone();
    cx.update(|cx| {
        client::init(
            Arc::new(move |request, _| {
                let Request::GraphQl { query, variables } = request else {
                    panic!("{request:?}");
                };
                if query.starts_with("mutation") {
                    log.lock()
                        .unwrap()
                        .push(((*query).to_owned(), variables.clone()));
                }
                if let Some(answer) = answer(query, variables) {
                    return answer;
                }
                if query.contains("created:") {
                    return Ok(json!({ "created": { "item": { "id": "NEW", "number": 7 } } }));
                }
                let mut data = json!({
                    "viewer": { "login": "me" },
                    "repository": {
                        "id": "R",
                        "viewerPermission": "WRITE",
                        "defaultBranchRef": { "name": "main" },
                    },
                });
                for (key, value) in repository.as_object().unwrap() {
                    data["repository"][key] = value.clone();
                }
                Ok(data)
            }),
            cx,
        );
    });
    let repository = Repository::discover(dir).unwrap();
    let git = cx.new(|cx| GitState::new(repository, cx));
    let github = cx.new(|cx| Github::new(dir.to_path_buf(), git.clone(), cx));
    let events = Arc::<Mutex<Vec<Result<ItemId, String>>>>::default();
    let heard = events.clone();
    cx.update(|cx| {
        cx.subscribe(&github, move |_, event, _| match event {
            GithubEvent::Created(id) => heard.lock().unwrap().push(Ok(id.clone())),
            GithubEvent::Notice(notice) => {
                heard.lock().unwrap().push(Err(format!("{notice:?}")));
            }
            _ => {}
        })
        .detach();
    });
    let (handle, page) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(900.), px(1200.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let repository = RepositoryId::parse("them/repo").unwrap();
                    cx.new(|cx| CreatePage::new(repository, kind, github, window, cx))
                },
            )
        })
        .await
        .expect("open test window");
    let opened = Opened {
        handle,
        page,
        git,
        sent,
        events,
    };
    wait_until(cx, |cx| {
        cx.read(|cx| {
            opened.page.read(cx).form().is_some() && opened.git.read(cx).full_reloads() > 0
        })
    });
    opened
}

fn unanswered() -> Answer {
    Box::new(|_, _| None)
}

impl Opened {
    fn frame<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        result
    }

    fn click(&self, cx: &mut TestAppContext, id: &str) {
        let id = ElementId::Name(id.to_owned().into());
        self.frame(cx, |window, cx| window.click(id, cx));
    }

    fn has(&self, cx: &mut TestAppContext, id: &str) -> bool {
        let id = ElementId::Name(id.to_owned().into());
        self.frame(cx, |window, _| window.try_find(id).is_some())
    }

    fn write(&self, cx: &mut TestAppContext, title: &str, body: &str) {
        let (title_input, body_input) = cx.read(|cx| {
            (
                self.page.read(cx).title.clone(),
                self.page.read(cx).body.clone(),
            )
        });
        self.frame(cx, |window, cx| {
            title_input.update(cx, |input, cx| {
                input.set_value(title.to_owned(), window, cx);
            });
            body_input.update(cx, |input, cx| input.set_value(body.to_owned(), window, cx));
        });
    }

    fn texts(&self, cx: &TestAppContext) -> (String, String) {
        cx.read(|cx| {
            let page = self.page.read(cx);
            (
                page.title.read(cx).value().to_string(),
                page.body.read(cx).value().to_string(),
            )
        })
    }

    fn select(&self, cx: &mut TestAppContext, field: Field, id: &str) {
        let choice = Choice {
            id: id.into(),
            value: ChoiceValue::User {
                login: id.into(),
                name: None,
            },
        };
        self.page.update(cx, |page, cx| {
            for (own, picker) in &page.pickers {
                if *own == field {
                    picker.update(cx, |picker, cx| {
                        picker.set_selected(vec![choice.clone()], cx);
                    });
                }
            }
        });
    }

    fn can_create(&self, cx: &TestAppContext) -> bool {
        cx.read(|cx| {
            let page = self.page.read(cx);
            let can_create = page.can_create(cx);
            // ボタンの有効・無効と、押したときに送れるかを食い違わせない。
            assert_eq!(page.draft(cx).is_some(), can_create);
            can_create
        })
    }

    fn has_draft(&self, cx: &TestAppContext) -> bool {
        cx.read(|cx| self.page.read(cx).has_draft(cx))
    }

    fn sent(&self) -> Vec<(String, Value)> {
        self.sent.lock().unwrap().clone()
    }
}

fn created(kind: ItemKind) -> ItemId {
    ItemId {
        repository: RepositoryId::parse("them/repo").unwrap(),
        kind,
        number: 7,
    }
}

/// 自分のフォーク（`origin`）と元のリポジトリ（`upstream`）を持ち、`feature` に 1 件コミットした
/// リポジトリ。`feature` は `pushed` なら `origin` にもある。
fn fork(pushed: bool) -> tempfile::TempDir {
    let dir = init();
    let path = dir.path();
    git(
        path,
        &["remote", "add", "origin", "https://github.com/me/repo.git"],
    );
    git(
        path,
        &[
            "remote",
            "add",
            "upstream",
            "https://github.com/them/repo.git",
        ],
    );
    git(path, &["update-ref", "refs/remotes/upstream/main", "HEAD"]);
    git(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(path, &["switch", "-q", "-c", "feature"]);
    commit(path, "a.txt", "Add a");
    if pushed {
        git(path, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    }
    dir
}

#[gpui_kit::test]
async fn an_issue_is_created_once_and_then_its_fields_are_set(cx: &mut TestAppContext) {
    let dir = init();
    let it = open(cx, dir.path(), ItemKind::Issue, json!({}), unanswered()).await;
    assert!(!it.has_draft(cx));
    assert!(!it.can_create(cx));

    it.write(cx, " 題 ", "本文");
    it.select(cx, Field::Labels, "L");
    it.select(cx, Field::Assignees, "U");
    assert!(it.has_draft(cx));
    it.click(cx, "create-item");
    // 作れた後に、もう一度作らせない。
    it.page.update(cx, CreatePage::submit);
    cx.run_until_parked();

    let sent = it.sent();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(
        sent[0].1,
        json!({ "repository": "R", "title": "題", "body": "本文", "template": null })
    );
    assert_eq!(sent[1].1, json!({ "id": "NEW", "ids": ["U"] }));
    assert_eq!(sent[2].1, json!({ "id": "NEW", "ids": ["L"] }));
    assert_eq!(*it.events.lock().unwrap(), [Ok(created(ItemKind::Issue))]);
}

#[gpui_kit::test]
async fn a_failure_keeps_the_text_and_does_not_send_it_again(cx: &mut TestAppContext) {
    let dir = init();
    let answer: Answer = Box::new(|query, _| {
        query
            .contains("created:")
            .then(|| Err(Failure::Other("offline".into())))
    });
    let it = open(cx, dir.path(), ItemKind::Issue, json!({}), answer).await;
    it.write(cx, "題", "本文");
    it.select(cx, Field::Labels, "L");

    it.click(cx, "create-item");

    assert_eq!(it.sent().len(), 1);
    assert_eq!(it.texts(cx), ("題".into(), "本文".into()));
    assert!(it.has(cx, "create-failure"));
    // 直して、自分で送り直せる。
    assert!(it.can_create(cx));
    assert!(it.events.lock().unwrap().is_empty());
}

#[gpui_kit::test]
async fn fields_that_could_not_be_set_are_told_after_creating(cx: &mut TestAppContext) {
    let dir = init();
    let answer: Answer = Box::new(|query, _| {
        query
            .contains("addLabels")
            .then(|| Err(Failure::Forbidden("no labels".into())))
    });
    let it = open(cx, dir.path(), ItemKind::Issue, json!({}), answer).await;
    it.write(cx, "題", "");
    it.select(cx, Field::Labels, "L");
    it.select(cx, Field::Assignees, "U");

    it.click(cx, "create-item");

    let events = it.events.lock().unwrap().clone();
    let [Ok(id), Err(notice)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(*id, created(ItemKind::Issue));
    assert!(notice.contains("#7"), "{notice}");
    assert!(notice.contains("ラベル: "), "{notice}");
    assert!(notice.contains("no labels"), "{notice}");
    assert!(!notice.contains("担当: "), "{notice}");
}

#[gpui_kit::test]
async fn the_only_template_is_filled_in_and_is_not_a_draft(cx: &mut TestAppContext) {
    let dir = init();
    let repository = json!({
        "issueTemplates": [{
            "name": "Bug", "title": "[bug] ", "body": "手順:\r\n",
            "labels": { "nodes": [{ "id": "L", "name": "bug", "color": "ff0000" }] },
            "assignees": { "nodes": [] },
        }],
    });
    let it = open(cx, dir.path(), ItemKind::Issue, repository, unanswered()).await;

    assert_eq!(it.texts(cx), ("[bug] ".into(), "手順:\n".into()));
    assert!(!it.has_draft(cx));
    let labels = cx.read(|cx| {
        let page = it.page.read(cx);
        let (_, picker) = &page.pickers[1];
        picker.read(cx).selected().len()
    });
    assert_eq!(labels, 1);

    // 書いた本文は、確かめずに雛形で消さない。読み直しでも消さない。
    it.write(cx, "[bug] ", "書いた");
    it.frame(cx, |window, cx| {
        it.page.update(cx, |page, cx| {
            page.choose_template(None, window, cx);
            page.load(window, cx);
        });
    });
    assert_eq!(it.texts(cx).1, "書いた");
    assert!(it.frame(cx, Window::has_active_dialog));
    it.click(cx, "ok");
    assert_eq!(it.texts(cx), (String::new(), String::new()));
}

#[gpui_kit::test]
async fn several_templates_are_offered_and_forms_are_left_to_github(cx: &mut TestAppContext) {
    let dir = init();
    let repository = json!({
        "issueTemplates": [{ "name": "Bug", "body": "b" }, { "name": "Idea", "body": "i" }],
        "object": { "entries": [{ "name": "form.yml" }] },
    });
    let it = open(cx, dir.path(), ItemKind::Issue, repository, unanswered()).await;
    assert_eq!(it.texts(cx).1, "");
    assert!(it.has(cx, "open-issue-forms"));

    it.click(cx, "choose-template");
    it.frame(cx, |window, cx| window.input("Idea", cx));
    it.frame(cx, |window, cx| window.press("enter", cx));

    assert_eq!(it.texts(cx).1, "i");
    assert!(!it.has(cx, "command"));
}

#[gpui_kit::test]
async fn without_permission_the_fields_are_left_to_the_template(cx: &mut TestAppContext) {
    let dir = init();
    let repository = json!({
        "viewerPermission": "READ",
        "issueTemplates": [{ "name": "Bug", "body": "b" }],
    });
    let it = open(cx, dir.path(), ItemKind::Issue, repository, unanswered()).await;
    it.write(cx, "題", "b");
    it.click(cx, "choose-labels");
    assert!(!it.has(cx, "command"));

    it.click(cx, "create-item");

    let sent = it.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["template"], "Bug");
}

#[gpui_kit::test]
async fn settings_that_could_not_be_read_can_be_read_again(cx: &mut TestAppContext) {
    let dir = init();
    let it = open(cx, dir.path(), ItemKind::Issue, json!({}), unanswered()).await;
    it.write(cx, "題", "本文");
    cx.update(|cx| client::init(Arc::new(|_, _| Err(Failure::NotAuthenticated)), cx));
    it.frame(cx, |window, cx| {
        it.page.update(cx, |page, cx| page.load(window, cx));
    });

    assert!(it.has(cx, "reload-form"));
    assert!(!it.can_create(cx));
    assert_eq!(it.texts(cx), ("題".into(), "本文".into()));
}

#[gpui_kit::test]
async fn a_pull_request_from_a_fork_names_its_owner(cx: &mut TestAppContext) {
    let dir = fork(true);
    let repository = json!({ "pullRequestTemplates": [{ "filename": "a.md", "body": "雛形" }] });
    let it = open(
        cx,
        dir.path(),
        ItemKind::PullRequest,
        repository,
        unanswered(),
    )
    .await;
    wait_until(cx, |cx| it.can_create(cx));
    // コミットが 1 つなので、その件名。
    assert_eq!(it.texts(cx), ("Add a".into(), "雛形".into()));
    assert!(!it.has_draft(cx));
    assert!(it.has(cx, "change:commit:a.txt"));
    it.select(cx, Field::Reviewers, "U");

    it.click(cx, "create-as-draft");
    it.click(cx, "create-item");

    let sent = it.sent();
    assert_eq!(
        sent[0].1,
        json!({
            "repository": "R", "title": "Add a", "body": "雛形", "base": "main",
            "head": "me:feature", "headRepository": null, "draft": true,
        })
    );
    assert_eq!(sent[1].1["users"], json!(["U"]));
    assert_eq!(
        *it.events.lock().unwrap(),
        [Ok(created(ItemKind::PullRequest))]
    );
}

#[gpui_kit::test]
async fn several_commits_take_the_name_of_the_branch(cx: &mut TestAppContext) {
    let dir = fork(false);
    commit(dir.path(), "b.txt", "Add b");
    git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/feature", "HEAD"],
    );
    let it = open(
        cx,
        dir.path(),
        ItemKind::PullRequest,
        json!({}),
        unanswered(),
    )
    .await;
    wait_until(cx, |cx| it.can_create(cx));
    assert_eq!(it.texts(cx).0, "feature");

    // 書いた題は、ブランチを選び直しても変えない。
    it.write(cx, "自分の題", "");
    it.click(cx, "choose-head");
    it.frame(cx, |window, cx| window.input("main", cx));
    it.frame(cx, |window, cx| window.press("enter", cx));
    wait_until(cx, |cx| it.has(cx, "no-commits"));
    assert_eq!(it.texts(cx).0, "自分の題");
    assert!(!it.can_create(cx));
}

#[gpui_kit::test]
async fn an_unpushed_branch_is_pushed_only_after_asking(cx: &mut TestAppContext) {
    let dir = fork(false);
    // 送る先だけを、手元のリポジトリに替える。
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare"]);
    let path = remote.path().display().to_string();
    git(
        dir.path(),
        &["remote", "set-url", "--push", "origin", &path],
    );
    let it = open(
        cx,
        dir.path(),
        ItemKind::PullRequest,
        json!({}),
        unanswered(),
    )
    .await;
    wait_until(cx, |cx| it.has(cx, "change:commit:a.txt"));
    let pushed = || !git(remote.path(), &["for-each-ref"]).is_empty();
    assert!(!it.can_create(cx));

    it.click(cx, "push-source");
    assert!(!pushed());
    it.click(cx, "ok");

    wait_until(cx, |cx| it.can_create(cx));
    assert!(pushed());
    assert!(!it.has(cx, "push-source"));
    assert_eq!(it.sent(), []);
}

#[gpui_kit::test]
async fn a_base_that_was_not_fetched_can_still_be_used(cx: &mut TestAppContext) {
    let dir = fork(true);
    git(
        dir.path(),
        &["update-ref", "-d", "refs/remotes/upstream/main"],
    );
    let it = open(
        cx,
        dir.path(),
        ItemKind::PullRequest,
        json!({}),
        unanswered(),
    )
    .await;

    wait_until(cx, |cx| it.can_create(cx));

    assert!(it.has(cx, "fetch-base"));
    assert_eq!(it.texts(cx).0, "feature");
}

#[gpui_kit::test]
async fn a_fork_with_the_same_owner_is_told_by_its_id(cx: &mut TestAppContext) {
    let dir = fork(true);
    git(
        dir.path(),
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/them/copy.git",
        ],
    );
    let answer: Answer = Box::new(|query, variables| {
        (query.contains("{id}}") && variables["name"] == "copy")
            .then(|| Ok(json!({ "repository": { "id": "COPY" } })))
    });
    let it = open(cx, dir.path(), ItemKind::PullRequest, json!({}), answer).await;
    wait_until(cx, |cx| it.can_create(cx));

    it.click(cx, "create-item");

    let sent = it.sent();
    assert_eq!(sent[0].1["head"], "feature");
    assert_eq!(sent[0].1["headRepository"], "COPY");
}

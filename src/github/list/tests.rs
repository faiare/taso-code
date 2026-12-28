use std::path::Path;
use std::sync::{Arc, Mutex};

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, MouseButton, TestAppContext,
    WindowBounds, WindowOptions, point, px, size,
};
use serde_json::{Value, json};

use super::{CATCH_UP_INTERVAL, CATCH_UP_LIMIT, ItemList};
use crate::git::Repository;
use crate::git::test_repo::{git, init};
use crate::git_state::GitState;
use crate::github::client::{self, Failure, Request, Result};
use crate::github::{Github, GithubEvent, GithubStore, ItemId, ItemKind};
use crate::trust::TrustStore;

type Answer = Box<dyn Fn(&Value) -> Result<Value> + Send>;

/// 送った問い合わせの値を覚え、決めた答えを返す、偽の GitHub。
#[derive(Clone)]
struct FakeGithub {
    sent: Arc<Mutex<Vec<Value>>>,
    answer: Arc<Mutex<Answer>>,
}

impl FakeGithub {
    fn new(answer: impl Fn(&Value) -> Result<Value> + Send + 'static) -> Self {
        Self {
            sent: Arc::default(),
            answer: Arc::new(Mutex::new(Box::new(answer))),
        }
    }

    fn set(&self, answer: impl Fn(&Value) -> Result<Value> + Send + 'static) {
        *self.answer.lock().unwrap() = Box::new(answer);
    }

    fn install(&self, cx: &mut TestAppContext) {
        let fake = self.clone();
        cx.update(|cx| {
            client::init(
                Arc::new(move |request, _| {
                    let Request::GraphQl { variables, .. } = request else {
                        panic!("{request:?}");
                    };
                    fake.sent.lock().unwrap().push(variables.clone());
                    (fake.answer.lock().unwrap())(variables)
                }),
                cx,
            );
        });
    }

    /// これまでに送った検索の文。
    fn searches(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        sent.iter()
            .map(|it| it["search"].as_str().unwrap().to_owned())
            .collect()
    }

    fn count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    fn last(&self) -> Value {
        self.sent.lock().unwrap().last().unwrap().clone()
    }
}

fn node(number: u64, title: &str) -> Value {
    json!({
        "number": number, "title": title, "updatedAt": "2026-12-27T17:05:43Z", "state": "OPEN",
        "author": { "__typename": "User", "login": "alice" },
        "labels": { "nodes": [{ "name": "bug", "color": "ff0000" }] },
        "assignees": { "nodes": [{ "login": "bob" }] },
        "comments": { "totalCount": 3 },
    })
}

fn answer(repository: &str, count: usize, next: Option<&str>, nodes: &[Value]) -> Value {
    json!({
        "repository": { "nameWithOwner": repository },
        "search": {
            "issueCount": count,
            "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
            "nodes": nodes,
        }
    })
}

/// 2 件を返す。
#[expect(clippy::unnecessary_wraps, reason = "答えの形に合わせる")]
fn two(_: &Value) -> Result<Value> {
    Ok(answer(
        "them/repo",
        2,
        None,
        &[node(1, "First"), node(2, "Second")],
    ))
}

struct Fixture {
    window: AnyWindowHandle,
    list: Entity<ItemList>,
    github: Entity<Github>,
    events: Arc<Mutex<Vec<String>>>,
    project: tempfile::TempDir,
}

/// `remotes`（名前と `所有者/リポジトリ`）のあるプロジェクトの一覧を、幅 250 のウィンドウで見せる。
async fn open(
    cx: &mut TestAppContext,
    kind: ItemKind,
    remotes: &[(&str, &str)],
    fake: &FakeGithub,
) -> Fixture {
    let project = init();
    for (name, repository) in remotes {
        add_remote(project.path(), name, repository);
    }
    cx.update(gpui_kit::init);
    cx.update(crate::keymap::init);
    cx.update(|cx| GithubStore::init_with_file(None, cx));
    fake.install(cx);
    let repository = Repository::discover(project.path()).unwrap();
    let root = project.path().to_path_buf();
    let github = cx.update(|cx| {
        TrustStore::init_trusting(&root, cx);
        let git = cx.new(|cx| GitState::new(repository, cx));
        cx.new(|cx| Github::new(root, git, cx))
    });
    cx.run_until_parked();
    let events = Arc::new(Mutex::new(Vec::new()));
    let (window, list) = cx
        .update(|cx| {
            let seen = events.clone();
            let shown = github.clone();
            cx.subscribe(&github, move |_, event, _| {
                let text = match event {
                    GithubEvent::Open(id) => format!("open {}", id.url()),
                    GithubEvent::Create(kind) => format!("create {kind:?}"),
                    _ => return,
                };
                seen.lock().unwrap().push(text);
            })
            .detach();
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(250.), px(500.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| ItemList::new(kind, shown, window, cx)),
            )
        })
        .await
        .expect("open test window");
    cx.run_until_parked();
    let fixture = Fixture {
        window,
        list,
        github,
        events,
        project,
    };
    assert_eq!(fake.count(), 0, "見せるまでは読まない");
    fixture.show(cx, true);
    fixture
}

fn add_remote(dir: &Path, name: &str, repository: &str) {
    let url = format!("https://github.com/{repository}.git");
    git(dir, &["remote", "add", name, &url]);
}

fn id(text: &str) -> ElementId {
    ElementId::Name(text.to_owned().into())
}

impl Fixture {
    fn show(&self, cx: &mut TestAppContext, visible: bool) {
        self.list
            .update(cx, |list, cx| list.set_visible(visible, cx));
        cx.run_until_parked();
    }

    fn frame<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
    ) -> R {
        let result = cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        result
    }

    fn click(&self, cx: &mut TestAppContext, target: &str) {
        self.frame(cx, |window, cx| window.click(id(target), cx));
    }

    fn click_label(&self, cx: &mut TestAppContext, label: &str) {
        self.frame(cx, |window, cx| {
            let center = window.find_by_label(label).bounds().center();
            window.pointer_down(center, MouseButton::Left, cx);
            window.pointer_up(center, MouseButton::Left, cx);
        });
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.frame(cx, |window, cx| window.press(key, cx));
    }

    fn has(&self, cx: &mut TestAppContext, target: &str) -> bool {
        self.frame(cx, |window, _| window.try_find(id(target)).is_some())
    }

    fn label(&self, cx: &mut TestAppContext, target: &str) -> Option<String> {
        self.frame(cx, |window, _| {
            window.try_find(id(target))?.label().map(str::to_owned)
        })
    }

    fn numbers(&self, cx: &mut TestAppContext) -> Vec<u64> {
        self.list.read_with(cx, |list, _| {
            list.items().iter().map(|item| item.number).collect()
        })
    }

    fn events(&self) -> Vec<String> {
        std::mem::take(&mut self.events.lock().unwrap())
    }
}

fn secondary(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

const ONE: &[(&str, &str)] = &[("origin", "them/repo")];

#[gpui_kit::test]
async fn it_is_read_when_shown_refreshed_or_changed_but_not_while_hidden(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    assert_eq!(
        fake.searches(),
        ["repo:\"them/repo\" is:issue is:open sort:updated-desc"]
    );
    assert_eq!(list.numbers(cx), [1, 2]);
    assert_eq!(
        list.label(cx, "github-item:1").unwrap(),
        "#1 First\n未解決\n作成者: alice\n担当: bob\nラベル: bug\nコメント 3 件"
    );

    list.click(cx, "github-refresh");
    assert_eq!(fake.count(), 2);
    list.click(cx, "github-item:1");
    let refresh = if cfg!(target_os = "macos") {
        "cmd-r"
    } else {
        "f5"
    };
    list.press(cx, refresh);
    assert_eq!(fake.count(), 3);

    let changed = |kind| {
        GithubEvent::Changed(ItemId {
            repository: crate::github::RepositoryId::parse("them/repo").unwrap(),
            kind,
            number: 1,
        })
    };
    list.github
        .update(cx, |_, cx| cx.emit(changed(ItemKind::PullRequest)));
    cx.run_until_parked();
    assert_eq!(fake.count(), 3, "もう一方の一覧の変更では読まない");
    list.github
        .update(cx, |_, cx| cx.emit(changed(ItemKind::Issue)));
    cx.run_until_parked();
    assert_eq!(fake.count(), 4);

    list.show(cx, false);
    list.github
        .update(cx, |_, cx| cx.emit(changed(ItemKind::Issue)));
    cx.run_until_parked();
    assert_eq!(fake.count(), 4);
    list.show(cx, true);
    assert_eq!(fake.count(), 5);
}

/// GitHub の検索には、作ったものが遅れて出る。
#[gpui_kit::test]
async fn a_created_item_is_looked_for_until_the_search_finds_it(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    let create = |cx: &mut TestAppContext, number| {
        list.github.update(cx, |_, cx| {
            let id = ItemId {
                repository: crate::github::RepositoryId::parse("them/repo").unwrap(),
                kind: ItemKind::Issue,
                number,
            };
            cx.emit(GithubEvent::Created(id.clone()));
            cx.emit(GithubEvent::Changed(id));
        });
        cx.run_until_parked();
    };
    let wait = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(CATCH_UP_INTERVAL);
        cx.run_until_parked();
    };

    create(cx, 3);
    assert_eq!(fake.count(), 2);
    fake.set(|_| Ok(answer("them/repo", 1, None, &[node(3, "Third")])));
    wait(cx);
    assert_eq!((fake.count(), list.numbers(cx)), (3, vec![3]));
    wait(cx);
    assert_eq!(fake.count(), 3, "出たら、もう読まない");

    create(cx, 4);
    for _ in 0..10 {
        wait(cx);
    }
    assert_eq!(fake.count(), 4 + CATCH_UP_LIMIT, "出なければ、やめる");
}

#[gpui_kit::test]
async fn refreshing_again_while_loading_asks_only_once(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    list.list.update(cx, |list, cx| {
        for _ in 0..5 {
            list.refresh(cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(fake.count(), 2);
}

#[gpui_kit::test]
async fn an_old_answer_does_not_replace_a_newer_one(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    fake.set(|variables| {
        let number = if variables["search"].as_str().unwrap().contains("new") {
            9
        } else {
            5
        };
        Ok(answer("them/repo", 1, None, &[node(number, "x")]))
    });
    // 前の問い合わせを送り終え、答えを受け取る前に、条件を変える。
    list.list.update(cx, |list, cx| {
        list.change_filter(|filter| filter.text = "old".into(), cx);
    });
    while fake.count() < 2 {
        assert!(cx.executor().tick());
    }
    list.list.update(cx, |list, cx| {
        list.change_filter(|filter| filter.text = "new".into(), cx);
    });
    cx.run_until_parked();
    assert_eq!(fake.count(), 3);
    assert_eq!(list.numbers(cx), [9]);
}

#[gpui_kit::test]
async fn enter_searches_and_clearing_the_field_returns_to_all(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    list.click(cx, "github-item:1");
    list.press(cx, &secondary("f"));
    list.frame(cx, |window, cx| window.input("is:closed", cx));
    assert_eq!(fake.count(), 1, "打っただけでは尋ねない");
    list.press(cx, "enter");
    assert_eq!(
        fake.searches()[1],
        "repo:\"them/repo\" is:issue is:open \"is:closed\" in:title,body sort:updated-desc"
    );
    assert_eq!(
        list.events(),
        [] as [&str; 0],
        "検索欄の Enter では開かない"
    );

    list.press(cx, &secondary("a"));
    list.press(cx, "backspace");
    assert_eq!(fake.count(), 3);
    assert_eq!(fake.searches()[2], fake.searches()[0]);
}

#[gpui_kit::test]
async fn conditions_chosen_in_the_menu_can_be_cleared(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::PullRequest, ONE, &fake).await;
    list.click(cx, "github-filter");
    list.click_label(cx, "マージ済み");
    assert!(fake.searches()[1].contains(" is:merged "));

    list.list.update(cx, |list, cx| {
        list.change_filter(
            |filter| {
                filter.author = Some("alice".into());
                filter.labels = vec!["bug".into()];
            },
            cx,
        );
    });
    cx.run_until_parked();
    assert!(fake.searches()[2].contains(" is:merged author:\"alice\" label:\"bug\" "));

    list.click(cx, "clear-author");
    assert!(fake.searches()[3].contains(" is:merged label:\"bug\" "));
    list.click(cx, "clear-filters");
    assert_eq!(fake.searches()[4], fake.searches()[0]);
    assert!(!list.has(cx, "clear-state"));
}

#[gpui_kit::test]
async fn pages_are_turned_one_at_a_time_and_a_large_result_asks_to_narrow(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(|variables| {
        let (next, number) = match variables["after"].as_str() {
            None => (Some("two"), 1),
            Some("two") => (Some("three"), 31),
            _ => (None, 61),
        };
        Ok(answer("them/repo", 1234, next, &[node(number, "x")]))
    });
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    assert_eq!(list.label(cx, "github-count").unwrap(), "1234 件中 1–1");
    assert!(list.has(cx, "github-limit"));
    list.click(cx, "github-previous-page");
    assert_eq!(fake.count(), 1, "最初のページより前には行かない");

    list.click(cx, "github-next-page");
    list.click(cx, "github-next-page");
    assert_eq!(fake.last()["after"], "three");
    assert_eq!(list.numbers(cx), [61]);
    list.click(cx, "github-next-page");
    assert_eq!(fake.count(), 3, "最後のページより後には行かない");
    list.click(cx, "github-refresh");
    assert_eq!(fake.last()["after"], "three", "読み直しても、同じページ");
    list.click(cx, "github-previous-page");
    assert_eq!(fake.last()["after"], "two");
    assert_eq!(list.label(cx, "github-count").unwrap(), "1234 件中 31–31");

    list.list.update(cx, |list, cx| {
        list.change_filter(|filter| filter.text = "x".into(), cx);
    });
    cx.run_until_parked();
    assert_eq!(fake.last()["after"], Value::Null, "条件を変えたら最初から");
}

#[gpui_kit::test]
async fn items_are_opened_by_enter_a_double_click_and_the_menu(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::PullRequest, ONE, &fake).await;
    list.click(cx, "github-item:1");
    assert_eq!(list.events(), [] as [&str; 0], "クリックでは選ぶだけ");
    list.press(cx, "down");
    list.press(cx, "enter");
    assert_eq!(list.events(), ["open https://github.com/them/repo/pull/2"]);
    list.press(cx, "up");
    list.press(cx, "enter");
    assert_eq!(list.events(), ["open https://github.com/them/repo/pull/1"]);
    list.frame(cx, |window, cx| {
        window.double_click(id("github-item:2"), cx);
    });
    assert_eq!(list.events(), ["open https://github.com/them/repo/pull/2"]);

    let choose = |cx: &mut TestAppContext, label: &str| {
        list.frame(cx, |window, cx| window.right_click(id("github-item:1"), cx));
        list.click_label(cx, label);
    };
    choose(cx, "開く");
    assert_eq!(list.events(), ["open https://github.com/them/repo/pull/1"]);
    choose(cx, "GitHub で開く");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/them/repo/pull/1")
    );
    choose(cx, "URL をコピー");
    let copied = cx.update(|cx| cx.read_from_clipboard()).unwrap();
    assert_eq!(
        copied.text().as_deref(),
        Some("https://github.com/them/repo/pull/1")
    );
    list.click(cx, "github-create");
    assert_eq!(list.events(), ["create PullRequest"]);
}

#[gpui_kit::test]
async fn another_remote_can_be_chosen_and_starts_over(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let remotes = &[("origin", "me/repo"), ("upstream", "them/repo")];
    let list = open(cx, ItemKind::Issue, remotes, &fake).await;
    list.list.update(cx, |list, cx| {
        list.change_filter(|filter| filter.author = Some("alice".into()), cx);
    });
    cx.run_until_parked();
    fake.set(|_| Ok(answer("me/repo", 0, None, &[])));
    list.click(cx, "github-remote");
    list.click_label(cx, "origin: me/repo");
    assert_eq!(
        fake.searches().last().unwrap(),
        "repo:\"me/repo\" is:issue is:open sort:updated-desc"
    );
    assert_eq!(
        list.label(cx, "github-message").unwrap(),
        "未解決の issue はありません"
    );
}

#[gpui_kit::test]
async fn a_renamed_repository_is_searched_by_its_present_name(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(|variables| {
        let found = variables["search"].as_str().unwrap().contains("new/name");
        let nodes = [node(1, "x")];
        let nodes = if found { &nodes[..] } else { &[] };
        Ok(answer("new/name", nodes.len(), None, nodes))
    });
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    assert_eq!(fake.count(), 2);
    assert_eq!(list.numbers(cx), [1]);
    list.click(cx, "github-refresh");
    assert_eq!(fake.count(), 3, "覚えた名前で、1 度だけ尋ねる");
}

#[gpui_kit::test]
async fn failures_show_only_guidance_and_can_be_retried(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(|_| Err(Failure::NotAuthenticated));
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;
    assert_eq!(
        list.label(cx, "github-message").unwrap(),
        "GitHub CLI（gh）が GitHub にログインしていません"
    );
    assert!(!list.has(cx, "github-search"));

    // 権限がないだけなら、リモートや条件を変えられるよう、欄は残す。
    fake.set(|_| Err(Failure::NotFound("m".into())));
    list.click(cx, "github-retry");
    assert!(list.has(cx, "github-search"));
    assert!(!list.has(cx, "github-count"));

    fake.set(two);
    list.click(cx, "github-retry");
    assert_eq!(list.numbers(cx), [1, 2]);
    assert!(list.has(cx, "github-item:1"));
}

#[gpui_kit::test]
async fn a_remote_added_later_is_found_by_refreshing(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(two);
    let list = open(cx, ItemKind::Issue, &[], &fake).await;
    assert_eq!(
        list.label(cx, "github-message").unwrap(),
        "GitHub のリモートがありません"
    );
    assert_eq!(fake.count(), 0);
    add_remote(list.project.path(), "origin", "them/repo");
    list.click(cx, "github-retry");
    assert_eq!(list.numbers(cx), [1, 2]);
}

#[gpui_kit::test]
async fn only_the_visible_rows_are_drawn_and_they_fit_a_narrow_panel(cx: &mut TestAppContext) {
    let fake = FakeGithub::new(|_| {
        let long = "とても長い題 ".repeat(20);
        let nodes: Vec<Value> = (1..=30)
            .map(|number| {
                let mut node = node(number, &long);
                node["author"]["login"] = json!("a-very-long-login-name-for-a-person");
                node["reviewDecision"] = json!("APPROVED");
                node["labels"]["nodes"] = (0..10)
                    .map(|ix| json!({ "name": format!("a long label {ix}"), "color": "a2eeef" }))
                    .collect();
                node["assignees"]["nodes"] =
                    json!([{ "login": "somebody-with-a-name" }, { "login": "another-person" }]);
                node
            })
            .collect();
        Ok(answer("them/repo", 30, None, &nodes))
    });
    let remotes = &[
        ("origin", "me/a-repository-with-a-very-long-name"),
        ("upstream", "them/a-repository-with-a-very-long-name"),
    ];
    let list = open(cx, ItemKind::PullRequest, remotes, &fake).await;
    list.list.update(cx, |list, cx| {
        list.change_filter(
            |filter| filter.labels = vec!["a label with a name wider than the panel itself".into()],
            cx,
        );
    });
    cx.run_until_parked();
    list.frame(cx, |window, _| {
        let drawn = (1..=30)
            .filter(|number| {
                window
                    .try_find(id(&format!("github-item:{number}")))
                    .is_some()
            })
            .count();
        assert!((3..15).contains(&drawn), "{drawn}");
        for target in [
            "github-item:1",
            "github-search",
            "github-filter",
            "github-refresh",
            "github-create",
            "github-remote",
            "clear-label:a label with a name wider than the panel itself",
            "github-count",
            "github-next-page",
        ] {
            let bounds = window.find(id(target)).bounds();
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(250.),
                "{target}: {bounds:?}"
            );
        }
    });
}

#[gpui_kit::test]
async fn a_title_or_label_cannot_reorder_the_row(cx: &mut TestAppContext) {
    let mut item = node(1, "Fix \u{202e}txt.exe");
    item["labels"]["nodes"][0]["name"] = "bug\u{2066}".into();
    let fake =
        FakeGithub::new(move |_| Ok(answer("them/repo", 1, None, std::slice::from_ref(&item))));
    let list = open(cx, ItemKind::Issue, ONE, &fake).await;

    let label = list.label(cx, "github-item:1").unwrap();
    assert!(label.starts_with("#1 Fix ‹U+202E›txt.exe\n"), "{label}");
    assert!(label.contains("ラベル: bug‹U+2066›"), "{label}");
}

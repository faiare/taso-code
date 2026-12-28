use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, TestAppContext, WindowBounds,
    WindowOptions, point, px, size,
};
use serde_json::{Value, json};

use super::{Choice, ChoiceValue, Chosen, Field, FieldPicker, LIMIT, Unsaved, requests, save};
use crate::github::RepositoryId;
use crate::github::client::{self, Failure, Request};
use crate::trust::{Trust, TrustStore};

fn user(id: &str, login: &str) -> Choice {
    Choice {
        id: id.into(),
        value: ChoiceValue::User {
            login: login.into(),
            name: None,
        },
    }
}

fn team(id: &str) -> Choice {
    Choice {
        id: id.into(),
        value: ChoiceValue::Team { name: id.into() },
    }
}

fn variables(request: &Request) -> &Value {
    match request {
        Request::GraphQl { variables, .. } => variables,
        Request::Get { .. } => panic!("not GraphQL"),
    }
}

fn trusted(cx: &mut TestAppContext) -> Trust {
    let root = Path::new("/project");
    cx.update(|cx| {
        TrustStore::init_trusting(root, cx);
        TrustStore::current(root, cx)
    })
}

struct Opened {
    handle: AnyWindowHandle,
    picker: Entity<FieldPicker>,
    /// 尋ねた語。
    queries: Arc<Mutex<Vec<String>>>,
    chosen: Rc<RefCell<Vec<Chosen>>>,
}

/// 担当の選択を開く。GitHub には `ann`・`bob`・`carol` がいて、ほかに 7 人いることにする。
async fn open(cx: &mut TestAppContext, selected: Vec<Choice>) -> Opened {
    cx.update(gpui_kit::init);
    let queries = Arc::<Mutex<Vec<String>>>::default();
    let asked = queries.clone();
    cx.update(|cx| {
        client::init(
            Arc::new(move |request, _| {
                let query = variables(request)["query"].as_str().unwrap().to_owned();
                assert_eq!(variables(request)["first"], LIMIT);
                asked.lock().unwrap().push(query.clone());
                let nodes: Vec<Value> = [("1", "ann"), ("2", "bob"), ("3", "carol")]
                    .into_iter()
                    .filter(|(_, login)| login.contains(&query))
                    .map(|(id, login)| json!({ "id": id, "login": login, "name": null }))
                    .collect();
                let total = nodes.len() + if query.is_empty() { 7 } else { 0 };
                Ok(json!({ "repository": { "found": { "totalCount": total, "nodes": nodes } } }))
            }),
            cx,
        );
    });
    let trust = trusted(cx);
    let (handle, picker) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(600.), px(600.)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |_, cx| {
                    let repository = RepositoryId::parse("me/repo").unwrap();
                    cx.new(|_| FieldPicker::new(Field::Assignees, repository, trust, selected))
                },
            )
        })
        .await
        .expect("open test window");
    let chosen = Rc::<RefCell<Vec<Chosen>>>::default();
    let heard = chosen.clone();
    cx.update(|cx| {
        cx.subscribe(&picker, move |_, event: &Chosen, _| {
            heard.borrow_mut().push(event.clone());
        })
        .detach();
    });
    Opened {
        handle,
        picker,
        queries,
        chosen,
    }
}

fn frame(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App),
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        f(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    frame(cx, handle, |window, cx| window.press(key, cx));
}

fn shown(cx: &TestAppContext, picker: &Entity<FieldPicker>) -> Vec<String> {
    cx.read(|cx| {
        let listing = picker.read(cx).listing.as_ref().expect("listing");
        listing
            .choices
            .iter()
            .map(|choice| choice.title().to_string())
            .collect()
    })
}

const BUTTON: ElementId = ElementId::Name(gpui_kit::SharedString::new_static("choose-assignees"));

#[gpui_kit::test]
async fn several_are_chosen_from_what_github_finds(cx: &mut TestAppContext) {
    let Opened {
        handle,
        picker,
        queries,
        chosen,
    } = open(cx, vec![user("3", "carol")]).await;
    // 開くまでは尋ねない。
    assert!(queries.lock().unwrap().is_empty());

    frame(cx, handle, |window, cx| window.click(BUTTON, cx));
    // 選んでいるものが先頭に出る。
    assert_eq!(shown(cx, &picker), ["carol", "ann", "bob"]);
    cx.read(|cx| assert_eq!(picker.read(cx).listing.as_ref().unwrap().more, 7));

    // 続けて打った語は、まとめて 1 度だけ尋ねる。
    frame(cx, handle, |window, cx| window.input("b", cx));
    frame(cx, handle, |window, cx| window.input("o", cx));
    cx.executor().advance_clock(super::SEARCH_DELAY);
    cx.run_until_parked();
    assert_eq!(*queries.lock().unwrap(), ["", "bo"]);
    assert_eq!(shown(cx, &picker), ["bob"]);

    // 選んでも閉じず、閉じたときに 1 度だけ知らせる。
    press(cx, handle, "enter");
    assert!(chosen.borrow().is_empty());
    // 1 度目の Esc は語を消し、2 度目で閉じる。
    press(cx, handle, "escape");
    press(cx, handle, "escape");
    assert_eq!(
        *chosen.borrow(),
        [Chosen {
            before: vec![user("3", "carol")],
            after: vec![user("3", "carol"), user("2", "bob")],
        }]
    );
}

#[gpui_kit::test]
async fn nothing_is_told_when_the_choice_is_undone(cx: &mut TestAppContext) {
    let Opened {
        handle,
        picker,
        chosen,
        ..
    } = open(cx, vec![user("1", "ann")]).await;

    frame(cx, handle, |window, cx| window.click(BUTTON, cx));
    press(cx, handle, "enter");
    assert!(cx.read(|cx| picker.read(cx).selected().is_empty()));
    press(cx, handle, "enter");
    press(cx, handle, "escape");

    assert!(cx.read(|cx| picker.read(cx).listing.is_none()));
    assert!(chosen.borrow().is_empty());
}

#[gpui_kit::test]
async fn the_excluded_user_is_not_offered_and_a_disabled_list_does_not_open(
    cx: &mut TestAppContext,
) {
    let Opened { handle, picker, .. } = open(cx, Vec::new()).await;
    picker.update(cx, |picker, cx| {
        picker.exclude(Some("ann".into()), cx);
        picker.set_disabled(true, cx);
    });
    frame(cx, handle, |window, cx| window.click(BUTTON, cx));
    assert!(cx.read(|cx| picker.read(cx).listing.is_none()));

    picker.update(cx, |picker, cx| picker.set_disabled(false, cx));
    frame(cx, handle, |window, cx| window.click(BUTTON, cx));
    assert_eq!(shown(cx, &picker), ["bob", "carol"]);
}

#[test]
fn only_what_changed_is_sent() {
    let before = [user("1", "ann"), user("2", "bob")];
    let after = [user("2", "bob"), user("3", "carol")];

    let sent = requests(Field::Assignees, "I", &before, &after);

    let sent: Vec<&Value> = sent.iter().map(variables).collect();
    assert_eq!(
        sent,
        [
            &json!({ "id": "I", "ids": ["3"] }),
            &json!({ "id": "I", "ids": ["1"] })
        ]
    );
    assert_eq!(requests(Field::Labels, "I", &before, &before), []);
    assert_eq!(requests(Field::Reviewers, "I", &before, &before), []);
}

#[test]
fn removing_a_reviewer_asks_for_everyone_who_stays() {
    let ann = user("1", "ann");
    let added = requests(
        Field::Reviewers,
        "P",
        std::slice::from_ref(&ann),
        &[ann.clone(), user("2", "bob")],
    );
    assert_eq!(
        variables(&added[0]),
        &json!({ "id": "P", "users": ["2"], "bots": [], "teams": [], "union": true })
    );

    let removed = requests(Field::Reviewers, "P", &[ann, team("T")], &[team("T")]);
    assert_eq!(
        variables(&removed[0]),
        &json!({ "id": "P", "users": [], "bots": [], "teams": ["T"], "union": false })
    );
}

#[gpui_kit::test]
async fn a_failure_stops_the_rest_and_nothing_is_sent_again(cx: &mut TestAppContext) {
    let count = Arc::<Mutex<usize>>::default();
    let sent = count.clone();
    cx.update(|cx| {
        client::init(
            Arc::new(move |request, _| {
                *sent.lock().unwrap() += 1;
                if variables(request)["ids"] == json!(["2"]) {
                    return Ok(Value::Null);
                }
                Err(Failure::Forbidden("no".into()))
            }),
            cx,
        );
    });

    let trust = trusted(cx);
    // 足すほう（`added`）が先に送られる。`2` だけが届く。
    for (added, is_partial, total) in [("3", false, 1), ("2", true, 3)] {
        let result = save(
            Field::Labels,
            "I".into(),
            &[user("1", "ann")],
            &[user(added, "bob")],
            &trust,
            &mut cx.to_async(),
        )
        .await;

        let failure = Failure::Forbidden("no".into());
        assert_eq!(
            result,
            Err(Unsaved {
                failure,
                is_partial
            })
        );
        assert_eq!(*count.lock().unwrap(), total);
    }
}

#[test]
fn reviewers_of_every_kind_are_read() {
    let read = |node: Value| Choice::reviewer(&node).map(|choice| choice.title().to_string());

    assert_eq!(
        read(json!({ "__typename": "User", "id": "1", "login": "ann", "name": "Ann" })).as_deref(),
        Some("ann (Ann)")
    );
    assert_eq!(
        read(json!({ "__typename": "Bot", "id": "2", "login": "helper" })).as_deref(),
        Some("helper")
    );
    assert_eq!(
        read(json!({ "__typename": "Team", "id": "3", "name": "core" })).as_deref(),
        Some("core")
    );
    assert_eq!(read(json!({ "__typename": "Mannequin", "id": "4" })), None);
}

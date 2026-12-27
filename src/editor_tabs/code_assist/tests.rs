//! 受け口の付け外しと、移動した後のテスト。

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Task, TestAppContext};
use lsp_types::Position;

use super::super::latest::Latest;
use super::super::tests::{active_editor, open_file, set_root, setup};
use super::super::{EditorTabs, tests};
use super::{Destination, TypeFile};
use crate::document::LIGHT_BYTES;
use crate::notifications::record_notices;
use crate::test_wait::wait_until;

fn write(dir: &Path, name: &str, source: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, source).unwrap();
    path
}

/// 補完と定義の受け口があるか。
fn connected(cx: &TestAppContext, editor: &Entity<EditorState>) -> (bool, bool) {
    cx.read_entity(editor, |editor, _| {
        let lsp = editor.lsp();
        (
            lsp.completion_provider.is_some(),
            lsp.definition_provider.is_some(),
        )
    })
}

fn arrive(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    tabs: &Entity<EditorTabs>,
    destination: Destination,
) {
    cx.update_window(handle, |_, window, cx| {
        tabs.update(cx, |tabs, cx| {
            tabs.arrive_at_definition(destination, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
}

fn place(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Option<(PathBuf, Position)> {
    cx.read_entity(tabs, |tabs, cx| {
        let place = tabs.current_place(cx)?;
        Some((place.path, place.cursor))
    })
}

#[gpui_kit::test]
async fn the_providers_follow_the_type_of_the_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "A.java", "class A {}\n");
    let (handle, tabs) = setup(cx).await;
    open_file(cx, handle, &tabs, &path);
    let editor = active_editor(cx, &tabs);
    assert_eq!(connected(cx, &editor), (true, true));

    let choose = |cx: &mut TestAppContext, language| {
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.set_file_type(Some(language), cx)));
        cx.run_until_parked();
    };
    choose(cx, "text");
    assert_eq!(connected(cx, &editor), (false, false));
    choose(cx, "containerfile");
    assert_eq!(connected(cx, &editor), (false, true));
    choose(cx, "csharp");
    assert_eq!(connected(cx, &editor), (true, true));

    let mut from = path;
    for (name, expected) in [("A.txt", (false, false)), ("A.kt", (true, true))] {
        cx.update(|cx| {
            tabs.update(cx, |tabs, cx| tabs.set_file_type(None, cx));
        });
        let to = dir.path().join(name);
        cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.path_renamed(&from, &to, cx)));
        cx.run_until_parked();
        assert_eq!(connected(cx, &editor), expected, "{name}");
        from = to;
    }
}

#[gpui_kit::test]
async fn a_large_file_is_left_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let source = "// large\n".repeat(LIGHT_BYTES / 9 + 1);
    let path = write(dir.path(), "A.java", &source);
    let (handle, tabs) = setup(cx).await;
    open_file(cx, handle, &tabs, &path);
    let editor = active_editor(cx, &tabs);
    assert_eq!(connected(cx, &editor), (false, false));
}

#[gpui_kit::test]
async fn jumps_within_and_between_files_can_be_retraced(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let main = write(dir.path(), "Main.java", "class Main {\n  User user;\n}\n");
    let user = write(dir.path(), "User.java", "package a;\n\nclass User {}\n");
    let (handle, tabs) = setup(cx).await;
    open_file(cx, handle, &tabs, &main);

    let within = Position::new(1, 7);
    arrive(cx, handle, &tabs, Destination::Here(within));
    assert_eq!(place(cx, &tabs), Some((main.clone(), within)));

    let position = Position::new(2, 6);
    let found = TypeFile {
        path: user.clone(),
        package: None,
        position,
    };
    arrive(cx, handle, &tabs, Destination::File(found));
    wait_until(cx, |cx| place(cx, &tabs) == Some((user.clone(), position)));

    for expected in [within, Position::new(0, 0)] {
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.go_back(window, cx));
        })
        .unwrap();
        wait_until(cx, |cx| place(cx, &tabs) == Some((main.clone(), expected)));
    }
}

#[gpui_kit::test]
async fn an_undecided_or_missing_type_is_told_without_moving(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let main = write(dir.path(), "Main.java", "class Main {}\n");
    let (handle, tabs) = setup(cx).await;
    set_root(cx, &tabs, Some(dir.path()));
    open_file(cx, handle, &tabs, &main);
    let notices = record_notices(&tabs, cx);

    let paths = vec![
        dir.path().join("a/User.java"),
        dir.path().join("b/User.java"),
    ];
    arrive(
        cx,
        handle,
        &tabs,
        Destination::Ambiguous("User".into(), paths),
    );
    arrive(cx, handle, &tabs, Destination::Missing("Gone".into()));

    let notices = notices.borrow();
    assert_eq!(notices.len(), 2);
    assert!(
        notices[0].contains("a/User.java\nb/User.java"),
        "{notices:?}"
    );
    assert!(
        notices[1].contains("Gone の宣言が見つかりません"),
        "{notices:?}"
    );
    assert_eq!(place(cx, &tabs), Some((main, Position::new(0, 0))));
}

/// 書いた `source` の `written` で、定義へ移動する。
fn go_to_definition(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    tabs: &Entity<EditorTabs>,
    written: &str,
) {
    let editor = active_editor(cx, tabs);
    tests::render(cx, handle);
    cx.update_window(handle, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            let at = editor.text().to_string().find(written).unwrap();
            editor.set_selected_range(at..at, cx);
            editor.focus(window, cx);
        });
        tabs.update(cx, |tabs, cx| {
            tabs.follow_link(&gpui_kit::component::input::GoToDefinition, window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
#[ignore = "waits for outline"]
async fn a_lone_file_leads_to_types_next_to_it_as_they_are_being_edited(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let main = write(dir.path(), "Main.java", "class Main {\n  User user;\n}\n");
    let user = write(dir.path(), "User.java", "class User {}\n");
    let (handle, tabs) = setup(cx).await;
    open_file(cx, handle, &tabs, &user);
    let editor = active_editor(cx, &tabs);
    cx.update_window(handle, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_value("\n\nclass User {}\n", window, cx);
        });
    })
    .unwrap();
    open_file(cx, handle, &tabs, &main);

    go_to_definition(cx, handle, &tabs, "User");
    wait_until(cx, |cx| {
        place(cx, &tabs) == Some((user.clone(), Position::new(2, 6)))
    });
}

#[gpui_kit::test]
fn the_same_question_is_answered_once(cx: &mut TestAppContext) {
    let latest = Latest::<u8, u8>::default();
    let asked = Cell::new(0);
    let get = |question: u8| {
        latest.get(question, || {
            asked.set(asked.get() + 1);
            Task::ready(Arc::new(question))
        })
    };
    for (question, count) in [(1, 1), (1, 1), (2, 2), (1, 3)] {
        let answer = cx.foreground_executor().block_test(get(question));
        assert_eq!((*answer, asked.get()), (question, count));
    }
    latest.forget();
    cx.foreground_executor().block_test(get(1));
    assert_eq!(asked.get(), 4);
}

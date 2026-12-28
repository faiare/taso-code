//! issue・プルリクエストを作るタブの、開いてから閉じるまでの流れ。

use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::{Entity, TestAppContext};
use serde_json::json;

use super::{Dir, Win, open_file, open_trusted, secondary, start, wait_for};
use crate::git::test_repo::git;
use crate::github::client::{self, Failure, Request};
use crate::github::{Github, GithubEvent, ItemKind};
use crate::settings::{KeymapScheme, Settings};
use crate::workbench::Workbench;

/// 作るボタン。タブを出している間だけある。
const CREATE: &str = "create-item";

/// GitHub のリポジトリを開く。作成には、7 番を答える。
fn open(cx: &mut TestAppContext, data: &Path) -> (Dir, Win) {
    start(cx, data);
    cx.update(|cx| {
        client::init(
            Arc::new(|request, _| match request {
                Request::GraphQl { query, .. } if query.contains("createIssue") => {
                    Ok(json!({ "created": { "item": { "id": "NEW", "number": 7 } } }))
                }
                Request::GraphQl { query, .. } if query.contains("issueTemplates") => {
                    Ok(json!({ "repository": { "id": "R", "viewerPermission": "WRITE" } }))
                }
                _ => Err(Failure::NotFound("nothing".into())),
            }),
            cx,
        );
    });
    let dir = Dir::repository(&[("a.txt", "a\n")]);
    git(
        &dir.path,
        &["remote", "add", "origin", "https://github.com/me/repo.git"],
    );
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, "branch");
    (dir, window)
}

fn github(cx: &mut TestAppContext, window: Win) -> Option<Entity<Github>> {
    cx.update(|cx| {
        let root = window
            .0
            .downcast::<gpui_kit::base::Root>()?
            .entity(cx)
            .ok()?;
        let workbench = root.read(cx).view().clone().downcast::<Workbench>().ok()?;
        workbench.read(cx).github().cloned()
    })
}

/// issue を作るタブを開き、題にフォーカスが移るまで待つ。
#[track_caller]
fn open_form(cx: &mut TestAppContext, window: Win) {
    wait_for(cx, "GitHub のリポジトリ", |cx| {
        github(cx, window)
            .is_some_and(|github| cx.read(|cx| github.read(cx).repository().is_some()))
    });
    let github = github(cx, window).unwrap();
    github.update(cx, |_, cx| cx.emit(GithubEvent::Create(ItemKind::Issue)));
    window.wait(cx, CREATE);
    wait_for(cx, "題のフォーカス", |cx| {
        field_text(cx, window).is_some()
    });
}

/// フォーカスのある、題か本文の中身。
fn field_text(cx: &mut TestAppContext, window: Win) -> Option<String> {
    window.frame(cx, |window, cx| match window.focused_input(cx) {
        Some(AnyInputState::Input(state)) => Some(state.read(cx).value().to_string()),
        Some(AnyInputState::Textarea(state)) => Some(state.read(cx).value().to_string()),
        _ => None,
    })
}

/// 本文にフォーカスを移す。
fn focus_body(cx: &mut TestAppContext, window: Win) {
    window.frame(cx, |window, cx| {
        use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
        let body = window.find_by_label("説明").bounds().center();
        window.pointer_down(body, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(body, gpui_kit::MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

fn close_button() -> String {
    "close:github:Create(RepositoryId { owner: \"me\", name: \"repo\" }, Issue)".into()
}

#[gpui_kit::test]
fn an_issue_is_written_and_created_and_its_tab_is_replaced(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (_dir, window) = open(cx, data.path());
    open_form(cx, window);
    window.wait(cx, &close_button());

    window.input(cx, "題");
    focus_body(cx, window);
    window.input(cx, "本文");
    window.click(cx, CREATE);

    window.wait_gone(cx, &close_button());
    window.wait(
        cx,
        "close:github:Detail(ItemId { repository: RepositoryId { owner: \"me\", name: \"repo\" }, \
         kind: Issue, number: 7 })",
    );
    assert!(!window.has(cx, "ok"));
}

/// エディタの操作のキーは、タブの中の入力欄にも届く。どの組でも、ふつうの入力欄として使える。
#[gpui_kit::test]
fn the_fields_take_the_keys_the_editor_uses(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (dir, window) = open(cx, data.path());
    // 裏のエディタが、キーを受けないこと。
    open_file(cx, window, &dir, "a.txt");
    open_form(cx, window);
    for scheme in [
        KeymapScheme::JetBrains,
        KeymapScheme::VsCode,
        KeymapScheme::Vim,
    ] {
        cx.update(|cx| Settings::set_keymap(scheme, cx));
        cx.run_until_parked();
        let expect = |cx: &mut TestAppContext, what: &str, text: &str| {
            assert_eq!(
                field_text(cx, window).as_deref(),
                Some(text),
                "{scheme:?}: {what}"
            );
        };
        focus_body(cx, window);
        window.press(cx, &secondary("a"));
        window.press(cx, "backspace");
        expect(cx, "消す", "");

        window.input(cx, "one two;");
        window.press(cx, "enter");
        window.input(cx, "(three");
        expect(cx, "改行", "one two;\n(three");
        window.press(cx, "up");
        window.press(cx, "home");
        window.input(cx, "x");
        expect(cx, "上へ", "xone two;\n(three");
        window.press(cx, "shift-right");
        window.press(cx, "delete");
        expect(cx, "選んで消す", "xne two;\n(three");
        window.press(cx, "end");
        window.press(cx, "shift-enter");
        expect(cx, "Shift+Enter", "xne two;\n\n(three");
        window.press(cx, "backspace");
        window.press(cx, "tab");
        let tabbed = field_text(cx, window).unwrap();
        assert!(
            tabbed.starts_with("xne two;") && tabbed.trim_end().ends_with("\n(three"),
            "{scheme:?}: {tabbed:?}"
        );
        window.press(cx, &secondary("z"));
        window.press(cx, &secondary("a"));
        window.press(cx, &secondary("x"));
        expect(cx, "切り取り", "");
        window.press(cx, &secondary("v"));
        assert!(
            field_text(cx, window).unwrap().contains("(three"),
            "{scheme:?}: 貼り付け"
        );
        window.press(cx, "escape");
        window.input(cx, "e");
        assert!(
            field_text(cx, window).unwrap().ends_with('e'),
            "{scheme:?}: Esc の後"
        );
    }
    assert_eq!(dir.read("a.txt"), "a\n");
}

#[gpui_kit::test]
fn closing_a_form_with_text_asks_first(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    let (dir, window) = open(cx, data.path());
    open_file(cx, window, &dir, "a.txt");
    // 何も書いていなければ、確かめない。
    open_form(cx, window);
    window.press(cx, &secondary("w"));
    window.wait_gone(cx, CREATE);
    window.wait_editor(cx, "a\n");

    open_form(cx, window);
    window.input(cx, "書きかけ");
    window.press(cx, &secondary("w"));
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert_eq!(field_text(cx, window).as_deref(), Some("書きかけ"));

    // ウィンドウを閉じるときも、確かめる。
    assert!(!window.request_close(cx));
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert!(window.is_open(cx));

    // アプリを終えるときも、確かめる。
    window.press(cx, &secondary("q"));
    window.wait(cx, "ok");
    window.press(cx, "escape");
    window.wait_dialog_closed(cx, "ok");
    assert_eq!(field_text(cx, window).as_deref(), Some("書きかけ"));

    window.click(cx, &close_button());
    window.click(cx, "ok");
    window.wait_gone(cx, CREATE);
    window.wait_dialog_closed(cx, "ok");
    window.wait_editor(cx, "a\n");
    assert!(window.request_close(cx));
}

//! ターミナル・言語サーバー・通知を、プロジェクトのウィンドウから使う流れ。

use std::fs;
use std::ops::Range;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{AnyInputState, EditorState};
use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    App, ElementId, Entity, InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    NavigationDirection, TestAppContext, VisualTestContext, Window,
};

use image::ImageFormat;
use lsp_types::{Hover, HoverContents, MarkedString};
use serde_json::json;

use super::{
    Dir, Win, keep_restricted, open_trusted, start, wait_for, wait_for_project_window,
    wait_for_watcher,
};
use crate::child_process::tests::{wait_for as wait_until, wait_for_pids, wait_until_gone};
use crate::git::test_repo::{commit, git};
use crate::image_file::tests::write_image;
use crate::lsp::tests::{hold, logged, project as typescript_project};
use crate::windows;

#[gpui_kit::test]
fn a_file_created_from_the_terminal_appears_in_the_tree_and_exit_closes_the_panel(
    cx: &mut TestAppContext,
) {
    let project = Dir::with_files(&[("seed.txt", "")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);

    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    assert!(window.tool_open(cx, "terminal"));
    // シェルが利用者のホームに履歴を書かないようにしてから打つ。
    window.input(cx, "unset HISTFILE; echo hi > made.txt");
    window.press(cx, "enter");

    window.wait(cx, &project.row("made.txt"));
    assert_eq!(project.read("made.txt"), "hi\n");

    window.input(cx, "exit");
    window.press(cx, "enter");

    window.wait_gone(cx, "new-terminal");
    assert!(!window.tool_open(cx, "terminal"));
}

#[gpui_kit::test]
fn quitting_shuts_down_the_language_server_and_the_shell(cx: &mut TestAppContext) {
    shuts_down_child_processes(cx, |cx, _| cx.quit());
}

#[gpui_kit::test]
fn closing_a_project_shuts_down_the_language_server_and_the_shell(cx: &mut TestAppContext) {
    shuts_down_child_processes(cx, |cx, window| {
        window.frame(cx, |window, _| window.remove_window());
        cx.run_until_parked();
    });
}

/// 言語サーバーとシェルを動かしてから `end` を行い、どちらも終わることを確かめる。
#[track_caller]
fn shuts_down_child_processes(cx: &mut TestAppContext, end: impl FnOnce(&mut TestAppContext, Win)) {
    let project = typescript_project("7.1.2");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    wait_for(cx, "言語サーバーがファイルを開くの", |_| {
        !logged(&project.log, "textDocument/didOpen").is_empty()
    });
    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    window.input(cx, "unset HISTFILE; echo $$ > tmp; mv tmp pids; sleep 60");
    window.press(cx, "enter");
    let shell = {
        let pids = project.root.join("pids");
        wait_for(cx, "シェルの番号", |_| pids.exists());
        wait_for_pids(&pids)
    };

    end(cx, window);

    wait_until_gone(&shell);
    wait_until("サーバーが `exit` を受けるの", || {
        (logged(&project.log, "exit").len() == 1).then_some(())
    });
    assert_eq!(logged(&project.log, "shutdown").len(), 1);
}

#[gpui_kit::test]
fn opening_a_typescript_file_in_a_project_shows_the_server_diagnostics(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);

    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    window.wait_editor(cx, "let a = 1;\n");

    wait_for(cx, "診断", |cx| {
        window.frame(cx, |window, cx| match window.focused_input(cx) {
            Some(AnyInputState::Editor(editor)) => editor
                .read(cx)
                .diagnostics()
                .is_some_and(|diagnostics| diagnostics.iter().count() == 1),
            _ => false,
        })
    });
    let opened = logged(&project.log, "textDocument/didOpen");
    assert_eq!(opened.len(), 1);
    assert_eq!(
        opened[0]["params"]["textDocument"]["languageId"],
        "typescript"
    );
}

#[gpui_kit::test]
fn the_problems_panel_lists_diagnostics_and_moves_to_the_one_clicked(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    project.configure(&json!({"results": {"textDocument/diagnostic": {
        "kind": "full",
        "items": [{
            "range": {
                "start": {"line": 0, "character": 4},
                "end": {"line": 0, "character": 5}
            },
            "severity": 2,
            "message": "unused"
        }]
    }}}));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.toggle_tool(cx, "problems");
    window.wait_label(cx, "problems-message", "開いているファイルはありません");

    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    window.wait_editor(cx, "let a = 1;\n");
    window.wait_label(cx, "problem:0", "src/main.ts、1 件");
    window.wait_label(cx, "problem:1", "警告、1 行、unused");

    window.click(cx, "problem:1");
    window.wait_label(cx, "cursor-position", "1 行、5 列");
    // そのまま書き続けられるよう、フォーカスはエディタに移る。
    assert_eq!(window.editor_text(cx).as_deref(), Some("let a = 1;\n"));

    window.frame(cx, |window, cx| {
        window.within("problem-scopes").click(1_usize, cx);
    });
    window.wait_label(cx, "problem:1", "警告、1 行、unused");
    window.click(cx, &format!("close:{}", project.file.display()));
    window.wait_label(
        cx,
        "problems-message",
        "言語サーバーが知らせた問題はありません",
    );
}

#[gpui_kit::test]
fn the_problems_panel_tells_that_restricted_mode_has_no_language_servers(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.ts", "")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| crate::windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);

    window.toggle_tool(cx, "problems");

    window.wait_label(
        cx,
        "problems-message",
        "制限モードでは言語サーバーが動かないので、問題を調べられません",
    );
}

#[gpui_kit::test]
fn usages_are_listed_by_key_and_clicking_one_can_be_undone_by_going_back(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    let other = project.root.join("src/other.ts");
    let other_text = "// other\n  a();\n";
    fs::write(&other, other_text).unwrap();
    let place = |path: &std::path::Path, line: u32, column: u32| {
        json!({
            "uri": format!("file://{}", path.display()),
            "range": {
                "start": {"line": line, "character": column},
                "end": {"line": line, "character": column + 1}
            }
        })
    };
    project.configure(&json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "referencesProvider": true
        },
        "results": {
            "textDocument/references": [place(&other, 1, 2), place(&project.file, 0, 4)],
            "textDocument/definition": place(&project.file, 0, 4)
        }
    }));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    window.wait_editor(cx, "let a = 1;\n");
    for _ in 0..4 {
        window.press(cx, "right");
    }
    window.wait_label(cx, "cursor-position", "1 行、5 列");

    window.press(cx, "alt-f7");
    assert!(window.tool_open(cx, "usages"));
    window.wait_label(cx, "usages-summary", "「a」の使用箇所 1 件、宣言 1 件");
    window.wait_label(cx, "usage:0", "src/main.ts、1 件");
    window.wait_label(cx, "usage:1", "宣言、1 行、let a = 1;");
    window.wait_label(cx, "usage:3", "2 行、a();");
    // 続けて書けるよう、フォーカスはエディタに残す。
    window.wait_editor(cx, "let a = 1;\n");

    window.click(cx, "usage:3");
    window.wait_editor(cx, other_text);
    window.wait_label(cx, "cursor-position", "2 行、3 列");

    window.click(cx, "go-back");
    window.wait_editor(cx, "let a = 1;\n");
    window.wait_label(cx, "cursor-position", "1 行、5 列");
    // もう一度押しても、閉じずに調べ直す。
    window.press(cx, "alt-f7");
    assert!(window.tool_open(cx, "usages"));
}

#[gpui_kit::test]
fn finding_usages_in_restricted_mode_tells_why_it_is_not_possible(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.ts", "let a = 1;\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| crate::windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    window.double_click(cx, &project.row("a.ts"));
    window.wait_editor(cx, "let a = 1;\n");

    window.press(cx, "alt-f7");

    window.wait_label(
        cx,
        "usages-message",
        "制限モードでは言語サーバーが動かないので、使用箇所を調べられません",
    );
}

#[gpui_kit::test]
fn going_to_a_definition_while_the_server_starts_jumps_when_it_is_ready(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    std::fs::write(hold(&project.log), "").unwrap();
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    window.wait_editor(cx, "let a = 1;\n");
    window.wait_label(
        cx,
        "preparing-servers",
        "言語サーバーを準備中（TypeScript）",
    );

    // 偽のサーバーは、1 行目の定義を先頭の 3 文字と答える。
    secondary_click(cx, window, 4..5);
    window.wait_label(cx, "cursor-position", "1 行、5 列");
    assert!(!window.has(cx, "selection-size"));

    std::fs::remove_file(hold(&project.log)).unwrap();
    window.wait_label(cx, "selection-size", "3 文字、1 行を選択");
    window.wait_gone(cx, "preparing-servers");
}

/// 戻るキーと進むキーの組。
const HISTORY_KEYS: &[(&str, &str)] = if cfg!(target_os = "macos") {
    &[("cmd-[", "cmd-]"), ("cmd-alt-left", "cmd-alt-right")]
} else {
    &[("ctrl-alt-left", "ctrl-alt-right")]
};

#[gpui_kit::test]
fn back_and_forward_keys_retrace_a_definition_jump_within_a_file(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    window.wait_editor(cx, "let a = 1;\n");

    // 偽のサーバーは、1 行目の定義を先頭の 3 文字と答える。
    secondary_click(cx, window, 4..5);
    window.wait_label(cx, "selection-size", "3 文字、1 行を選択");

    for (back, forward) in HISTORY_KEYS {
        window.press(cx, back);
        window.wait_label(cx, "cursor-position", "1 行、5 列");
        window.wait_gone(cx, "selection-size");

        window.press(cx, forward);
        window.wait_label(cx, "cursor-position", "1 行、4 列");
    }
    // エディタの部品の割り当て（字下げ）は動かない。
    window.wait_editor(cx, "let a = 1;\n");
}

#[gpui_kit::test]
fn back_and_forward_buttons_retrace_a_definition_jump_and_keep_the_tab(cx: &mut TestAppContext) {
    let project = typescript_project("7.1.2");
    let target = project.root.join("src/target.ts");
    let target_text = "// target\nlet b = 2;\n";
    std::fs::write(&target, target_text).unwrap();
    project.configure(&json!({"results": {"textDocument/definition": {
        "uri": format!("file://{}", target.display()),
        "range": {
            "start": {"line": 1, "character": 4},
            "end": {"line": 1, "character": 5}
        }
    }}}));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    window.wait_editor(cx, "let a = 1;\n");
    // 履歴がなければ、押しても何も起きない。
    window.click(cx, "go-back");
    window.wait_editor(cx, "let a = 1;\n");

    secondary_click(cx, window, 4..5);
    window.wait_editor(cx, target_text);
    window.wait_label(cx, "cursor-position", "2 行、5 列");

    window.click(cx, "go-back");
    window.wait_editor(cx, "let a = 1;\n");
    window.wait_label(cx, "cursor-position", "1 行、5 列");
    assert!(window.has(cx, &format!("close:{}", target.display())));

    window.click(cx, "go-forward");
    window.wait_editor(cx, target_text);
    window.wait_label(cx, "cursor-position", "2 行、5 列");

    // マウスの戻るボタンは、エディタの上で押しても効く。
    window.frame(cx, |window, cx| {
        let position = focused_editor(window, cx)
            .read(cx)
            .range_to_bounds(&(0..1))
            .unwrap()
            .center();
        let button = MouseButton::Navigate(NavigationDirection::Back);
        window.pointer_down(position, button, cx);
        window.pointer_up(position, button, cx);
    });
    window.wait_editor(cx, "let a = 1;\n");
}

/// フォーカスのあるエディタの `range` の文字を、⌘（macOS 以外は Ctrl）を押しながらクリックする。
pub(super) fn secondary_click(cx: &mut TestAppContext, window: Win, range: Range<usize>) {
    let modifiers = cx.update(|cx| Modifiers::secondary_key(cx));
    VisualTestContext::from_window(window.0, cx).simulate_modifiers_change(modifiers);
    cx.run_until_parked();
    window.frame(cx, |window, cx| {
        let position = focused_editor(window, cx)
            .read(cx)
            .range_to_bounds(&range)
            .unwrap()
            .center();
        let press = MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        window.dispatch_event(press.to_platform_input(), cx);
        let release = MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
        };
        window.dispatch_event(release.to_platform_input(), cx);
    });
    VisualTestContext::from_window(window.0, cx).simulate_modifiers_change(Modifiers::default());
    cx.run_until_parked();
}

pub(super) fn focused_editor(window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    match window.focused_input(cx) {
        Some(AnyInputState::Editor(editor)) => editor,
        _ => panic!("エディタにフォーカスがない"),
    }
}

#[gpui_kit::test]
fn a_definition_click_reaches_the_word_under_the_hover_card_of_the_next_line(
    cx: &mut TestAppContext,
) {
    let project = typescript_project("7.1.2");
    let text = "let a = 1;\nlet b = 2;\n";
    std::fs::write(&project.file, text).unwrap();
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.root);
    window.click(cx, &project.root.join("src").display().to_string());
    window.double_click(cx, &project.file.display().to_string());
    window.wait_editor(cx, text);
    window.wait_gone(cx, "preparing-servers");

    // 2 行目の `b` のカードは上に出て、1 行目の `a` を覆う。
    window.frame(cx, |window, cx| {
        focused_editor(window, cx).update(cx, |editor, cx| {
            let hover = Hover {
                contents: HoverContents::Scalar(MarkedString::String("number".into())),
                range: None,
            };
            editor.present_hover(15..16, hover, cx);
        });
    });
    window.wait(cx, "hover-popover-content");
    window.frame(cx, |window, cx| {
        let word = focused_editor(window, cx)
            .read(cx)
            .range_to_bounds(&(4..5))
            .unwrap();
        let card = window.find("hover-popover-content").bounds();
        assert!(card.contains(&word.center()), "{card:?} {word:?}");
    });

    secondary_click(cx, window, 4..5);

    window.wait_label(cx, "selection-size", "3 文字、1 行を選択");
    window.wait_gone(cx, "hover-popover-content");
}

#[gpui_kit::test]
fn a_file_that_cannot_be_opened_stays_in_the_notifications_until_cleared(cx: &mut TestAppContext) {
    let project = Dir::empty();
    // 指す先のないリンクは、ツリーには出るが読めない。
    std::os::unix::fs::symlink(project.join("gone"), project.join("broken.txt")).unwrap();
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);

    window.click(cx, &project.row("broken.txt"));

    wait_for(cx, "失敗のトースト", |cx| {
        window.frame(cx, |window, cx| window.notifications(cx).len() == 1)
    });
    // トーストが出ている間も、通知のアイコンと見出しのボタンは覆われない。
    window.toggle_tool(cx, "notifications");
    let row = || ElementId::from(("notification", 0u64));
    wait_for(cx, "通知の行", |cx| {
        window.frame(cx, |window, _| window.try_find(row()).is_some())
    });
    let label = window.frame(cx, |window, _| {
        window.find(row()).label().map(str::to_owned)
    });
    let label = label.expect("row label");
    assert!(
        label.starts_with("エラー broken.txt を開けません "),
        "{label}"
    );

    window.click(cx, "clear-notifications");

    wait_for(cx, "通知の行が消えるの", |cx| {
        window.frame(cx, |window, _| window.try_find(row()).is_none())
    });
}

#[gpui_kit::test]
fn an_image_follows_the_disk_and_other_binaries_offer_another_way(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("tool", "\0\u{1}")]);
    write_image(&project.join("a.png"), 30, 20, ImageFormat::Png);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    wait_for_watcher(cx, window, &project);
    let shows = |cx: &mut TestAppContext, id: &str, text: &str| {
        window
            .label(cx, id)
            .is_some_and(|label| label.starts_with(text))
    };

    window.click(cx, &project.row("a.png"));
    wait_for(cx, "画像", |cx| shows(cx, "image-info", "30 × 20 "));
    write_image(&project.join("a.png"), 64, 48, ImageFormat::Png);
    wait_for(cx, "読み直した画像", |cx| {
        shows(cx, "image-info", "64 × 48 ")
    });
    fs::remove_file(project.join("a.png")).unwrap();
    wait_for(cx, "消えた知らせ", |cx| {
        shows(cx, "image-problem", "ファイルが見つかりません")
    });

    window.click(cx, &project.row("tool"));
    window.wait(cx, "reveal");
    window.click(cx, "open-with-default-app");
    assert_eq!(cx.opened_path(), Some(project.join("tool")));
}

#[gpui_kit::test]
fn a_restricted_project_also_opens_a_program_with_the_default_app(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("run.command", "#!/bin/sh\n\0")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);

    window.click(cx, &project.row("run.command"));
    window.click(cx, "open-with-default-app");

    // 利用者が自分で選ぶ操作なので、制限しない。
    assert_eq!(cx.opened_path(), Some(project.join("run.command")));
}

/// ラベルが `label` の要素が出るのを待って、`button` で押す。
#[track_caller]
pub(super) fn press_label(cx: &mut TestAppContext, window: Win, label: &str, button: MouseButton) {
    window.wait_for_label(cx, label);
    window.frame(cx, |window, cx| {
        let position = window.find_by_label(label).bounds().center();
        window.pointer_down(position, button, cx);
        window.pointer_up(position, button, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn deleting_a_remote_branch_asks_before_losing_the_unmerged_local_one(cx: &mut TestAppContext) {
    let remote = Dir::empty();
    git(&remote.path, &["init", "-q", "--bare", "-b", "main"]);
    let project = Dir::repository(&[("a.txt", "a\n")]);
    let has_topic = |dir: &Dir| !git(&dir.path, &["branch", "--list", "topic"]).is_empty();
    let url = remote.path.to_str().unwrap();
    git(&project.path, &["remote", "add", "origin", url]);
    git(&project.path, &["switch", "-q", "-c", "topic"]);
    commit(&project.path, "b.txt", "On topic");
    git(
        &project.path,
        &["push", "-q", "-u", "origin", "main", "topic"],
    );
    git(&project.path, &["switch", "-q", "main"]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);

    press_label(cx, window, "リモート", MouseButton::Left);
    press_label(cx, window, "origin/topic", MouseButton::Right);
    press_label(cx, window, "リモートから削除", MouseButton::Left);
    window.wait_for_label(cx, "ローカルブランチ「topic」も削除する");
    window.click(cx, "ok");

    // リモートは消え、ローカルは確かめるまで残る。
    window.wait_for_label(cx, "強制的に削除");
    assert!(!has_topic(&remote));
    assert!(has_topic(&project));
    press_label(cx, window, "強制的に削除", MouseButton::Left);

    wait_for(cx, "ローカルブランチが消えるの", |_| {
        !has_topic(&project)
    });
    window.wait_gone(cx, "ok");
}

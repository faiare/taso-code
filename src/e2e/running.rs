//! 実行の構成を登録して、タイトルバー・キーから動かす流れ。

use std::fs;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    ElementId, InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, point, px,
};

use super::shortcuts::{macos_key, wait_notice};
use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, start, wait_for, wait_for_project_window,
};
use crate::child_process::tests::{wait_for_pids, wait_until_gone};
use crate::windows::{self, RunConfigured, StopRunning};

/// `dir` のプロジェクトを信頼して開く。
fn open(cx: &mut TestAppContext, project: &Dir, data: &Dir) -> Win {
    start(cx, &data.path);
    open_trusted(cx, &project.path)
}

/// 開いているダイアログの新しい構成に、名前とコマンドを入れて保存する。
#[track_caller]
fn fill(cx: &mut TestAppContext, window: Win, name: &str, command: &str) {
    window.wait(cx, "add-run-configuration");
    window.input(cx, name);
    window.press(cx, "tab");
    window.input(cx, command);
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
}

/// 実行のツールウィンドウに、`ix` 番目のタブがあるか。
fn has_tab(cx: &mut TestAppContext, window: Win, ix: u64) -> bool {
    window.frame(cx, |window, _| {
        window
            .try_find(ElementId::NamedInteger("close-run".into(), ix))
            .is_some()
    })
}

/// 実行の出力をクリックして、フォーカスを移す。
fn focus_output(cx: &mut TestAppContext, window: Win) {
    window.frame(cx, |window, cx| {
        let status = window.find("run-status").bounds();
        let output = status.center() + point(px(0.), px(60.));
        window.pointer_down(output, MouseButton::Left, cx);
        window.pointer_up(output, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

/// ラベルが `label` の要素が出るのを待ってクリックする。
#[track_caller]
pub(super) fn click_label(cx: &mut TestAppContext, window: Win, label: &str) {
    window.wait_for_label(cx, label);
    window.frame(cx, |window, cx| {
        let item = window.find_by_label(label).bounds().center();
        window.pointer_down(item, MouseButton::Left, cx);
        window.pointer_up(item, MouseButton::Left, cx);
    });
    cx.run_until_parked();
}

/// 実行できるシェルスクリプト `name` を置く。動かすと `runs` に作業ディレクトリの名前を書く。
fn add_script(project: &Dir, name: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    project.write(
        name,
        "#!/bin/sh\nbasename \"$PWD\" >> \"$(dirname \"$0\")/runs\"\n",
    );
    fs::set_permissions(project.join(name), fs::Permissions::from_mode(0o755)).unwrap();
}

/// タイトルバーから、最初の構成を足す。
#[track_caller]
fn add_first(cx: &mut TestAppContext, window: Win, name: &str, command: &str) {
    window.click(cx, "add-first-run-configuration");
    fill(cx, window, name, command);
    window.wait_label(cx, "run-configurations", name);
}

#[gpui_kit::test]
fn a_registered_command_runs_by_key_and_is_remembered_without_running(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    let project = Dir::with_files(&[("a.txt", "")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);
    add_first(cx, window, "build", "echo x >> runs; exit 5");
    assert!(!project.join("runs").exists());

    macos_key(cx, window, "ctrl-r", RunConfigured);
    window.wait_label(cx, "run-status", "終了コード 5");
    assert!(window.tool_open(cx, "run"));
    assert_eq!(project.read("runs"), "x\n");

    // もう一度実行しても、タブは増えない。
    window.click(cx, "run-selected");
    wait_for(cx, "2 度目の実行", |_| {
        project.read("runs") == "x\nx\n"
    });
    window.wait_label(cx, "run-status", "終了コード 5");
    assert!(has_tab(cx, window, 0));
    assert!(!has_tab(cx, window, 1));

    // 閉じて開き直すと、構成は残っているが、何も実行しない。
    window.frame(cx, |window, _| window.remove_window());
    wait_for(cx, "ウェルカム画面", |cx| {
        super::welcome_window(cx).is_some()
    });
    let saved = data.join("run-configurations");
    wait_for(cx, "構成の保存", |_| saved.exists());
    let mode = fs::metadata(&saved).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    window.wait_label(cx, "run-configurations", "build");
    assert!(!window.has(cx, "run-status"));
    assert_eq!(project.read("runs"), "x\nx\n");
}

/// 出力の最初の行の左端を、⌘（macOS 以外は Ctrl）を押してクリックする。
fn follow_first_output(cx: &mut TestAppContext, window: Win) {
    let modifiers = if cfg!(target_os = "macos") {
        Modifiers::command()
    } else {
        Modifiers::control()
    };
    window.frame(cx, |window, cx| {
        let rerun = window.find("rerun").bounds();
        let position = point(rerun.left() + px(8.), rerun.bottom() + px(14.));
        let down = MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        window.dispatch_event(down.to_platform_input(), cx);
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            click_count: 1,
        };
        window.dispatch_event(up.to_platform_input(), cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_path_in_the_output_is_shown_in_the_tree(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("src/deep/a.txt", "")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);
    add_first(cx, window, "build", "echo src/deep/a.txt:3:1: error");
    window.click(cx, "run-selected");
    window.wait_label(cx, "run-status", "終了コード 0");
    window.toggle_tool(cx, "project");
    assert!(!window.tool_open(cx, "project"));

    follow_first_output(cx, window);

    window.wait(cx, &project.row("src/deep/a.txt"));
    assert!(window.tool_open(cx, "project"));
}

#[gpui_kit::test]
fn a_broken_configuration_keeps_the_dialog_open(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);

    window.click(cx, "add-first-run-configuration");
    window.wait(cx, "add-run-configuration");
    window.input(cx, "build");
    window.click(cx, "ok");

    window.wait_label(cx, "run-configuration-error", "コマンドを入れてください");
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "ok");
    assert!(window.has(cx, "add-first-run-configuration"));
}

#[gpui_kit::test]
fn keys_still_work_after_a_dialog_opened_from_a_menu_closes(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "abc")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);
    add_first(cx, window, "build", "true");
    open_file(cx, window, &project, "a.txt");
    window.wait_editor(cx, "abc");

    window.click(cx, "run-configurations");
    click_label(cx, window, "構成を編集…");
    window.click(cx, "cancel");

    // 閉じたメニューでなく、エディタにフォーカスが戻る。
    window.wait_editor(cx, "abc");
}

#[gpui_kit::test]
fn a_found_command_is_added_from_the_dialog_without_running(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "")]);
    add_script(&project, "web/scripts/say hi.sh");
    let data = Dir::empty();
    let window = open(cx, &project, &data);

    window.click(cx, "add-first-run-configuration");
    window.click(cx, "add-run-configuration");
    click_label(cx, window, "'./scripts/say hi.sh'");
    // 書いていない構成が残っていれば、保存できない。
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    window.wait_label(cx, "run-configurations", "say hi.sh (web)");
    assert!(!project.join("web/scripts/runs").exists());

    window.click(cx, "run-selected");
    window.wait_label(cx, "run-status", "終了コード 0");
    assert_eq!(project.read("web/scripts/runs"), "web\n");
}

#[gpui_kit::test]
fn the_command_is_completed_with_the_keys(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("web/Makefile", "build:\nserve:\n")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);

    window.click(cx, "add-first-run-configuration");
    window.wait(cx, "add-run-configuration");
    window.press(cx, "tab");
    window.input(cx, "mak");
    window.wait_for_label(cx, "make build (web)");
    // Esc は、候補だけを閉じる。
    window.press(cx, "escape");
    assert!(!window.has_label(cx, "make build (web)"));
    window.press(cx, "down");
    window.press(cx, "down");
    window.press(cx, "enter");
    assert!(!window.has_label(cx, "make serve (web)"));
    // 続けて引数を書き、Enter で保存する。
    window.input(cx, " -j2");
    window.press(cx, "enter");
    window.wait_dialog_closed(cx, "ok");

    window.wait_label(cx, "run-configurations", "serve (web)");
    let saved = data.join("run-configurations");
    wait_for(cx, "構成の保存", |_| saved.exists());
    let saved = data.read("run-configurations");
    assert!(saved.contains("make serve -j2"), "{saved}");
}

#[gpui_kit::test]
fn clicking_a_completion_fills_the_fields(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("Makefile", "build:\nserve:\n")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);

    window.click(cx, "add-first-run-configuration");
    window.wait(cx, "add-run-configuration");
    window.press(cx, "tab");
    window.input(cx, "serve");
    click_label(cx, window, "make serve");
    window.press(cx, "enter");
    window.wait_dialog_closed(cx, "ok");
    window.wait_label(cx, "run-configurations", "serve");
}

#[gpui_kit::test]
fn a_found_command_runs_from_the_title_bar_menu(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "")]);
    add_script(&project, "scripts/hello");
    let data = Dir::empty();
    let window = open(cx, &project, &data);
    add_first(cx, window, "build", "true");

    window.click(cx, "run-configurations");
    window.wait_for_label(cx, "./scripts/hello");
    assert!(!project.join("scripts/runs").exists());
    click_label(cx, window, "./scripts/hello");
    window.wait_label(cx, "run-configurations", "hello");
    window.wait_label(cx, "run-status", "終了コード 0");
    assert!(project.join("scripts/runs").exists());

    // 構成にしたものは、もう候補に出さない。
    window.click(cx, "run-configurations");
    window.wait_for_label(cx, "構成を編集…");
    cx.run_until_parked();
    assert!(!window.has_label(cx, "./scripts/hello"));
}

#[gpui_kit::test]
fn the_close_key_closes_the_run_tab_then_the_panel_and_returns_to_the_editor(
    cx: &mut TestAppContext,
) {
    let project = Dir::with_files(&[("a.txt", "abc")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);
    open_file(cx, window, &project, "a.txt");
    add_first(cx, window, "build", "true");
    window.click(cx, "run-selected");
    window.wait_label(cx, "run-status", "終了コード 0");
    // 出力でなく、終了の状態の行をクリックする。
    window.click(cx, "run-status");
    let close = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    };

    window.press(cx, close);

    assert!(!window.tool_open(cx, "run"));
    window.wait_editor(cx, "abc");

    // タブのないパネルも、クリックして閉じられる。
    window.toggle_tool(cx, "run");
    window.frame(cx, |window, cx| {
        let at = window.find("resize-bottom").bounds().center() + point(px(0.), px(100.));
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    });
    assert!(window.editor_text(cx).is_none());
    window.press(cx, close);
    assert!(!window.tool_open(cx, "run"));
    window.wait_editor(cx, "abc");
}

#[gpui_kit::test]
fn restricted_mode_tells_why_it_does_not_run(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    add_first(cx, window, "build", "echo x >> runs");

    window.click(cx, "run-selected");

    wait_notice(cx, window, "制限モードでは実行できません");
    assert!(!window.tool_open(cx, "run"));
    assert!(!project.join("runs").exists());
}

/// 端末から 1 文字だけ読み、その番号を `key` に書くコマンド。
const READ_KEY: &str = "stty raw -echo; : > ready; dd bs=1 count=1 2>/dev/null | od -An -tx1 > tmp; stty sane; mv tmp key";

#[gpui_kit::test]
fn control_r_reaches_the_shell_and_the_running_program(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);
    add_first(cx, window, "read", &format!("echo x >> runs; {READ_KEY}"));

    // ターミナルのシェル。
    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    window.input(cx, &format!("unset HISTFILE; {READ_KEY}"));
    window.press(cx, "enter");
    wait_for(cx, "読む用意", |_| project.join("ready").exists());
    window.press(cx, "ctrl-r");
    wait_for(cx, "シェルに届いたキー", |_| {
        project.join("key").exists()
    });
    assert_eq!(project.read("key").trim(), "12");
    assert!(!project.join("runs").exists());

    // 動いている実行の出力。
    fs::remove_file(project.join("ready")).unwrap();
    fs::remove_file(project.join("key")).unwrap();
    window.click(cx, "run-selected");
    wait_for(cx, "読む用意", |_| project.join("ready").exists());
    focus_output(cx, window);
    window.press(cx, "ctrl-r");
    wait_for(cx, "プログラムに届いたキー", |_| {
        project.join("key").exists()
    });
    assert_eq!(project.read("key").trim(), "12");
    window.wait_label(cx, "run-status", "終了コード 0");
    assert_eq!(project.read("runs"), "x\n");

    // 終わった後は、フォーカスが出力にあるままで、もう一度実行する。
    macos_key(cx, window, "ctrl-r", RunConfigured);
    wait_for(cx, "2 度目の実行", |_| {
        project.read("runs") == "x\nx\n"
    });
}

/// 動き続けるコマンドを実行してから `end` を行い、プロセスが残らないことを確かめる。
#[track_caller]
fn stops_the_process(cx: &mut TestAppContext, end: impl FnOnce(&mut TestAppContext, Win)) {
    let project = Dir::with_files(&[("a.txt", "")]);
    let data = Dir::empty();
    let window = open(cx, &project, &data);
    add_first(
        cx,
        window,
        "serve",
        "echo $$ > tmp; mv tmp pids; sleep 60; true",
    );
    window.click(cx, "run-selected");
    let pids = project.join("pids");
    wait_for(cx, "プロセスの番号", |_| pids.exists());
    let pids = wait_for_pids(&pids);

    end(cx, window);

    wait_until_gone(&pids);
}

#[gpui_kit::test]
fn the_stop_key_ends_the_process_and_keeps_the_tab(cx: &mut TestAppContext) {
    stops_the_process(cx, |cx, window| {
        macos_key(cx, window, "cmd-f2", StopRunning);
        wait_for(cx, "終わりの表示", |cx| {
            window
                .label(cx, "run-status")
                .is_some_and(|label| label.contains("終了"))
        });
    });
}

#[gpui_kit::test]
fn closing_the_project_ends_the_process(cx: &mut TestAppContext) {
    stops_the_process(cx, |cx, window| {
        window.frame(cx, |window, _| window.remove_window());
        cx.run_until_parked();
    });
}

#[gpui_kit::test]
fn quitting_ends_the_process(cx: &mut TestAppContext) {
    stops_the_process(cx, |cx, _| cx.quit());
}

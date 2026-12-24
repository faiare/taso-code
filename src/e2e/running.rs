//! 実行の構成を登録して、タイトルバー・キーから動かす流れ。

use std::fs;

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{ElementId, MouseButton, TestAppContext, point, px};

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
    window.wait_for_label(cx, "構成を編集…");
    window.frame(cx, |window, cx| {
        let item = window.find_by_label("構成を編集…").bounds().center();
        window.pointer_down(item, MouseButton::Left, cx);
        window.pointer_up(item, MouseButton::Left, cx);
    });
    window.click(cx, "cancel");

    // 閉じたメニューでなく、エディタにフォーカスが戻る。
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

//! ブレークポイントを置いて、デバッグを始め、進めて、値を見る流れ。
//!
//! 言語は、行を順に「実行」するだけのテスト用のもの（`debugger/adapters/fake.rs`）。

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, Pixels, TestAppContext, point, px};

use super::running::click_label;
use super::shortcuts::wait_notice;
use super::tools::focused_editor;
use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, start, wait_for, wait_for_project_window,
};
use crate::run_configurations::{RunConfiguration, RunConfigurationStore};
use crate::windows;

const SOURCE: &str = "a = 1\nb = 2\nprint hello\nb = 3\n\nprint bye\n";

/// `main.rs` をデバッグする構成のあるプロジェクトを用意する。
fn project(cx: &mut TestAppContext, source: &str) -> (Dir, Dir) {
    let project = Dir::with_files(&[("main.rs", source)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let configurations = serde_json::from_value(serde_json::json!({
        "items": [{
            "id": 1,
            "name": "app",
            "command": "",
            "debug": { "language": "fake", "values": { "program": "main.rs" } },
        }],
        "selected": 1,
        "next_id": 2,
    }))
    .unwrap();
    let root = project.path.clone();
    cx.update(|cx| RunConfigurationStore::record(root, configurations, cx));
    (project, data)
}

/// 前面のファイルの `line` 行（1 から数える）の、印の列を押す。
pub(super) fn click_mark(cx: &mut TestAppContext, window: Win, line: u16, button: MouseButton) {
    window.frame(cx, |window, cx| {
        let editor = window.find("editor-tabs").bounds();
        let at = editor.origin + point(px(12.), top_of_text() + px(20.) * f32::from(line - 1));
        window.pointer_down(at, button, cx);
        window.pointer_up(at, button, cx);
    });
    cx.run_until_parked();
}

/// タブの並びの下から、1 行目の中ほどまで。
fn top_of_text() -> Pixels {
    px(44.)
}

fn breakpoint_lines(data: &Dir) -> Vec<u64> {
    let saved = std::fs::read_to_string(data.join("breakpoints")).unwrap_or_default();
    let Some(files) = saved
        .trim_end()
        .split('\t')
        .find(|part| part.starts_with('{'))
    else {
        return Vec::new();
    };
    let files: serde_json::Value = serde_json::from_str(files).unwrap();
    let files = files.as_object().unwrap().values();
    files
        .flat_map(|items| items.as_array().unwrap())
        .map(|item| item["line"].as_u64().unwrap())
        .collect()
}

#[track_caller]
fn wait_breakpoints(cx: &mut TestAppContext, data: &Dir, lines: &[u64]) {
    wait_for(cx, &format!("ブレークポイント {lines:?}"), |_| {
        breakpoint_lines(data) == lines
    });
}

#[gpui_kit::test]
fn stepping_shows_the_line_the_variables_and_the_output(cx: &mut TestAppContext) {
    let (project, data) = project(cx, SOURCE);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "main.rs");
    click_mark(cx, window, 3, MouseButton::Left);
    wait_breakpoints(cx, &data, &[3]);

    window.click(cx, "debug-selected");
    window.wait_label(cx, "debug-status", "停止中");
    window.wait_for_label(cx, "inner main.rs:3");
    window.wait_for_label(cx, "a = 1");
    window.wait_for_label(cx, "b = 2");
    // カーソルも、止まった行に移る。
    window.wait_for_label(cx, "3 行、1 列");

    // 開いた変数は、進んでも開いたまま。
    click_label(cx, window, "all = {…}");
    window.wait_for_label(cx, "count = 2");
    window.click(cx, "step-over");
    window.wait_for_label(cx, "inner main.rs:4");
    window.wait_for_label(cx, "count = 2");
    window.press(cx, "f8");
    window.wait_for_label(cx, "b = 3");

    // 呼び出し元のフレームを選ぶと、その行を見せる。
    click_label(cx, window, "outer main.rs:1");
    window.wait_for_label(cx, "1 行、1 列");

    window.click(cx, "resume-debugging");
    window.wait_label(cx, "debug-status", "終了");

    // タブを閉じるキーは、デバッグ・ツールウィンドウの順に閉じる。
    let close = os("cmd-w", "ctrl-shift-w");
    window.click(cx, "debug-status");
    window.press(cx, close);
    wait_for(cx, "デバッグのタブが閉じるの", |cx| {
        !window.has(cx, "debug-status")
    });
    assert!(window.tool_open(cx, "debug"));
    window.press(cx, os("cmd-w", "ctrl-w"));
    wait_for(cx, "ツールウィンドウが閉じるの", |cx| {
        !window.tool_open(cx, "debug")
    });
}

#[gpui_kit::test]
fn an_adapter_that_dies_tells_why(cx: &mut TestAppContext) {
    let (project, _data) = project(cx, "a = 1\ncrash\n");
    let window = open_trusted(cx, &project.path);
    window.click(cx, "debug-selected");
    window.wait_label(cx, "debug-status", "adapter crashed");
}

/// 1 度も止まらず、スレッドがあることも知らせていないプログラムを止める。
#[gpui_kit::test]
fn a_program_that_never_stopped_can_be_paused(cx: &mut TestAppContext) {
    let (project, _data) = project(cx, "a = 1\nwait\nprint bye\n");
    let window = open_trusted(cx, &project.path);
    window.click(cx, "debug-selected");
    window.wait_label(cx, "debug-status", "実行中");
    window.click(cx, "pause-debugging");
    window.wait_for_label(cx, "inner main.rs:2");
    window.click(cx, "resume-debugging");
    window.wait_label(cx, "debug-status", "終了");
}

/// テスト用のアダプタは、条件に対応していない。
#[gpui_kit::test]
fn an_ignored_condition_is_reported(cx: &mut TestAppContext) {
    let (project, data) = project(cx, SOURCE);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "main.rs");
    click_mark(cx, window, 2, MouseButton::Left);
    wait_breakpoints(cx, &data, &[2]);
    click_mark(cx, window, 2, MouseButton::Right);
    window.wait(cx, "remove-breakpoint");
    window.input(cx, "a > 1");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    window.click(cx, "debug-selected");
    window.wait_label(cx, "debug-status", "停止中");
    window.click(cx, "copy-debug-output");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.unwrap().trim_end(),
        "このデバッガーは、ブレークポイントの「条件」に対応していません。指定した行では毎回止まります。"
    );
}

#[gpui_kit::test]
fn breakpoints_follow_edits_and_are_edited_by_right_click(cx: &mut TestAppContext) {
    let (project, data) = project(cx, SOURCE);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "main.rs");
    click_mark(cx, window, 2, MouseButton::Left);
    click_mark(cx, window, 4, MouseButton::Left);
    wait_breakpoints(cx, &data, &[2, 4]);

    // 1 行目の終わりで改行する。
    window.press(cx, "end");
    window.press(cx, "enter");
    wait_breakpoints(cx, &data, &[3, 5]);

    click_mark(cx, window, 5, MouseButton::Right);
    window.wait(cx, "remove-breakpoint");
    window.input(cx, "a > 1");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "条件の保存", |_| {
        data.read("breakpoints").contains("a > 1")
    });

    click_mark(cx, window, 3, MouseButton::Left);
    wait_breakpoints(cx, &data, &[5]);
}

#[gpui_kit::test]
fn restricted_mode_places_breakpoints_but_does_not_debug(cx: &mut TestAppContext) {
    let (project, data) = project(cx, SOURCE);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "main.rs");
    click_mark(cx, window, 1, MouseButton::Left);
    wait_breakpoints(cx, &data, &[1]);
    window.click(cx, "debug-selected");
    wait_notice(cx, window, "制限モードではデバッグできません");
}

#[gpui_kit::test]
fn the_kind_and_its_fields_are_saved(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("main.rs", SOURCE)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.click(cx, "add-first-run-configuration");
    window.wait(cx, "add-run-configuration");
    window.input(cx, "app");
    window.click(cx, "run-configuration-kind");
    click_label(cx, window, "Fake");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    let root = project.path.clone();
    let saved: Option<RunConfiguration> = cx.update(|cx| {
        RunConfigurationStore::get(&root, cx).and_then(|saved| saved.selected().cloned())
    });
    assert_eq!(saved.unwrap().debug.unwrap().language, "fake");
}

#[gpui_kit::test]
fn hovering_a_variable_shows_its_value_only_while_paused(cx: &mut TestAppContext) {
    let (project, _data) = project(cx, SOURCE);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "main.rs");
    let editor = window.frame(cx, focused_editor);
    // 2 行目の `b` に重ねる。
    let hover = |cx: &mut TestAppContext| {
        let answer = window.frame(cx, |window, cx| {
            let state = editor.read(cx);
            let provider = state.lsp().hover_provider.clone().unwrap();
            let text = state.text().clone();
            provider.hover(&text, 6, window, cx)
        });
        let shown = Rc::new(RefCell::new(None));
        let result = shown.clone();
        cx.foreground_executor()
            .spawn(async move { *result.borrow_mut() = Some(answer.await) })
            .detach();
        wait_for(cx, "ホバーの答え", |_| shown.borrow().is_some());
        shown.take().unwrap().ok().flatten()
    };
    assert!(hover(cx).is_none());
    click_mark(cx, window, 3, MouseButton::Left);
    window.click(cx, "debug-selected");
    window.wait_label(cx, "debug-status", "停止中");
    window.wait_for_label(cx, "b = 2");
    let shown = format!("{:?}", hover(cx).unwrap());
    assert!(shown.contains("b = 2"), "{shown}");
}

/// OS で違うキー。
fn os(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

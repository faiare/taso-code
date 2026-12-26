//! ステータスバーから、ファイルの種類を選び直す流れ。

use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
use gpui_kit::{MouseButton, TestAppContext};

use super::files::open_single;
use super::{Dir, Win, open_file, open_trusted, secondary, start, wait_for};
use crate::file_types::FileTypeStore;

const BUTTON: &str = "file-type";

/// 種類の一覧を開き、`query` で絞った先頭の種類を選ぶ。
#[track_caller]
fn choose(cx: &mut TestAppContext, window: Win, query: &str) {
    window.click(cx, BUTTON);
    window.wait(cx, "command");
    window.input(cx, query);
    window.press(cx, "enter");
    window.wait_gone(cx, "command");
}

#[gpui_kit::test]
fn a_file_type_chosen_from_the_status_bar_is_kept_for_the_file(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n"), ("b.py", "two\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    assert!(!window.has(cx, BUTTON));
    open_file(cx, window, &project, "b.py");
    window.wait_label(cx, BUTTON, "Python");
    open_file(cx, window, &project, "a.txt");
    window.wait_label(cx, BUTTON, "プレーンテキスト");

    // Esc で閉じると、エディタに戻る。
    window.click(cx, BUTTON);
    window.wait(cx, "command");
    window.press(cx, "escape");
    window.wait_gone(cx, "command");
    window.wait_editor(cx, "one\n");

    choose(cx, window, "yml");
    window.wait_label(cx, BUTTON, "YAML");
    // フォーカスはエディタに戻り、コメントの記号は YAML のものになる。
    window.press(cx, &secondary("/"));
    window.wait_editor(cx, "# one\n");
    wait_for(cx, "自動保存", |_| project.read("a.txt") == "# one\n");

    // ほかのファイルの種類は変わらず、開き直しても選んだ種類のまま。
    open_file(cx, window, &project, "b.py");
    window.wait_label(cx, BUTTON, "Python");
    window.click(cx, &project.tab("a.txt"));
    window.wait_gone(cx, &project.tab("a.txt"));
    open_file(cx, window, &project, "a.txt");
    window.wait_label(cx, BUTTON, "YAML");

    let saving = cx.update(FileTypeStore::flush);
    cx.foreground_executor().block_test(saving);
    assert!(data.read("file-types").contains("\"yaml\""));

    choose(cx, window, "自動");
    window.wait_label(cx, BUTTON, "プレーンテキスト");
}

#[gpui_kit::test]
fn a_file_type_can_be_chosen_without_a_project(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("run", "echo\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_single(cx, &files, "run");
    window.wait_label(cx, BUTTON, "プレーンテキスト");

    // 一覧の項目は、クリックでも選べる。
    window.click(cx, BUTTON);
    window.wait_for_label(cx, "Blade");
    window.frame(cx, |window, cx| {
        let item = window.find_by_label("Blade").bounds().center();
        window.pointer_down(item, MouseButton::Left, cx);
        window.pointer_up(item, MouseButton::Left, cx);
    });
    window.wait_gone(cx, "command");
    window.wait_label(cx, BUTTON, "Blade");

    choose(cx, window, "zsh");
    window.wait_label(cx, BUTTON, "Shell");
    window.press(cx, &secondary("w"));
    window.wait_gone(cx, &files.tab("run"));

    let window = open_single(cx, &files, "run");
    window.wait_label(cx, BUTTON, "Shell");
}

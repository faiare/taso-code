//! キーの組を vim にして、エディタでモードを使い分ける流れ。

use gpui_kit::TestAppContext;

use super::tools::focused_editor;
use super::{Dir, Win, open_file, open_trusted, secondary, start, wait_for};
use crate::settings::{KeymapScheme, Settings};

fn project(cx: &mut TestAppContext, text: &str) -> (Dir, Dir, Win) {
    project_with(cx, text, r#"{"keymap": "vim"}"#)
}

fn project_with(cx: &mut TestAppContext, text: &str, settings: &str) -> (Dir, Dir, Win) {
    let project = Dir::with_files(&[("a.txt", text), ("b.txt", "other\n")]);
    let data = Dir::with_files(&[("settings.json", settings)]);
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    (project, data, window)
}

fn mode(cx: &mut TestAppContext, window: Win, label: &str) {
    window.wait_label(cx, "vim-mode", label);
}

fn text(cx: &mut TestAppContext, window: Win) -> String {
    window.editor_text(cx).expect("an editor")
}

#[gpui_kit::test]
fn keys_edit_only_in_the_insert_mode_and_one_undo_restores_an_insertion(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one two\nthree\n");
    mode(cx, window, "NORMAL");
    // 割り当てのない文字は、入らない。
    window.input(cx, "Q&");
    assert_eq!(text(cx, window), "one two\nthree\n");

    window.input(cx, "cw");
    mode(cx, window, "INSERT");
    window.input(cx, "1");
    window.press(cx, "enter");
    window.input(cx, "x");
    window.press(cx, "backspace");
    window.input(cx, "y");
    window.press(cx, "escape");
    mode(cx, window, "NORMAL");
    assert_eq!(text(cx, window), "1\ny two\nthree\n");

    window.input(cx, "u");
    window.wait_editor(cx, "one two\nthree\n");
    window.press(cx, "ctrl-r");
    window.wait_editor(cx, "1\ny two\nthree\n");
}

#[gpui_kit::test]
fn enter_and_backspace_only_move_in_the_normal_mode(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one\ntwo\n");
    window.press(cx, "enter");
    window.input(cx, "x");
    window.wait_editor(cx, "one\nwo\n");
    window.press(cx, "backspace");
    window.press(cx, "tab");
    window.press(cx, "delete");
    window.wait_editor(cx, "one\no\n");
}

#[gpui_kit::test]
fn a_visual_deletion_is_put_in_another_file(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, "one\ntwo\nthree\n");
    window.input(cx, "Vj");
    mode(cx, window, "VISUAL LINE");
    window.input(cx, "d");
    window.wait_editor(cx, "three\n");
    window.input(cx, "u");
    window.wait_editor(cx, "one\ntwo\nthree\n");
    // 取り消しても、選択は戻らない。
    mode(cx, window, "NORMAL");

    open_file(cx, window, &project, "b.txt");
    window.input(cx, "p");
    window.wait_editor(cx, "other\none\ntwo\n");
}

#[gpui_kit::test]
fn selecting_with_other_keys_starts_the_visual_mode(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one two\n");
    window.press(cx, "shift-right");
    window.press(cx, "shift-right");
    mode(cx, window, "VISUAL");
    window.input(cx, "d");
    window.wait_editor(cx, "e two\n");
    mode(cx, window, "NORMAL");
}

#[gpui_kit::test]
fn searching_moves_the_cursor_and_completes_an_operator(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one two three two\n");
    window.input(cx, "/");
    window.wait_for_label(cx, "ファイルの中を検索");
    window.input(cx, "none");
    window.press(cx, "enter");
    window.wait_for_label(cx, "見つかりません");
    window.press(cx, "escape");
    assert!(!window.has_label(cx, "ファイルの中を検索"));

    window.input(cx, "/two");
    window.press(cx, "enter");
    window.input(cx, "nx");
    window.wait_editor(cx, "one two three wo\n");

    window.input(cx, "0d/three");
    window.press(cx, "enter");
    window.wait_editor(cx, "three wo\n");
}

#[gpui_kit::test]
fn other_shortcuts_work_in_every_mode(cx: &mut TestAppContext) {
    // 行を下へ移す。どの OS でも、vim のキーと重ならない。
    const MOVE_LINE_DOWN: &str = "alt-shift-down";
    let (_project, _data, window) = project(cx, "one\ntwo\nthree\n");
    window.press(cx, MOVE_LINE_DOWN);
    window.wait_editor(cx, "two\none\nthree\n");
    window.input(cx, "i");
    window.press(cx, MOVE_LINE_DOWN);
    window.wait_editor(cx, "two\nthree\none\n");
}

#[gpui_kit::test]
fn switching_the_keymap_away_types_again(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one\n");
    window.input(cx, "x");
    window.wait_editor(cx, "ne\n");
    cx.update(|cx| Settings::set_keymap(KeymapScheme::JetBrains, cx));
    cx.run_until_parked();
    assert!(!window.has(cx, "vim-mode"));
    window.input(cx, "x");
    window.wait_editor(cx, "xne\n");
}

#[gpui_kit::test]
fn japanese_is_typed_only_in_the_insert_mode(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one\n");
    window.input(cx, "日本語");
    assert_eq!(text(cx, window), "one\n");
    window.input(cx, "i日本語");
    window.wait_editor(cx, "日本語one\n");
}

#[gpui_kit::test]
fn registers_are_shared_between_windows(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one two\n");
    let other = Dir::with_files(&[("c.txt", "three\n")]);
    let second = open_trusted(cx, &other.path);
    open_file(cx, second, &other, "c.txt");
    window.input(cx, "\"adw");
    window.wait_editor(cx, "two\n");
    second.input(cx, "\"aP");
    second.wait_editor(cx, "one three\n");
}

#[gpui_kit::test]
fn the_clipboard_follows_the_setting_and_the_standard_keys(cx: &mut TestAppContext) {
    let clipboard = |cx: &mut TestAppContext| cx.read_from_clipboard().and_then(|it| it.text());
    let (_project, _data, window) = project(cx, "one\ntwo\n");
    window.input(cx, "yy");
    assert_eq!(clipboard(cx), None);
    window.input(cx, "V");
    window.press(cx, &secondary("c"));
    assert_eq!(clipboard(cx).as_deref(), Some("one\n"));
    mode(cx, window, "VISUAL LINE");
    window.input(cx, "jd");
    window.wait_editor(cx, "");
    if cfg!(target_os = "macos") {
        // ほかの OS の Ctrl+V は、vim のキー。
        window.press(cx, "cmd-v");
        window.wait_editor(cx, "one\n");
        window.input(cx, "dd");
    }

    cx.update(|cx| Settings::set_vim_clipboard(true, cx));
    window.input(cx, "ix");
    window.press(cx, "escape");
    window.input(cx, "yy");
    assert_eq!(clipboard(cx).as_deref(), Some("x\n"));
}

#[gpui_kit::test]
fn every_cursor_types_and_repeats_the_motion(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "one a\ntwo b\n");
    // Linux では、カーソルを足すキーに別の操作が割り当ててある。
    window.frame(cx, |window, cx| {
        focused_editor(window, cx).update(cx, |editor, cx| {
            editor.set_selections(vec![(0..0, false), (6..6, false)], cx);
        });
    });
    window.input(cx, "cwx");
    window.wait_editor(cx, "x a\nx b\n");
    window.press(cx, "escape");
    window.input(cx, "wD");
    window.wait_editor(cx, "x \nx \n");
    window.press(cx, "escape");
    window.input(cx, "x");
    window.wait_editor(cx, "x\nx \n");
}

#[gpui_kit::test]
fn keys_can_be_mapped_in_each_mode(cx: &mut TestAppContext) {
    let settings = r#"{"keymap": "vim", "vimKeys": {
        "insert": {"jj": "<Esc>", "kx": "<Esc>uix"},
        "normal": {" d": "/two<CR>dd", "gz": "x"}
    }}"#;
    let (_project, _data, window) = project_with(cx, "one\ntwo\nthree\n", settings);
    window.input(cx, "iajbjj");
    mode(cx, window, "NORMAL");
    window.wait_editor(cx, "ajbone\ntwo\nthree\n");
    window.input(cx, " d");
    window.wait_editor(cx, "ajbone\nthree\n");
    // 割り当ての途中でほかのキーを打てば、打ったとおりに動く。
    window.input(cx, "gg");
    window.input(cx, "gz");
    window.wait_editor(cx, "jbone\nthree\n");
    window.input(cx, " x");
    window.wait_editor(cx, "jone\nthree\n");
    // `f` の後の文字は、割り当てにしない。
    window.input(cx, "f x");
    window.wait_editor(cx, "jne\nthree\n");
}

#[gpui_kit::test]
fn commands_save_open_and_close_files(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx, "one\ntwo\n");
    window.input(cx, "x:w");
    window.press(cx, "enter");
    let path = project.path.join("a.txt");
    wait_for(cx, "保存", |_| {
        std::fs::read_to_string(&path).unwrap() == "ne\ntwo\n"
    });
    window.input(cx, "mA:e b.txt");
    window.press(cx, "enter");
    window.wait_editor(cx, "other\n");
    // 大文字のマークは、ファイルをまたぐ。
    window.input(cx, "'A");
    window.wait_editor(cx, "ne\ntwo\n");
    window.press(cx, "ctrl-o");
    window.wait_editor(cx, "other\n");
    window.press(cx, "ctrl-i");
    window.wait_editor(cx, "ne\ntwo\n");

    window.input(cx, ":%s/\\w\\+/<&>/");
    window.press(cx, "enter");
    window.wait_editor(cx, "<ne>\n<two>\n");
    window.input(cx, "u");
    window.wait_editor(cx, "ne\ntwo\n");
    window.input(cx, "x:wq");
    window.press(cx, "enter");
    window.wait_editor(cx, "other\n");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "e\ntwo\n");

    // `!` を付ければ、変更を捨てて閉じる。
    window.input(cx, "x:q!");
    window.press(cx, "enter");
    wait_for(cx, "閉じるの", |cx| window.editor_text(cx).is_none());
    let other = std::fs::read_to_string(project.path.join("b.txt")).unwrap();
    assert_eq!(other, "other\n");
}

#[gpui_kit::test]
fn a_change_is_repeated_and_undone_at_once(cx: &mut TestAppContext) {
    let (_project, _data, window) = project(cx, "a b\na b\na b\n");
    window.input(cx, "cw(x");
    window.press(cx, "escape");
    let first = text(cx, window);
    let changed = first.lines().next().unwrap().to_owned();
    window.input(cx, "j0.");
    window.wait_editor(cx, &format!("{changed}\n{changed}\na b\n"));
    window.input(cx, "u");
    window.wait_editor(cx, &first);
    // 矩形に打った文字も、1 度で取り消せる。
    window.input(cx, "G0");
    window.press(cx, "ctrl-v");
    mode(cx, window, "VISUAL BLOCK");
    window.input(cx, "kI- ");
    window.press(cx, "escape");
    window.wait_editor(cx, &format!("{changed}\n- a b\n- a b\n"));
    window.input(cx, "u");
    window.wait_editor(cx, &first);
}

#[gpui_kit::test]
fn lines_are_reformatted_with_the_equal_key(cx: &mut TestAppContext) {
    let settings = r#"{"keymap": "vim", "formattingOrder": ["whitespace"]}"#;
    let (_project, _data, window) = project_with(cx, "a  \nb  \nc  \n", settings);
    window.input(cx, "j==");
    window.wait_editor(cx, "a  \nb\nc  \n");
    mode(cx, window, "NORMAL");
    window.input(cx, ">>");
    window.wait_editor(cx, "a  \n  b\nc  \n");
}

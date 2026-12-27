//! 言語サーバーのない言語の、組み込みの補完と定義へ移動。

use gpui_kit::TestAppContext;

use super::completion::{menu, type_chars};
use super::files::open_single;
use super::tools::{focused_editor, secondary_click};
use super::{Dir, Win, keep_restricted, open_file, start, wait_for, wait_for_project_window};
use crate::windows;

const MAIN: &str = "\
import model.User;

class Main {
    int total(int count) {
        return count;
    }

    void run(User user) {

    }
}
";

fn open_restricted(cx: &mut TestAppContext, project: &Dir) -> Win {
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    window
}

/// 補完と定義の受け口があるか。
fn connected(cx: &mut TestAppContext, window: Win) -> (bool, bool) {
    window.frame(cx, |window, cx| {
        let editor = focused_editor(window, cx);
        let lsp = editor.read(cx).lsp();
        (
            lsp.completion_provider.is_some(),
            lsp.definition_provider.is_some(),
        )
    })
}

/// カーソルのある行。
fn cursor_line(cx: &mut TestAppContext, window: Win) -> String {
    window.frame(cx, |window, cx| {
        let editor = focused_editor(window, cx);
        let editor = editor.read(cx);
        let line = editor.cursor_position().line as usize;
        let text = editor.text().to_string();
        text.lines().nth(line).unwrap_or_default().to_owned()
    })
}

/// `typed` を打ち、先頭に出た `label` を確定する。
#[track_caller]
fn complete(cx: &mut TestAppContext, window: Win, typed: &str, label: &str) {
    type_chars(cx, window, typed);
    wait_for(cx, &format!("先頭の候補 {label}"), |cx| {
        menu(cx, window).is_some_and(|found| found.first().is_some_and(|it| it == label))
    });
    window.press(cx, "tab");
}

/// `written` を ⌘ クリックする。例は ASCII だけなので、バイトの位置で足りる。
fn click_name(cx: &mut TestAppContext, window: Win, written: &str) {
    let text = window.editor_text(cx).expect("editor");
    let at = text.find(written).expect("written");
    secondary_click(cx, window, at..at + 1);
}

#[gpui_kit::test]
#[ignore = "waits for outline and vocabulary"]
fn java_is_completed_and_followed_in_restricted_mode(cx: &mut TestAppContext) {
    let user = "package model;\n\npublic class User {}\n";
    let project = Dir::with_files(&[
        ("Main.java", MAIN),
        ("model/User.java", user),
        ("other/User.java", "package other;\n\nclass User {}\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_restricted(cx, &project);
    open_file(cx, window, &project, "Main.java");

    // `run` の中の、空の行。
    for _ in 0..8 {
        window.press(cx, "down");
    }
    complete(cx, window, "tot", "total");
    // カーソルは括弧の中にある。
    window.input(cx, "1");
    wait_for(cx, "呼び出しの補完", |cx| {
        cursor_line(cx, window) == "total(1)"
    });
    window.press(cx, "end");
    window.input(cx, ";");
    window.press(cx, "enter");
    complete(cx, window, "ArrayLis", "ArrayList");
    wait_for(cx, "import の追加", |cx| {
        window
            .editor_text(cx)
            .is_some_and(|text| text.contains("import java.util.ArrayList;\n"))
    });
    assert_eq!(cursor_line(cx, window), "ArrayList");
    let edited = window.editor_text(cx).unwrap();

    click_name(cx, window, "total(1)");
    wait_for(cx, "ファイルの中の移動", |cx| {
        cursor_line(cx, window) == "    int total(int count) {"
    });
    window.click(cx, "go-back");
    wait_for(cx, "移動する前の行", |cx| {
        cursor_line(cx, window) == "total(1);"
    });

    // 同じ名前のファイルは 2 つあるが、`import` で決まる。
    click_name(cx, window, "User user");
    window.wait_editor(cx, user);
    wait_for(cx, "宣言の行", |cx| {
        cursor_line(cx, window) == "public class User {}"
    });
    window.click(cx, "go-back");
    window.wait_editor(cx, &edited);
}

#[gpui_kit::test]
fn the_assist_stays_connected_when_the_project_becomes_trusted(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("Main.java", MAIN), ("notes.txt", "a\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_restricted(cx, &project);
    open_file(cx, window, &project, "Main.java");
    assert_eq!(connected(cx, window), (true, true));

    window.click(cx, "trust");
    window.wait_gone(cx, "trust");
    open_file(cx, window, &project, "notes.txt");
    open_file(cx, window, &project, "Main.java");
    assert_eq!(connected(cx, window), (true, true));

    // 種類を選び直すと、言語サーバーが受け口を外した後に付け直す。
    for (query, expected) in [("プレーン", (false, false)), ("kotlin", (true, true))] {
        window.click(cx, "file-type");
        window.wait(cx, "command");
        window.input(cx, query);
        window.press(cx, "enter");
        window.wait_gone(cx, "command");
        window.wait_editor(cx, MAIN);
        assert_eq!(connected(cx, window), expected, "{query}");
    }
}

#[gpui_kit::test]
fn a_file_opened_alone_has_the_assist(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("Main.java", MAIN)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_single(cx, &files, "Main.java");
    assert_eq!(connected(cx, window), (true, true));
}

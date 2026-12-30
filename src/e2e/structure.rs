//! ファイルの構造（シンボルの一覧）を出して、絞り込んで移動する流れ。

use gpui_kit::component::input::Position;
use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{Role, TestAppContext};
use serde_json::{Value, json};

use super::files::open_single;
use super::refactoring::wait_notice;
use super::shortcuts::{macos_key, results, wait_first_result};
use super::tools::focused_editor;
use super::{
    Dir, Win, element_id, keep_restricted, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window,
};
use crate::editor_tabs::ShowStructure;
use crate::lsp::tests::{FakePhpServer, logged};
use crate::windows::{self, SearchEverywhere};
use crate::workbench::tests::language_servers;

const MAIN: &str = "\
class Main {
    int total(int count) {
        return count;
    }

    void run() {
        total(1);
    }
}

class Other {
    void run(int times) {}
}
";

const MESSAGE: &str = "file-structure-message";

fn show(cx: &mut TestAppContext, window: Win) {
    macos_key(cx, window, "cmd-f12", ShowStructure);
    window.wait(cx, "file-structure");
}

/// 選ばれている行の名前と、その番号。
fn selected(cx: &mut TestAppContext, window: Win) -> Option<(usize, String)> {
    let command = element_id("command");
    window.frame(cx, |window, _| {
        window
            .elements()
            .iter()
            .filter(|element| {
                element.role() == Some(Role::ListBoxOption) && element.path().contains(&command)
            })
            .enumerate()
            .find(|(_, element)| element.selected() == Some(true))
            .and_then(|(ix, element)| Some((ix, element.label()?.to_owned())))
    })
}

#[track_caller]
fn wait_selected(cx: &mut TestAppContext, window: Win, row: usize, name: &str) {
    wait_for(
        cx,
        &format!("{row} 行目の「{name}」が選ばれるの"),
        |cx| selected(cx, window) == Some((row, name.to_owned())),
    );
}

fn set_cursor(cx: &mut TestAppContext, window: Win, line: u32, column: u32) {
    window.frame(cx, |window, cx| {
        focused_editor(window, cx).update(cx, |state, cx| {
            state.set_cursor_position(Position::new(line, column), window, cx);
        });
    });
}

/// エディタにフォーカスが戻って、カーソルが `(行, 列)` に来るのを待つ。
#[track_caller]
fn wait_cursor(cx: &mut TestAppContext, window: Win, line: u32, column: u32) {
    wait_for(
        cx,
        &format!("カーソルが {line}:{column} に来るの"),
        |cx| {
            window.editor_text(cx).is_some()
                && window.frame(cx, |window, cx| {
                    focused_editor(window, cx).read(cx).cursor_position()
                        == Position::new(line, column)
                })
        },
    );
}

fn restricted(cx: &mut TestAppContext, project: &Dir) -> Win {
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    window
}

#[gpui_kit::test]
fn java_symbols_are_listed_filtered_and_jumped_to_in_restricted_mode(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("Main.java", MAIN)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = restricted(cx, &project);
    open_file(cx, window, &project, "Main.java");
    set_cursor(cx, window, 6, 8);

    show(cx, window);
    wait_selected(cx, window, 2, "run");
    assert_eq!(
        results(cx, window),
        ["Main", "total", "run", "Other", "run"]
    );

    // 合わない親も、選べない行として出す。
    window.input(cx, "tot");
    wait_for(cx, "絞り込み", |cx| {
        results(cx, window) == ["Main", "total"]
    });
    wait_selected(cx, window, 1, "total");
    window.press(cx, "enter");
    window.wait_gone(cx, "file-structure");
    wait_cursor(cx, window, 1, 8);

    // 移動する前に戻れる。
    window.click(cx, "go-back");
    wait_cursor(cx, window, 6, 8);

    // 打った文字を消すと、カーソルのある所に戻る。
    show(cx, window);
    window.input(cx, "O");
    wait_first_result(cx, window, "Main");
    wait_selected(cx, window, 2, "Other");
    window.press(cx, "backspace");
    wait_selected(cx, window, 2, "run");
    window.press(cx, "down");
    window.press(cx, "down");
    wait_selected(cx, window, 4, "run");
    window.press(cx, "enter");
    wait_cursor(cx, window, 11, 9);
}

#[gpui_kit::test]
fn the_list_is_closed_without_moving(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("Main.java", MAIN)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "Main.java");
    set_cursor(cx, window, 6, 8);

    for key in ["escape".to_owned(), secondary("w")] {
        show(cx, window);
        window.input(cx, "tot");
        wait_first_result(cx, window, "Main");
        window.press(cx, &key);
        window.wait_gone(cx, "file-structure");
        wait_cursor(cx, window, 6, 8);
        assert!(window.has(cx, &project.tab("Main.java")));
    }

    // どこでも検索を開くと、入れ替わる。閉じると、エディタに戻る。
    show(cx, window);
    macos_key(cx, window, "cmd-shift-a", SearchEverywhere);
    window.wait(cx, "quick-search");
    assert!(!window.has(cx, "file-structure"));
    window.press(cx, "escape");
    window.wait_gone(cx, "quick-search");
    wait_cursor(cx, window, 6, 8);
}

#[gpui_kit::test]
fn a_file_without_a_project_lists_what_it_can_and_tells_the_rest(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("Main.java", MAIN), ("a.py", "def a(): pass\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_single(cx, &files, "Main.java");
    show(cx, window);
    wait_first_result(cx, window, "Main");
    window.input(cx, "Other");
    wait_selected(cx, window, 0, "Other");
    window.press(cx, "enter");
    wait_cursor(cx, window, 10, 6);

    // ⌘W は、一覧だけを閉じる。
    show(cx, window);
    window.press(cx, &secondary("w"));
    window.wait_gone(cx, "file-structure");
    assert!(window.has(cx, &files.tab("Main.java")));

    let window = open_single(cx, &files, "a.py");
    show(cx, window);
    window.wait_label(
        cx,
        MESSAGE,
        "シンボルを調べるには、このファイルのあるディレクトリをプロジェクトとして開いてください",
    );
}

#[gpui_kit::test]
fn the_reason_is_told_when_there_are_no_symbols(cx: &mut TestAppContext) {
    let large = "a\n".repeat(crate::document::LIGHT_BYTES / 2 + 1);
    let project = Dir::with_files(&[
        ("Empty.java", "// none\n"),
        ("a.py", "a = 1\n"),
        ("large.py", &large),
        ("note.txt", "a\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = restricted(cx, &project);
    let told = |cx: &mut TestAppContext, name: &str, message: &str| {
        open_file(cx, window, &project, name);
        show(cx, window);
        window.wait_label(cx, MESSAGE, message);
        window.press(cx, "escape");
        window.wait_gone(cx, "file-structure");
    };
    told(cx, "Empty.java", "このファイルにはシンボルがありません");
    told(
        cx,
        "a.py",
        "制限モードでは言語サーバーを使えないので、シンボルを調べられません",
    );
    told(cx, "large.py", "ファイルが大きいので、シンボルを調べません");
    window.click(cx, "trust");
    window.wait_gone(cx, "trust");
    told(
        cx,
        "note.txt",
        "このファイルに対応する言語サーバーがありません",
    );

    // ファイルを開いていなければ、一覧を出さずに知らせる。
    for name in ["Empty.java", "a.py", "large.py", "note.txt"] {
        open_file(cx, window, &project, name);
        window.press(cx, &secondary("w"));
        window.wait_gone(cx, &project.tab(name));
    }
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(ShowStructure), cx);
    });
    wait_notice(
        cx,
        window,
        "ファイルの構造は、ファイルをエディタで開いているときに表示できます",
    );
    assert!(!window.has(cx, "file-structure"));
}

fn symbol(name: &str, lines: (u32, u32), name_at: (u32, u32), children: &[Value]) -> Value {
    json!({
        "name": name, "kind": 5,
        "range": {
            "start": {"line": lines.0, "character": 0},
            "end": {"line": lines.1, "character": 1}
        },
        "selectionRange": {
            "start": {"line": name_at.0, "character": name_at.1},
            "end": {"line": name_at.0, "character": name_at.1 + 1}
        },
        "children": children
    })
}

#[gpui_kit::test]
fn symbols_of_the_language_server_are_jumped_to(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[(
        "a.php",
        "<?php\nclass A {\n  /*😀*/ function b() {\n  }\n}\n",
    )]);
    let b = symbol("b", (2, 3), (2, 18), &[]);
    let php = FakePhpServer::new(&json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "documentSymbolProvider": true
        },
        "results": {"textDocument/documentSymbol": [symbol("A", (1, 4), (1, 6), &[b])]}
    }));
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| php.serve(servers)));
    open_file(cx, window, &project, "a.php");

    show(cx, window);
    wait_selected(cx, window, 0, "A");
    assert_eq!(results(cx, window), ["A", "b"]);
    window.input(cx, "b");
    wait_selected(cx, window, 1, "b");
    window.press(cx, "enter");

    // 絵文字は、エディタでは 1 文字、サーバーでは 2 つ分。
    wait_cursor(cx, window, 2, 17);
    assert_eq!(logged(php.log(), "textDocument/documentSymbol").len(), 1);
}

//! 実装と型定義へ移動する流れ。

use std::fs;

use gpui_kit::TestAppContext;
use gpui_kit::component::input::Position;
use serde_json::{Value, json};

use super::files::open_single;
use super::refactoring::wait_notice;
use super::shortcuts::results;
use super::tools::focused_editor;
use super::wait_for_project_window;
use super::{Dir, Win, keep_restricted, open_file, open_trusted, secondary, start, wait_for};
use crate::lsp::tests::{FakePhpServer, logged};
use crate::windows;
use crate::workbench::tests::language_servers;

const SHAPE: &str = "<?php\ninterface Shape {}\nfunction f(Shape $s) {}\n";
const CIRCLE: &str = "<?php\n/* 😀 */ class Circle implements Shape {}\n";

fn place(project: &Dir, name: &str, line: u32, column: u32) -> Value {
    json!({
        "uri": format!("file://{}", project.path.join(name).display()),
        "range": {
            "start": {"line": line, "character": column},
            "end": {"line": line, "character": column + 5}
        }
    })
}

fn implementation_key() -> String {
    secondary("alt-b")
}

pub(super) fn set_cursor(cx: &mut TestAppContext, window: Win, line: u32, column: u32) {
    window.frame(cx, |window, cx| {
        focused_editor(window, cx).update(cx, |state, cx| {
            state.set_cursor_position(Position::new(line, column), window, cx);
        });
    });
}

/// 偽の php-taso-lsp が `results` と答えるプロジェクトを開き、`Shape.php` を前面にする。
pub(super) fn opened(
    cx: &mut TestAppContext,
    project: &Dir,
    data: &Dir,
    capabilities: &Value,
    results: &Value,
) -> (Win, FakePhpServer) {
    let php = FakePhpServer::new(&json!({"capabilities": capabilities, "results": results}));
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| php.serve(servers)));
    open_file(cx, window, project, "Shape.php");
    set_cursor(cx, window, 1, 12);
    (window, php)
}

fn project() -> Dir {
    Dir::with_files(&[
        ("Shape.php", SHAPE),
        ("Circle.php", CIRCLE),
        ("Square.php", "<?php\nclass Square implements Shape {}\n"),
    ])
}

fn able() -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "implementationProvider": true,
        "typeDefinitionProvider": true
    })
}

#[gpui_kit::test]
fn one_of_several_implementations_is_chosen_and_can_be_undone_by_going_back(
    cx: &mut TestAppContext,
) {
    let (project, data) = (project(), Dir::empty());
    let answers = json!({"textDocument/implementation": [
        place(&project, "Circle.php", 1, 15),
        place(&project, "Square.php", 1, 6)
    ]});
    let (window, _php) = opened(cx, &project, &data, &able(), &answers);

    window.press(cx, &implementation_key());
    window.wait(cx, "place-picker");
    assert_eq!(
        results(cx, window),
        [
            "Circle.php:2 /* 😀 */ class Circle implements Shape {}",
            "Square.php:2 class Square implements Shape {}"
        ]
    );
    // 選ばずに閉じると、元の所に戻る。
    window.press(cx, "escape");
    window.wait_gone(cx, "place-picker");
    window.wait_editor(cx, SHAPE);

    window.press(cx, &implementation_key());
    window.wait(cx, "place-picker");
    window.input(cx, "circle");
    wait_for(cx, "絞り込み", |cx| results(cx, window).len() == 1);
    window.press(cx, "enter");
    window.wait_gone(cx, "place-picker");
    window.wait_editor(cx, CIRCLE);
    // 絵文字は、エディタでは 1 文字、サーバーでは 2 つ分。
    window.wait_label(cx, "cursor-position", "2 行、15 列");

    window.click(cx, "go-back");
    window.wait_editor(cx, SHAPE);
    window.wait_label(cx, "cursor-position", "2 行、13 列");
}

#[gpui_kit::test]
fn the_only_type_definition_is_opened_at_once(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let answers = json!({"textDocument/typeDefinition": place(&project, "Shape.php", 1, 10)});
    let (window, _php) = opened(cx, &project, &data, &able(), &answers);
    set_cursor(cx, window, 2, 18);

    window.press(cx, "ctrl-shift-b");
    window.wait_label(cx, "selection-size", "5 文字、1 行を選択");
    window.wait_label(cx, "cursor-position", "2 行、16 列");
    window.click(cx, "go-back");
    window.wait_label(cx, "cursor-position", "3 行、19 列");
}

#[gpui_kit::test]
fn why_there_is_nowhere_to_go_is_told(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let able = json!({"textDocumentSync": 2, "implementationProvider": true});
    let answers = json!({"textDocument/implementation": []});
    let (window, php) = opened(cx, &project, &data, &able, &answers);

    window.press(cx, &implementation_key());
    wait_notice(cx, window, "カーソルの位置の名前の実装が見つかりません");
    window.press(cx, "ctrl-shift-b");
    wait_notice(
        cx,
        window,
        "このファイルの言語サーバーは、型定義への移動に対応していません",
    );
    assert_eq!(logged(php.log(), "textDocument/typeDefinition").len(), 0);
}

#[gpui_kit::test]
fn restricted_mode_and_files_without_a_project_tell_why(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "Shape.php");
    window.press(cx, &implementation_key());
    wait_notice(cx, window, "制限モードでは言語サーバーを使えないので、");

    let files = Dir::empty();
    fs::write(files.path.join("a.php"), SHAPE).unwrap();
    let window = open_single(cx, &files, "a.php");
    window.press(cx, &implementation_key());
    wait_for(cx, "知らせ", |cx| {
        window.frame(cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            !window.notifications(cx).is_empty()
        })
    });
}

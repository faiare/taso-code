//! 設定で入にしたインレイヒント。

use std::fmt::Write as _;

use gpui_kit::{Pixels, TestAppContext};
use serde_json::{Value, json};

use super::go_to_places::{opened, set_cursor};
use super::settings::open_settings;
use super::tools::focused_editor;
use super::{Dir, Win, wait_for};
use crate::lsp::tests::logged;
use crate::settings::Settings;

const HINT: &str = "textDocument/inlayHint";
const ROWS: u64 = 1000;

/// 3 行目に `$a = f(1);` のある、長いファイル。
fn project() -> Dir {
    let mut text = String::from("<?php\n\n$a = f(1);\n");
    for row in 3..ROWS {
        writeln!(text, "$x{row} = {row};").unwrap();
    }
    Dir::with_files(&[("Shape.php", &text)])
}

fn able() -> Value {
    json!({"positionEncoding": "utf-16", "textDocumentSync": 2, "inlayHintProvider": {}})
}

/// 引数の前のヒントと、本文の外のヒント。
fn hints() -> Value {
    json!({HINT: [
        {"position": {"line": 2, "character": 7}, "label": "value:", "kind": 2, "paddingRight": true},
        {"position": {"line": 90000, "character": 7}, "label": "outside"}
    ]})
}

/// 3 行目の `;` の左の端。前にヒントが出ると、右へ動く。
fn semicolon(cx: &mut TestAppContext, window: Win) -> Option<Pixels> {
    window.frame(cx, |window, cx| {
        let editor = focused_editor(window, cx);
        let editor = editor.read(cx);
        let at = editor.text().to_string().find(';')?;
        Some(editor.range_to_bounds(&(at..at + 1))?.left())
    })
}

#[track_caller]
fn wait_semicolon(
    cx: &mut TestAppContext,
    window: Win,
    what: &str,
    moved: impl Fn(Pixels) -> bool,
) {
    wait_for(cx, what, |cx| semicolon(cx, window).is_some_and(&moved));
}

/// 尋ねた行の範囲。
fn asked_rows(log: &std::path::Path) -> Vec<(u64, u64)> {
    logged(log, HINT)
        .iter()
        .map(|request| {
            let range = &request["params"]["range"];
            let line = |end: &str| range[end]["line"].as_u64().unwrap();
            (line("start"), line("end"))
        })
        .collect()
}

#[gpui_kit::test]
fn hints_are_shown_near_the_visible_rows_while_the_setting_is_on(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let (window, php) = opened(cx, &project, &data, &able(), &hints());
    wait_for(cx, "サーバーの起動", |_| {
        !logged(php.log(), "textDocument/didOpen").is_empty()
    });
    // 既定では尋ねない。
    window.input(cx, " ");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(asked_rows(php.log()), []);
    let plain = semicolon(cx, window).unwrap();

    let settings = open_settings(cx, window);
    settings.click(cx, "inlay-hints");
    cx.update(|cx| assert!(Settings::shows_inlay_hints(cx)));
    wait_semicolon(cx, window, "ヒント", |left| left > plain);
    let rows = asked_rows(php.log());
    assert!(
        rows.iter().all(|(start, end)| *start == 0 && *end < 300),
        "{rows:?}"
    );

    // 尋ねていない所が見えたら、そこを尋ねる。
    set_cursor(cx, window, 990, 0);
    wait_for(cx, "終わりの行の問い合わせ", |_| {
        let last = asked_rows(php.log()).last().copied();
        last.is_some_and(|(start, end)| start > 700 && end == ROWS)
    });
    set_cursor(cx, window, 2, 0);
    wait_semicolon(cx, window, "戻った所のヒント", |left| left > plain);

    // 切ると、出ているものも消える。
    settings.click(cx, "inlay-hints");
    wait_semicolon(cx, window, "ヒントが消えるの", |left| left == plain);
}

#[gpui_kit::test]
fn hints_disappear_when_the_project_is_no_longer_trusted(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let (window, _php) = opened(cx, &project, &data, &able(), &hints());
    wait_for(cx, "エディタ", |cx| semicolon(cx, window).is_some());
    let plain = semicolon(cx, window).unwrap();
    cx.update(|cx| Settings::set_shows_inlay_hints(true, cx));
    wait_semicolon(cx, window, "ヒント", |left| left > plain);

    let tabs = crate::workbench::tests::editor_tabs(cx, window.0);
    cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.set_language_servers(None, cx)));
    wait_semicolon(cx, window, "ヒントが消えるの", |left| left == plain);
}

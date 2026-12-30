//! カーソルの位置と同じシンボルの強調。

use std::ops::Range;
use std::time::Duration;

use gpui_kit::TestAppContext;
use serde_json::{Value, json};

use super::go_to_places::{opened, set_cursor};
use super::tools::focused_editor;
use super::{Dir, Win, wait_for};
use crate::lsp::tests::logged;
use crate::windows::language_servers;
use crate::workbench::tests::editor_tabs;

const HIGHLIGHT: &str = "textDocument/documentHighlight";
/// `$a` が 2 つと、`$b`。
const TEXT: &str = "<?php\n\n$a = 1;\n/* 😀 */ echo $a;\n$b = 2;\n";

fn project() -> Dir {
    Dir::with_files(&[("Shape.php", TEXT)])
}

fn able() -> Value {
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "documentHighlightProvider": true
    })
}

fn both_uses() -> Value {
    json!({HIGHLIGHT: [
        {"range": {"start": {"line": 3, "character": 14}, "end": {"line": 3, "character": 16}}},
        {
            "range": {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 2}},
            "kind": 3
        }
    ]})
}

fn ranges(cx: &mut TestAppContext, window: Win) -> Vec<Range<usize>> {
    let tabs = editor_tabs(cx, window.0);
    let editor = window.frame(cx, focused_editor);
    cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.occurrence_ranges(&editor, cx)))
}

/// 強調しているところの文字。
fn marked(cx: &mut TestAppContext, window: Win) -> Vec<String> {
    let editor = window.frame(cx, focused_editor);
    let text = cx.read(|cx| editor.read(cx).text().to_string());
    ranges(cx, window)
        .into_iter()
        .map(|range| text[range].to_owned())
        .collect()
}

/// 落ち着くのを待つタイマーを進めて、答えを受け取れるだけ待つ。
fn settle(cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn uses_of_the_name_at_the_caret_are_marked_until_it_leaves_or_the_text_changes(
    cx: &mut TestAppContext,
) {
    let (project, data) = (project(), Dir::empty());
    let (window, php) = opened(cx, &project, &data, &able(), &both_uses());

    // 1 行目の下の空行では尋ねない。
    set_cursor(cx, window, 1, 0);
    settle(cx);
    let asked = logged(php.log(), HIGHLIGHT).len();

    set_cursor(cx, window, 2, 1);
    wait_for(cx, "強調", |cx| marked(cx, window) == ["$a", "$a"]);
    let requests = logged(php.log(), HIGHLIGHT);
    assert_eq!(requests.len(), asked + 1);
    assert_eq!(
        requests[asked]["params"]["position"],
        json!({"line": 2, "character": 1})
    );

    // 同じシンボルの上を動いても、尋ね直さない。
    set_cursor(cx, window, 3, 14);
    settle(cx);
    assert_eq!(marked(cx, window), ["$a", "$a"]);
    assert_eq!(logged(php.log(), HIGHLIGHT).len(), asked + 1);

    // 離れたら、答えを待たずに消す。
    set_cursor(cx, window, 1, 0);
    cx.run_until_parked();
    assert_eq!(ranges(cx, window), [] as [Range<usize>; 0]);

    set_cursor(cx, window, 2, 1);
    wait_for(cx, "強調", |cx| marked(cx, window) == ["$a", "$a"]);
    // 打っている間は出さず、落ち着いてから 1 度だけ尋ねる。
    let asked = logged(php.log(), HIGHLIGHT).len();
    window.input(cx, "xyz");
    cx.run_until_parked();
    assert_eq!(ranges(cx, window), [] as [Range<usize>; 0]);
    wait_for(cx, "編集した後の強調", |cx| {
        !ranges(cx, window).is_empty()
    });
    assert_eq!(logged(php.log(), HIGHLIGHT).len(), asked + 1);

    // 選択している間は出さない。
    window.press(cx, "shift-right");
    cx.run_until_parked();
    assert_eq!(ranges(cx, window), [] as [Range<usize>; 0]);
}

#[gpui_kit::test]
fn servers_that_cannot_find_them_are_not_asked_and_odd_answers_mark_nothing(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let (project, data) = (project(), Dir::empty());
    let unable = json!({"textDocumentSync": 2, "documentHighlightProvider": false});
    let (window, php) = opened(first, &project, &data, &unable, &both_uses());
    set_cursor(first, window, 2, 1);
    wait_for(first, "サーバーの起動", |_| {
        !logged(php.log(), "textDocument/didOpen").is_empty()
    });
    settle(first);
    assert_eq!(logged(php.log(), HIGHLIGHT).len(), 0);

    let data = Dir::empty();
    let answer = json!({HIGHLIGHT: null});
    let (window, php) = opened(second, &project, &data, &able(), &answer);
    set_cursor(second, window, 2, 1);
    wait_for(second, "問い合わせ", |cx| {
        settle(cx);
        !logged(php.log(), HIGHLIGHT).is_empty()
    });
    settle(second);
    assert_eq!(ranges(second, window), [] as [Range<usize>; 0]);
}

/// 落ち着くのを待っている処理は、言語サーバーを持ち続けない。アプリを終えると、待っている処理は
/// もう片付かないので、持っているとサーバーに終わるよう頼めない。
#[gpui_kit::test]
fn waiting_to_ask_does_not_keep_the_servers(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let mut able = able();
    able["semanticTokensProvider"] = json!({
        "legend": {"tokenTypes": ["variable"], "tokenModifiers": []},
        "full": true
    });
    let (window, _php) = opened(cx, &project, &data, &able, &json!({}));
    settle(cx);
    let servers = cx.update(|cx| language_servers(cx)[0].downgrade());

    // 編集すると名前の色を、カーソルを動かすと同じシンボルを、尋ね直すのを待つ。
    window.input(cx, "x");
    set_cursor(cx, window, 2, 1);
    cx.run_until_parked();
    // 待っている処理を進めずに、手放したかを見る。
    window.frame(cx, |window, _| window.remove_window());

    assert!(servers.upgrade().is_none());
}

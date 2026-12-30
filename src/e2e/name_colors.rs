//! 言語サーバーの知っている名前の種類で付ける色。

use std::path::Path;
use std::time::Duration;

use gpui_kit::TestAppContext;
use serde_json::{Value, json};

use super::go_to_places::{opened, set_cursor};
use super::tools::focused_editor;
use super::{Dir, Win, wait_for};
use crate::lsp::tests::logged;
use crate::workbench::tests::editor_tabs;

const RANGE: &str = "textDocument/semanticTokens/range";
const FULL: &str = "textDocument/semanticTokens/full";

/// 1 行目が `<?php`、2 行目からは `foo(BAR);` が続く、長いファイル。
fn project() -> Dir {
    let text = format!("<?php\n{}", "foo(BAR);\n".repeat(1000));
    Dir::with_files(&[("Shape.php", &text)])
}

fn able(ways: &Value) -> Value {
    let mut provider = json!({"legend": {
        "tokenTypes": ["keyword", "function", "enumMember"],
        "tokenModifiers": []
    }});
    let provider_fields = provider.as_object_mut().unwrap();
    provider_fields.extend(ways.as_object().unwrap().clone());
    json!({
        "positionEncoding": "utf-16",
        "textDocumentSync": 2,
        "semanticTokensProvider": provider
    })
}

/// 2 行目の `foo` と `BAR`、キーワードと答えた 3 行目、901 行目の `foo`。
fn tokens() -> Value {
    json!({"data": [
        1, 0, 3, 1, 0,
        0, 4, 3, 2, 0,
        1, 0, 3, 0, 0,
        898, 0, 3, 1, 0
    ]})
}

/// 色を付けた名前と、その行。
fn colored(cx: &mut TestAppContext, window: Win) -> Vec<(usize, String)> {
    let tabs = editor_tabs(cx, window.0);
    let editor = window.frame(cx, focused_editor);
    let text = cx.read(|cx| editor.read(cx).text().to_string());
    cx.update(|cx| tabs.update(cx, |tabs, cx| tabs.colored_names(&editor, cx)))
        .into_iter()
        .map(|range| {
            let row = text[..range.start].matches('\n').count();
            (row, text[range].to_owned())
        })
        .collect()
}

#[track_caller]
fn wait_colored(cx: &mut TestAppContext, window: Win, names: &[(usize, &str)]) {
    wait_for(cx, &format!("{names:?} の色"), |cx| {
        colored(cx, window)
            .iter()
            .map(|(row, name)| (*row, name.as_str()))
            .eq(names.iter().copied())
    });
}

fn count(log: &Path, method: &str) -> usize {
    logged(log, method).len()
}

#[gpui_kit::test]
fn names_near_the_visible_rows_are_colored_and_follow_edits(cx: &mut TestAppContext) {
    let (project, data) = (project(), Dir::empty());
    let able = able(&json!({"range": true, "full": true}));
    let (window, php) = opened(cx, &project, &data, &able, &json!({RANGE: tokens()}));
    wait_colored(cx, window, &[(1, "foo"), (1, "BAR")]);
    let asked = logged(php.log(), RANGE);
    let end = asked[0]["params"]["range"]["end"]["line"].as_u64().unwrap();
    assert!(end < 300, "{end}");
    assert_eq!(count(php.log(), FULL), 0);

    // 答えが届くまで、編集に合わせて動く。打っている間は尋ねない。
    let before = count(php.log(), RANGE);
    set_cursor(cx, window, 0, 5);
    window.press(cx, "enter");
    window.input(cx, "x");
    cx.run_until_parked();
    assert_eq!(colored(cx, window)[0], (2, "foo".to_owned()));
    wait_for(cx, "編集した後の問い合わせ", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        count(php.log(), RANGE) == before + 1
    });

    // 尋ねていない所が見えたら、そこを尋ねる。
    set_cursor(cx, window, 900, 0);
    wait_colored(cx, window, &[(900, "foo")]);
}

#[gpui_kit::test]
fn servers_that_only_answer_for_whole_files_are_asked_so(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let (project, data) = (project(), Dir::empty());
    let whole = able(&json!({"full": {"delta": true}}));
    let (window, php) = opened(first, &project, &data, &whole, &json!({FULL: tokens()}));
    wait_colored(first, window, &[(1, "foo"), (1, "BAR")]);
    assert_eq!(count(php.log(), RANGE), 0);

    // 答えられないと宣言していれば、尋ねない。
    let data = Dir::empty();
    let unable = able(&json!({}));
    let (window, php) = opened(second, &project, &data, &unable, &json!({FULL: tokens()}));
    wait_for(second, "サーバーの起動", |_| {
        count(php.log(), "textDocument/didOpen") > 0
    });
    second.executor().advance_clock(Duration::from_secs(2));
    second.run_until_parked();
    assert_eq!(colored(second, window), []);
    assert_eq!(count(php.log(), RANGE) + count(php.log(), FULL), 0);
}

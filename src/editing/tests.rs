//! 編集操作のテスト。テキストの `|` はカーソル（2 つあれば選択の両端）を表す。
//! カーソルが複数のテストでは、`|` の 1 つずつがカーソル、`«` と `»` が選択の両端。

use std::ops::Range;

use super::TextChange;

mod change;
mod comments;
mod cursors;
mod line_break;
mod lines;
mod reformat;
mod selection;
mod statement;

/// `|` の付いたテキストを、テキストと選択範囲（1 つだけ）にする。
fn parse(marked: &str) -> (String, [Range<usize>; 1]) {
    let marks: Vec<usize> = marked.match_indices('|').map(|(ix, _)| ix).collect();
    let selection = match marks[..] {
        [cursor] => cursor..cursor,
        [start, end] => start..end - 1,
        _ => panic!("`|` は 1 つか 2 つ: {marked:?}"),
    };
    (marked.replace('|', ""), [selection])
}

/// `change` を当てた後のテキスト。
fn edited(text: &str, change: &TextChange) -> String {
    for pair in change.edits.windows(2) {
        assert!(
            pair[0].range.end <= pair[1].range.start,
            "置き換えが重なっている: {change:?}"
        );
    }
    let mut new = text.to_owned();
    for edit in change.edits.iter().rev() {
        new.replace_range(edit.range.clone(), &edit.text);
    }
    new
}

/// `change` を当てた後のテキストを、1 つだけの選択を `|` で表して返す。
fn apply(text: &str, change: &TextChange) -> String {
    let mut new = edited(text, change);
    let [Range { start, end }] = change.selections[..] else {
        panic!("選択は 1 つのはず: {change:?}");
    };
    assert!(start <= end, "選択の向きが逆: {change:?}");
    if start != end {
        new.insert(end, '|');
    }
    new.insert(start, '|');
    new
}

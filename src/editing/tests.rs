//! 編集操作のテスト。テキストの `|` はカーソル（2 つあれば選択の両端）を表す。

use std::ops::Range;

use super::TextChange;

mod change;
mod comments;
mod lines;
mod statement;

/// `|` の付いたテキストを、テキストと選択範囲にする。
fn parse(marked: &str) -> (String, Range<usize>) {
    let marks: Vec<usize> = marked.match_indices('|').map(|(ix, _)| ix).collect();
    let selection = match marks[..] {
        [cursor] => cursor..cursor,
        [start, end] => start..end - 1,
        _ => panic!("`|` は 1 つか 2 つ: {marked:?}"),
    };
    (marked.replace('|', ""), selection)
}

/// `change` を当てた後のテキストを、選択を `|` で表して返す。
fn apply(text: &str, change: &TextChange) -> String {
    let mut new = text.to_owned();
    new.replace_range(change.range.clone(), &change.text);
    let Range { start, end } = change.selection;
    assert!(start <= end, "選択の向きが逆: {change:?}");
    if start != end {
        new.insert(end, '|');
    }
    new.insert(start, '|');
    new
}

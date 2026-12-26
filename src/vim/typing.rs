//! 挿入モードで打つ文字を、画面の外から、すべてのカーソルに入れる。

use super::text::prev_char;
use super::{Outcome, View, cursors};
use crate::editing::{Edit, TextChange};

/// カーソルごとに、前の `erased` 文字を消し、`text` を入れる。`tail` は、カーソルの後ろに残す文字。
pub fn type_text(view: &View, erased: usize, text: &str, tail: &str) -> Outcome {
    let mut cursors: Vec<(usize, usize)> = view
        .selections
        .iter()
        .map(cursors::cursor_of)
        .enumerate()
        .collect();
    cursors.sort_unstable_by_key(|(_, at)| *at);
    let mut selections = vec![0..0; cursors.len()];
    let mut edits = Vec::with_capacity(cursors.len());
    let (mut added, mut removed, mut last) = (0, 0, 0);
    for (ix, at) in cursors {
        let start = (0..erased).fold(at, |at, _| prev_char(view.text, at));
        let start = start.max(last);
        last = at;
        let cursor = start + added - removed + text.len();
        selections[ix] = cursor..cursor;
        added += text.len() + tail.len();
        removed += at - start;
        edits.push(Edit {
            range: start..at,
            text: format!("{text}{tail}"),
        });
    }
    Outcome::Change(TextChange { edits, selections })
}

/// どのカーソルの前にも `text` があるか。
pub fn is_typed(view: &View, text: &str) -> bool {
    let mut cursors = view.selections.iter().map(cursors::cursor_of);
    cursors.all(|at| view.text[..at].ends_with(text))
}

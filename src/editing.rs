//! エディタの編集操作（行の複製や移動・コメント・ステートメント補完）の、画面に依存しない部分。
//!
//! どれもテキストと選択範囲（バイト）から [`TextChange`] を作るだけで、エディタに反映するのは
//! `editor_tabs/commands.rs`。

pub mod comments;
pub mod lines;
mod scanner;
pub mod statement;
#[cfg(test)]
mod tests;

use std::ops::Range;

/// テキストの 1 か所の置き換えと、その後の選択範囲。位置はバイトで数える。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextChange {
    pub range: Range<usize>,
    pub text: String,
    /// 置き換えた後のテキストでの選択範囲。空ならカーソルの位置。
    pub selection: Range<usize>,
}

fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |ix| ix + 1)
}

/// `offset` のある行の終わり（改行の手前）。
fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |ix| offset + ix)
}

/// `selection` のかかる行の範囲（最後の改行は含めない）。行の先頭で終わる選択は、その行を含めない。
fn covered_lines(text: &str, selection: &Range<usize>) -> Range<usize> {
    let ends_at_line_start = !selection.is_empty() && text[..selection.end].ends_with('\n');
    let last = selection.end - usize::from(ends_at_line_start);
    line_start(text, selection.start)..line_end(text, last.max(selection.start))
}

/// 行の先頭の空白。
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

impl TextChange {
    /// `old` を `new` にする、変わる部分だけの置き換え。同じなら `None`。
    ///
    /// カーソルは、変わらない部分にあればその文字に付いていき、変わる部分にあれば、そこまでの
    /// 空白でない文字の数が同じところに置く（整形で変わるのは、ほとんどが空白なので）。
    pub fn between(old: &str, new: &str, cursor: usize) -> Option<Self> {
        if old == new {
            return None;
        }
        let same = |pair: &((usize, char), (usize, char))| pair.0.1 == pair.1.1;
        let start: usize = old
            .char_indices()
            .zip(new.char_indices())
            .take_while(same)
            .map(|((_, ch), _)| ch.len_utf8())
            .sum();
        let tail: usize = old[start..]
            .chars()
            .rev()
            .zip(new[start..].chars().rev())
            .take_while(|(old, new)| old == new)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        let range = start..old.len() - tail;
        let text = &new[start..new.len() - tail];
        let cursor = if cursor <= range.start {
            cursor
        } else if cursor >= range.end {
            cursor - range.end + start + text.len()
        } else {
            let is_solid = |ch: &char| !ch.is_whitespace();
            let solid = old[start..cursor].chars().filter(is_solid).count();
            start
                + solid.checked_sub(1).map_or(0, |last| {
                    text.char_indices()
                        .filter(|(_, ch)| is_solid(ch))
                        .nth(last)
                        .map_or(text.len(), |(ix, ch)| ix + ch.len_utf8())
                })
        };
        Some(Self {
            range,
            text: text.to_owned(),
            selection: cursor..cursor,
        })
    }
}

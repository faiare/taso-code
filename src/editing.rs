//! エディタの編集操作（行の複製や移動・コメント・ステートメント補完）の、画面に依存しない部分。
//!
//! どれもテキストとすべてのカーソルの選択範囲（バイト）から [`TextChange`]（選択範囲の拡張では、
//! 新しい選択範囲）を作るだけで、エディタに反映するのは `editor_tabs/commands.rs`。

pub mod comments;
pub mod lines;
mod scanner;
pub mod selection;
pub mod statement;
#[cfg(test)]
mod tests;

use std::ops::Range;

/// テキストの 1 か所の置き換え。位置はバイトで数える。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// 置き換える前のテキストでの範囲。
    pub range: Range<usize>,
    pub text: String,
}

/// 1 度に行う置き換えと、その後の選択範囲。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextChange {
    /// 前から順に並び、重ならない。
    pub edits: Vec<Edit>,
    /// すべて置き換えた後のテキストでの選択範囲。空ならカーソルの位置。元の選択と同じ順に並び、
    /// 同じ所に重なることがある。
    pub selections: Vec<Range<usize>>,
}

/// 1 か所の置き換えと、それに付いていく選択範囲。
struct Piece {
    edit: Edit,
    /// 元の選択の番号と、この置き換えだけをした後のテキストでの選択範囲。
    selections: Vec<(usize, Range<usize>)>,
}

/// 1 度に扱う範囲と、それを対象にした選択の番号。
struct Block {
    range: Range<usize>,
    members: Vec<usize>,
}

/// 選択ごとの範囲（番号との組）を前から並べ、`joins` を満たす隣どうしを 1 つにまとめる。
/// 複数のカーソルが同じ所を対象にしても、操作を 1 度だけ行うため。
fn merge(
    ranges: impl IntoIterator<Item = (usize, Range<usize>)>,
    joins: impl Fn(&Block, &Block) -> bool,
) -> Vec<Block> {
    let mut ranges: Vec<_> = ranges.into_iter().collect();
    ranges.sort_by_key(|(_, range)| range.start);
    let mut blocks: Vec<Block> = Vec::with_capacity(ranges.len());
    for (ix, range) in ranges {
        let next = Block {
            range,
            members: vec![ix],
        };
        match blocks.last_mut() {
            Some(last) if joins(last, &next) => {
                last.range.end = last.range.end.max(next.range.end);
                last.members.push(ix);
            }
            _ => blocks.push(next),
        }
    }
    blocks
}

/// 選択のかかる行を、重なるものと隣り合うものをまとめて返す。
fn line_blocks(text: &str, selections: &[Range<usize>]) -> Vec<Block> {
    let lines = selections
        .iter()
        .map(|selection| covered_lines(text, selection));
    merge(lines.enumerate(), |last, next| {
        next.range.start <= last.range.end + 1
    })
}

/// カーソルのある行を、同じ行をまとめて返す。
fn cursor_lines(text: &str, cursors: &[usize]) -> Vec<Block> {
    let lines = cursors
        .iter()
        .map(|cursor| line_start(text, *cursor)..line_end(text, *cursor));
    merge(lines.enumerate(), |last, next| last.range == next.range)
}

/// 重なる範囲か。端が触れるだけなら違う。
fn overlaps(last: &Block, next: &Block) -> bool {
    next.range.start < last.range.end
}

/// `text` の先頭から `chars` 文字の位置。足りなければ終わり。
fn char_offset(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(ix, _)| ix)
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

/// 置き換える前の位置 `offset` が、`pieces` をすべて行った後にどこになるか。
fn moved(pieces: &[Piece], offset: usize) -> usize {
    let (mut added, mut removed) = (0, 0);
    for Piece { edit, .. } in pieces {
        if edit.range.end > offset {
            // 置き換わる部分の中なら、その先頭に寄せる。
            return offset.min(edit.range.start) + added - removed;
        }
        added += edit.text.len();
        removed += edit.range.len();
    }
    offset + added - removed
}

/// 行の先頭の空白。
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

impl TextChange {
    /// 別々に求めた置き換えを 1 つにまとめる。`selections` は元の選択で、どの置き換えにも
    /// 付いていかないものは、元の文字の所に残す。置き換えがなければ `None`。
    fn from_pieces(selections: &[Range<usize>], mut pieces: Vec<Piece>) -> Option<Self> {
        if pieces.is_empty() {
            return None;
        }
        pieces.sort_by_key(|piece| (piece.edit.range.start, piece.edit.range.end));
        let mut after: Vec<Range<usize>> = selections
            .iter()
            .map(|selection| moved(&pieces, selection.start)..moved(&pieces, selection.end))
            .collect();
        let (mut added, mut removed) = (0, 0);
        for piece in &pieces {
            for (ix, selection) in &piece.selections {
                after[*ix] = selection.start + added - removed..selection.end + added - removed;
            }
            added += piece.edit.text.len();
            removed += piece.edit.range.len();
        }
        Some(Self {
            edits: pieces.into_iter().map(|piece| piece.edit).collect(),
            selections: after,
        })
    }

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
        let selection = cursor..cursor;
        Some(Self {
            edits: vec![Edit {
                range,
                text: text.to_owned(),
            }],
            selections: vec![selection],
        })
    }
}

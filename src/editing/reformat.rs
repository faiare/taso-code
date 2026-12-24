//! 選択範囲だけの整形の、画面に依存しない部分。
//!
//! 整形そのものはフォーマッタか言語サーバーが行う。ここでは、整形する範囲を選択から決め、結果が
//! 選択から離れた所を変えていないかを確かめ、選択を整形の後の同じ所に付いていかせる。

use std::ops::Range;

use similar::{Algorithm, DiffOp, capture_diff_slices};

use super::scanner::Family;
use super::selection::bracket_pairs;
use super::{Edit, TextChange, covered_lines, indent_of, line_end, line_start, merge};

/// 整形する範囲。選択から両端の空白を除き、同じ行にかかるものをまとめて、前から順に並べる。
/// カーソルだけのものと、空白だけの選択は含めない。
pub fn targets(text: &str, selections: &[Range<usize>]) -> Vec<Range<usize>> {
    let trimmed = selections.iter().filter_map(|selection| {
        let selected = &text[selection.clone()];
        let start = selection.start + (selected.len() - selected.trim_start().len());
        let end = selection.start + selected.trim_end().len();
        (start < end).then_some(start..end)
    });
    merge(trimmed.enumerate(), |last, next| {
        next.range.start <= line_end(text, last.range.end)
    })
    .into_iter()
    .map(|block| block.range)
    .collect()
}

/// `range` のかかる行の全体（最後の改行も含む）。
pub fn whole_lines(text: &str, range: &Range<usize>) -> Range<usize> {
    let lines = covered_lines(text, range);
    lines.start..next_line(text, lines.end)
}

/// `offset` のある行の、次の行の始まり。
fn next_line(text: &str, offset: usize) -> usize {
    (line_end(text, offset) + 1).min(text.len())
}

/// `old` を `new` にする、行ごとの置き換え。
fn line_edits(old: &str, new: &str) -> Vec<Edit> {
    let lines = |text: &'_ str| -> Vec<Range<usize>> {
        let mut at = 0;
        text.split_inclusive('\n')
            .map(|line| {
                at += line.len();
                at - line.len()..at
            })
            .collect()
    };
    let (old_lines, new_lines) = (lines(old), lines(new));
    let contents = |text, lines: &[Range<usize>]| -> Vec<_> {
        lines.iter().map(|line| slice(text, line)).collect()
    };
    let bytes = |text: &str, lines: &[Range<usize>], range: Range<usize>| {
        let at = |ix: usize| lines.get(ix).map_or(text.len(), |line| line.start);
        at(range.start)..at(range.end)
    };
    capture_diff_slices(
        Algorithm::Myers,
        &contents(old, &old_lines),
        &contents(new, &new_lines),
    )
    .into_iter()
    .filter(|op| !matches!(op, DiffOp::Equal { .. }))
    .map(|op| Edit {
        range: bytes(old, &old_lines, op.old_range()),
        text: new[bytes(new, &new_lines, op.new_range())].to_owned(),
    })
    .collect()
}

fn slice<'a>(text: &'a str, range: &Range<usize>) -> &'a str {
    &text[range.clone()]
}

/// `old` を `new` に整形した結果が、`targets` から離れた所を変えていないか。
///
/// フォーマッタは範囲を行や文の単位に広げるので、[`surroundings`] の中の変更は認める。
pub fn stays_near(old: &str, new: &str, targets: &[Range<usize>], language: &'static str) -> bool {
    let edits = line_edits(old, new);
    if edits.is_empty() {
        return true;
    }
    let pairs = bracket_pairs(old, language);
    let near: Vec<_> = targets
        .iter()
        .map(|target| surroundings(old, target, &pairs, language))
        .collect();
    edits.iter().all(|edit| {
        near.iter()
            .any(|near| near.start <= edit.range.start && edit.range.end <= near.end)
    })
}

/// `target` を整形するときに、一緒に変わってよい範囲。
///
/// かかる行と、そこで開くか閉じる括弧の全体（括弧のない言語では、下に続く字下げの深い行）に、
/// 空行を挟まずに続く行と、その前後の空行を加える。
fn surroundings(
    text: &str,
    target: &Range<usize>,
    pairs: &[Range<usize>],
    language: &str,
) -> Range<usize> {
    let mut near = whole_lines(text, target);
    loop {
        let before = near.clone();
        for pair in pairs {
            if near.contains(&pair.start) || near.contains(&(pair.end - 1)) {
                near.start = near.start.min(line_start(text, pair.start));
                near.end = near.end.max(next_line(text, pair.end - 1));
            }
        }
        if near == before {
            break;
        }
    }
    let is_blank = |line: &str| line.trim().is_empty();
    if Family::of(language).is_none() {
        let header = indent_of(&text[line_start(text, target.end)..]).len();
        let below = &text[near.end..];
        let deeper = lines_while(below, |line| {
            is_blank(line) || indent_of(line).len() > header
        });
        // 後ろの空行の先は、別の文。
        let block = below[..deeper].trim_end().len();
        if block > 0 {
            near.end = next_line(text, near.end + block);
        }
    }
    for blank in [false, true] {
        near.end += lines_while(&text[near.end..], |line| is_blank(line) == blank);
        let above = text[..near.start].split_inclusive('\n').rev();
        near.start -= above
            .take_while(|line| is_blank(line) == blank)
            .map(str::len)
            .sum::<usize>();
    }
    near
}

/// `text` の先頭から `matches` を満たす行が続く長さ。
fn lines_while(text: &str, matches: impl Fn(&str) -> bool) -> usize {
    text.split_inclusive('\n')
        .take_while(|line| matches(line))
        .map(str::len)
        .sum()
}

/// `old` を `new` に整形した後の、`selections` の範囲。同じ順に並べて返す。
pub fn follow(old: &str, new: &str, selections: &[Range<usize>]) -> Vec<Range<usize>> {
    let edits: Vec<Edit> = line_edits(old, new)
        .into_iter()
        // 変わらない文字を除くほど、選択の端が正しい文字に付いていく。
        .filter_map(|edit| {
            let inner = Edit::between(&old[edit.range.clone()], &edit.text)?;
            Some(Edit {
                range: edit.range.start + inner.range.start..edit.range.start + inner.range.end,
                text: inner.text,
            })
        })
        .collect();
    selections
        .iter()
        .map(|selection| {
            let end = follow_offset(old, &edits, selection.end, Side::End);
            if selection.is_empty() {
                return end..end;
            }
            let start = follow_offset(old, &edits, selection.start, Side::Start);
            start..end.max(start)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Start,
    End,
}

/// `edits` をすべて行った後の、`offset` の位置。変わる部分の中なら、空白でない文字の数で決める。
/// 選択の始まりは次の文字に、終わりは前の文字に付ける。行の先頭にあれば、行の先頭に保つ。
fn follow_offset(old: &str, edits: &[Edit], offset: usize, side: Side) -> usize {
    let (mut added, mut removed) = (0, 0);
    for Edit { range, text } in edits {
        // 境目への挿入では、終わりとカーソルは前に残る。始まりは、行が足されたときだけ後ろに移る。
        let is_after = match side {
            Side::Start if range.is_empty() && range.start == offset => !text.ends_with('\n'),
            _ => range.start >= offset,
        };
        if is_after {
            break;
        }
        if range.end > offset {
            let at_line_start = old[..offset].ends_with('\n');
            let solids = solid_count(&old[range.start..offset]);
            let inside = match side {
                Side::Start => {
                    let next = solid(text, solids).map_or(text.len(), |(ix, _)| ix);
                    let line = line_start(text, next);
                    if at_line_start && text[line..next].trim().is_empty() {
                        line
                    } else {
                        next
                    }
                }
                Side::End => {
                    let last = after_solids(text, solids);
                    let line = next_line(text, last);
                    if at_line_start && text[last..line].trim().is_empty() {
                        line
                    } else {
                        last
                    }
                }
            };
            return range.start + added - removed + inside;
        }
        added += text.len();
        removed += range.len();
    }
    offset + added - removed
}

fn solid_count(text: &str) -> usize {
    text.chars().filter(|ch| !ch.is_whitespace()).count()
}

/// `text` の中の、`count` 個の文字の後にある、空白でない文字。
fn solid(text: &str, count: usize) -> Option<(usize, char)> {
    text.char_indices()
        .filter(|(_, ch)| !ch.is_whitespace())
        .nth(count)
}

/// `text` の、空白でない文字 `count` 個の直後の位置。足りなければ終わり。
fn after_solids(text: &str, count: usize) -> usize {
    count.checked_sub(1).map_or(0, |last| {
        solid(text, last).map_or(text.len(), |(ix, ch)| ix + ch.len_utf8())
    })
}

impl Edit {
    /// `old` を `new` にする、変わる部分だけの置き換え。同じなら `None`。
    fn between(old: &str, new: &str) -> Option<Self> {
        if old == new {
            return None;
        }
        let start: usize = old
            .chars()
            .zip(new.chars())
            .take_while(|(old, new)| old == new)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        let tail: usize = old[start..]
            .chars()
            .rev()
            .zip(new[start..].chars().rev())
            .take_while(|(old, new)| old == new)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        Some(Self {
            range: start..old.len() - tail,
            text: new[start..new.len() - tail].to_owned(),
        })
    }
}

impl TextChange {
    /// ファイル全体の整形の結果 `new` にする置き換え。同じなら `None`。
    ///
    /// カーソルは、変わらない部分にあればその文字に付いていき、変わる部分にあれば、そこまでの
    /// 空白でない文字の数が同じところに置く（整形で変わるのは、ほとんどが空白なので）。
    pub fn between(old: &str, new: &str, cursor: usize) -> Option<Self> {
        let edit = Edit::between(old, new)?;
        let cursor = follow_offset(old, std::slice::from_ref(&edit), cursor, Side::End);
        let selection = cursor..cursor;
        Some(Self {
            edits: vec![edit],
            selections: vec![selection],
        })
    }

    /// 選択範囲の整形の結果 `new` にする置き換え。選択はすべて保つ。同じなら `None`。
    pub fn keeping_selections(old: &str, new: &str, selections: &[Range<usize>]) -> Option<Self> {
        Some(Self {
            edits: vec![Edit::between(old, new)?],
            selections: follow(old, new, selections),
        })
    }
}

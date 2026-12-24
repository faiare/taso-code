//! コメントにする・戻す。

use std::ops::Range;

use super::{
    Edit, Piece, TextChange, char_offset, covered_lines, indent_of, line_end, line_start, merge,
    overlaps,
};
use crate::languages::comments::CommentSyntax;

/// 行をコメントにする書き方。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// 行の先頭に付ける印。
    Mark(&'static str),
    /// 行のコメントがない言語で、行ごとに囲む印。
    Wrap(&'static str, &'static str),
}

impl Style {
    fn of(syntax: CommentSyntax) -> Option<Self> {
        let wrap = || syntax.block.map(|(open, close)| Self::Wrap(open, close));
        syntax.line.map(Self::Mark).or_else(wrap)
    }

    fn is_commented(self, line: &str) -> bool {
        match self {
            Self::Mark(mark) => line.trim_start().starts_with(mark),
            Self::Wrap(open, close) => unwrapped(line.trim(), open, close).is_some(),
        }
    }

    /// 中身の後ろに付ける印。
    fn close(self) -> Option<&'static str> {
        match self {
            Self::Mark(_) => None,
            Self::Wrap(_, close) => Some(close),
        }
    }
}

/// まとめて付け外しする、続いた行。
struct CommentBlock<'a> {
    range: Range<usize>,
    style: Style,
    /// 行ごとの、書き換える前と後。
    lines: Vec<(&'a str, String)>,
}

impl CommentBlock<'_> {
    fn new_text(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|(_, new)| new.as_str()).collect();
        lines.join("\n")
    }

    fn new_len(&self) -> usize {
        // 行の間の改行を足す。
        self.lines.iter().map(|(_, new)| new.len()).sum::<usize>() + self.lines.len() - 1
    }
}

/// 選択のかかる行をコメントにする。すべての選択の行がコメントなら戻す。コメントを書けない言語なら
/// `None`。`syntax_at` は、位置ごとのコメントの書き方。
///
/// 選択がなければ、続けて押せるようカーソルを次の行に移す。
pub fn toggle_lines(
    text: &str,
    selections: &[Range<usize>],
    syntax_at: impl Fn(usize) -> CommentSyntax,
) -> Option<TextChange> {
    let covered: Vec<Range<usize>> = selections
        .iter()
        .map(|selection| covered_lines(text, selection))
        .collect();
    let styles: Vec<Option<Style>> = selections
        .iter()
        .map(|selection| Style::of(syntax_at(selection.start)))
        .collect();
    let blocks = toggled_blocks(text, &covered, &styles);
    let edits: Vec<Edit> = blocks
        .iter()
        .filter(|block| block.lines.iter().any(|(old, new)| old != new))
        .map(|block| Edit {
            range: block.range.clone(),
            text: block.new_text(),
        })
        .collect();
    if edits.is_empty() {
        return None;
    }
    let after = selections.iter().enumerate().map(|(ix, selection)| {
        let lines = &covered[ix];
        if styles[ix].is_some() && selection.is_empty() {
            let cursor = if lines.end < text.len() {
                // 次の行の同じ列。
                let next = lines.end + 1;
                let column = text[lines.start..selection.start].chars().count();
                next + char_offset(&text[next..line_end(text, next)], column)
            } else {
                selection.start
            };
            let cursor = position_after(&blocks, cursor);
            return cursor..cursor;
        }
        // 同じ行にほかの選択があるときは、行の全体に広げると 1 つになってしまう。
        let is_shared = covered.iter().enumerate().any(|(other, range)| {
            other != ix && range.start <= lines.end && lines.start <= range.end
        });
        if styles[ix].is_none() || is_shared {
            let start = position_after(&blocks, selection.start);
            return start..position_after(&blocks, selection.end).max(start);
        }
        line_start_after(&blocks, lines.start)..position_after(&blocks, lines.end)
    });
    Some(TextChange {
        selections: after.collect(),
        edits,
    })
}

/// 選択のかかる行（`covered`）を続いた塊にまとめ、付け外しした後の行を求める。
fn toggled_blocks<'a>(
    text: &'a str,
    covered: &[Range<usize>],
    styles: &[Option<Style>],
) -> Vec<CommentBlock<'a>> {
    let targets = covered.iter().cloned().enumerate();
    let blocks = merge(
        targets.filter(|(ix, _)| styles[*ix].is_some()),
        |last, next| {
            // 隣り合う行は、書き方が同じときだけまとめる（`<script>` の内と外など）。
            next.range.start <= last.range.end
                || (next.range.start == last.range.end + 1
                    && styles[last.members[0]] == styles[next.members[0]])
        },
    );
    let blocks: Vec<(Range<usize>, Style, Vec<&str>)> = blocks
        .into_iter()
        .filter_map(|block| {
            let lines = text[block.range.clone()].split('\n').collect();
            Some((block.range, styles[block.members[0]]?, lines))
        })
        .collect();
    let content = || {
        blocks
            .iter()
            .flat_map(|(_, style, lines)| lines.iter().map(|line| (*style, *line)))
            .filter(|(_, line)| !is_blank(line))
    };
    let blank = content().next().is_none();
    let commented = !blank && content().all(|(style, line)| style.is_commented(line));
    blocks
        .into_iter()
        .map(|(range, style, lines)| {
            let new = match style {
                Style::Mark(mark) => toggle_marks(&lines, mark, commented, blank),
                Style::Wrap(open, close) => toggle_wraps(&lines, open, close, commented),
            };
            CommentBlock {
                range,
                style,
                lines: lines.into_iter().zip(new).collect(),
            }
        })
        .collect()
}

/// 書き換える前の位置 `offset` が、`blocks` を書き換えた後にどこになるか。
fn position_after(blocks: &[CommentBlock], offset: usize) -> usize {
    let (start, inside) = line_after(blocks, offset);
    let Some((old, new, column, close)) = inside else {
        return start;
    };
    start
        + if old == new {
            column
        } else {
            shifted_column(old, new, column, close)
        }
}

/// 行の先頭 `offset` が、`blocks` を書き換えた後にどこになるか。足した印の手前にする。
fn line_start_after(blocks: &[CommentBlock], offset: usize) -> usize {
    line_after(blocks, offset).0
}

/// 書き換える行の中の位置について、書き換える前と後の行・行の中の位置・後ろに付ける印。
type InLine<'a> = (&'a str, &'a str, usize, Option<&'static str>);

/// `offset` が書き換える行の中なら、書き換えた後の行の先頭と、その行での位置。
/// 外なら、書き換えた後の位置だけ。
fn line_after<'a>(blocks: &'a [CommentBlock], offset: usize) -> (usize, Option<InLine<'a>>) {
    let (mut added, mut removed) = (0, 0);
    for block in blocks {
        if offset < block.range.start {
            break;
        }
        let mut old_start = block.range.start;
        let mut new_start = old_start + added - removed;
        for (old, new) in &block.lines {
            if offset <= old_start + old.len() {
                let inside = (*old, new.as_str(), offset - old_start, block.style.close());
                return (new_start, Some(inside));
            }
            old_start += old.len() + 1;
            new_start += new.len() + 1;
        }
        added += block.new_len();
        removed += block.range.len();
    }
    (offset + added - removed, None)
}

/// 行の中の位置 `column` が、書き換えた後にどこになるか。字下げの中と行の終わりならそのまま、
/// ほかは中身の終わりからの長さを保つ。`close` は、中身の後ろに足すか外した印。
fn shifted_column(old: &str, new: &str, column: usize, close: Option<&str>) -> usize {
    if column < indent_of(old).len() {
        return column;
    }
    if column == old.len() {
        return new.len();
    }
    let from_end = content_end(old, close).saturating_sub(column);
    let column = content_end(new, close).saturating_sub(from_end);
    new.floor_char_boundary(column)
}

/// `line` の、終わりの印 `close` を除いた中身の終わり。
fn content_end(line: &str, close: Option<&str>) -> usize {
    let Some(close) = close else {
        return line.len();
    };
    let line = line.trim_end();
    line.strip_suffix(close).map_or(line.len(), |inner| {
        inner.strip_suffix(' ').unwrap_or(inner).len()
    })
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// 行のコメントを付けるか、`commented` なら外す。空の行は、対象がすべて空（`blank`）のときだけ
/// コメントにする。
fn toggle_marks(lines: &[&str], mark: &str, commented: bool, blank: bool) -> Vec<String> {
    // 印は、いちばん浅い行の字下げに揃える。
    let depth = lines
        .iter()
        .filter(|line| blank || !is_blank(line))
        .map(|line| indent_of(line).len())
        .min()
        .unwrap_or_default();
    lines
        .iter()
        .map(|line| {
            if commented {
                let indent = indent_of(line);
                let rest = &line[indent.len()..];
                let rest = rest.strip_prefix(mark).unwrap_or(rest);
                format!("{indent}{}", rest.strip_prefix(' ').unwrap_or(rest))
            } else if is_blank(line) && !blank {
                (*line).to_owned()
            } else {
                format!("{}{mark} {}", &line[..depth], &line[depth..])
            }
        })
        .collect()
}

/// 行のコメントがない言語では、行ごとに範囲のコメントで囲む。`commented` なら外す。
fn toggle_wraps(lines: &[&str], open: &str, close: &str, commented: bool) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let indent = indent_of(line);
            let content = line.trim();
            if content.is_empty() {
                return (*line).to_owned();
            }
            match unwrapped(content, open, close) {
                Some(inner) if commented => format!("{indent}{inner}"),
                // 中に終わりの印があると、そこでコメントが終わってしまう。
                _ if content.contains(close) => (*line).to_owned(),
                _ => format!("{indent}{open} {content} {close}"),
            }
        })
        .collect()
}

/// `text` 全体が 1 つの範囲のコメントなら、その中身。
fn unwrapped<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let inner = text.strip_prefix(open)?.strip_suffix(close)?;
    if inner.contains(close) {
        return None;
    }
    let inner = inner.strip_prefix(' ').unwrap_or(inner);
    Some(inner.strip_suffix(' ').unwrap_or(inner))
}

/// 選択範囲（なければカーソルの行の中身）を、範囲のコメントで囲む。囲んであれば戻す。
/// 重なる範囲は、まとめて 1 度だけ囲む。範囲のコメントがない言語か、囲めるものがなければ `None`。
pub fn toggle_block(
    text: &str,
    selections: &[Range<usize>],
    syntax_at: impl Fn(usize) -> CommentSyntax,
) -> Option<TextChange> {
    let targets = selections.iter().map(|selection| {
        if !selection.is_empty() {
            return selection.clone();
        }
        let start = line_start(text, selection.start);
        let line = &text[start..line_end(text, start)];
        let start = start + (line.len() - line.trim_start().len());
        start..start + line.trim().len()
    });
    let blocks = merge(
        targets.enumerate().filter(|(_, range)| !range.is_empty()),
        overlaps,
    );
    let pieces = blocks
        .into_iter()
        .filter_map(|block| {
            let (open, close) = syntax_at(selections[block.members[0]].start).block?;
            let range = block.range;
            let old = &text[range.clone()];
            let new = if let Some(inner) = unwrapped(old, open, close) {
                inner.to_owned()
            } else if old.contains(close) {
                return None;
            } else {
                format!("{open} {old} {close}")
            };
            let at = |offset: usize| {
                let column = offset.clamp(range.start, range.end) - range.start;
                range.start + shifted_column(old, &new, column, Some(close))
            };
            let after = block.members.into_iter().map(|ix| {
                let selection = &selections[ix];
                if *selection == range {
                    return (ix, range.start..range.start + new.len());
                }
                let start = at(selection.start);
                let mut end = at(selection.end);
                if !selection.is_empty() {
                    // 範囲の一部だけの選択には、終わりの印を含めない。
                    end = end.min(range.start + content_end(&new, Some(close)));
                }
                (ix, start..end.max(start))
            });
            Some(Piece {
                selections: after.collect(),
                edit: Edit { range, text: new },
            })
        })
        .collect();
    TextChange::from_pieces(selections, pieces)
}

//! コメントにする・戻す。

use std::ops::Range;

use super::{TextChange, covered_lines, indent_of, line_end, line_start};
use crate::languages::comments::CommentSyntax;

/// 選択のかかる行をコメントにする。すべてコメントなら戻す。コメントを書けない言語なら `None`。
///
/// 選択がなければ、続けて押せるようカーソルを次の行に移す。
pub fn toggle_lines(
    text: &str,
    selection: &Range<usize>,
    syntax: CommentSyntax,
) -> Option<TextChange> {
    let range = covered_lines(text, selection);
    let lines: Vec<&str> = text[range.clone()].split('\n').collect();
    let toggled: Vec<String> = if let Some(mark) = syntax.line {
        toggle_marks(&lines, mark)
    } else {
        let (open, close) = syntax.block?;
        toggle_wraps(&lines, open, close)
    };
    let new = toggled.join("\n");
    if new == text[range.clone()] {
        return None;
    }
    let selection = if selection.is_empty() {
        // 行のコメントは、行の終わりに何も足さない。
        let close = syntax.block.filter(|_| syntax.line.is_none());
        let close = close.map(|(_, close)| close);
        let column = shifted_column(lines[0], &toggled[0], selection.start - range.start, close);
        let end = range.start + new.len();
        let cursor = if range.end < text.len() {
            // 次の行の同じ列。
            let next = &text[range.end + 1..line_end(text, range.end + 1)];
            let chars = lines[0][..selection.start - range.start].chars().count();
            let column = next
                .char_indices()
                .nth(chars)
                .map_or(next.len(), |(ix, _)| ix);
            end + 1 + column
        } else {
            range.start + column
        };
        cursor..cursor
    } else {
        range.start..range.start + new.len()
    };
    Some(TextChange {
        range,
        text: new,
        selection,
    })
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

fn toggle_marks(lines: &[&str], mark: &str) -> Vec<String> {
    let blank = lines.iter().all(|line| is_blank(line));
    let commented = !blank
        && lines
            .iter()
            .filter(|line| !is_blank(line))
            .all(|line| line.trim_start().starts_with(mark));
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

/// 行のコメントがない言語では、行ごとに範囲のコメントで囲む。
fn toggle_wraps(lines: &[&str], open: &str, close: &str) -> Vec<String> {
    let commented = lines.iter().any(|line| !is_blank(line))
        && lines
            .iter()
            .filter(|line| !is_blank(line))
            .all(|line| unwrapped(line.trim(), open, close).is_some());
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
/// 範囲のコメントがない言語か、囲めなければ `None`。
pub fn toggle_block(
    text: &str,
    selection: &Range<usize>,
    syntax: CommentSyntax,
) -> Option<TextChange> {
    let (open, close) = syntax.block?;
    let range = if selection.is_empty() {
        let start = line_start(text, selection.start);
        let line = &text[start..line_end(text, start)];
        let content = line.trim();
        let start = start + (line.len() - line.trim_start().len());
        start..start + content.len()
    } else {
        selection.clone()
    };
    let old = &text[range.clone()];
    let new = if let Some(inner) = unwrapped(old, open, close) {
        inner.to_owned()
    } else if old.contains(close) || old.is_empty() {
        return None;
    } else {
        format!("{open} {old} {close}")
    };
    let after = if selection.is_empty() {
        let cursor = selection.start.clamp(range.start, range.end);
        let cursor = range.start + shifted_column(old, &new, cursor - range.start, Some(close));
        cursor..cursor
    } else {
        range.start..range.start + new.len()
    };
    Some(TextChange {
        range,
        text: new,
        selection: after,
    })
}

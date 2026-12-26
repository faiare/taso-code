//! 文の区切り（`(`・`)`・`is`・`as`）。`.`・`!`・`?` の後に空白が続く所と、`。`・`！`・`？` の後で分ける。
//! 空の行は段落の区切りで、文もそこで終わる。

use std::ops::Range;

use super::text::{line_break_end, line_end, line_start};
use super::{Span, chars};

fn is_blank_line(text: &str, line: usize) -> bool {
    text[line..line_end(text, line)].trim().is_empty()
}

fn next_line(text: &str, line: usize) -> Option<usize> {
    let end = line_end(text, line);
    let next = line_break_end(text, end);
    (next > end && next < text.len()).then_some(next)
}

fn previous_line(text: &str, line: usize) -> Option<usize> {
    (line > 0).then(|| line_start(text, line - 1))
}

/// `at` の行を含む、空でない行の続き。
fn paragraph(text: &str, at: usize) -> Range<usize> {
    let mut first = line_start(text, at);
    while let Some(line) = previous_line(text, first).filter(|line| !is_blank_line(text, *line)) {
        first = line;
    }
    let mut last = line_start(text, at);
    while let Some(line) = next_line(text, last).filter(|line| !is_blank_line(text, *line)) {
        last = line;
    }
    first..line_end(text, last)
}

/// `range` の段落の、文の始まり。
fn starts(text: &str, range: &Range<usize>) -> Vec<usize> {
    let part = &text[range.clone()];
    let mut starts = Vec::new();
    let mut waits = true;
    let mut chars = part.char_indices().peekable();
    while let Some((ix, char)) = chars.next() {
        if char.is_whitespace() {
            continue;
        }
        if waits {
            starts.push(range.start + ix);
            waits = false;
        }
        let is_wide = matches!(char, '。' | '！' | '？');
        if !is_wide && !matches!(char, '.' | '!' | '?') {
            continue;
        }
        while let Some((_, next)) = chars.peek() {
            let closes = matches!(
                next,
                '.' | '!' | '?' | '。' | '！' | '？' | ')' | ']' | '"' | '\'' | '」' | '』' | '）'
            );
            if !closes {
                break;
            }
            chars.next();
        }
        waits = is_wide || chars.peek().is_none_or(|(_, next)| next.is_whitespace());
    }
    starts
}

pub fn next(text: &str, at: usize) -> usize {
    let line = line_start(text, at);
    if is_blank_line(text, line) {
        let mut line = line;
        while let Some(next) = next_line(text, line) {
            line = next;
            if !is_blank_line(text, line) {
                return starts(text, &paragraph(text, line))[0];
            }
        }
        return line_end(text, line);
    }
    let range = paragraph(text, at);
    if let Some(start) = starts(text, &range).into_iter().find(|start| *start > at) {
        return start;
    }
    next_line(text, line_start(text, range.end)).unwrap_or(range.end)
}

pub fn previous(text: &str, at: usize) -> usize {
    let line = line_start(text, at);
    if !is_blank_line(text, line) {
        let range = paragraph(text, at);
        let starts = starts(text, &range);
        if let Some(start) = starts.into_iter().rfind(|start| *start < at) {
            return start;
        }
        return previous_line(text, range.start).unwrap_or(range.start);
    }
    let mut line = line;
    while let Some(previous) = previous_line(text, line) {
        line = previous;
        if !is_blank_line(text, line) {
            let starts = starts(text, &paragraph(text, line));
            return starts.last().copied().unwrap_or(line);
        }
    }
    0
}

/// `at` を含む文。空白の上なら、その空白。
pub fn object(text: &str, at: usize, around: bool) -> Option<Span> {
    if is_blank_line(text, line_start(text, at)) {
        return None;
    }
    let range = paragraph(text, at);
    let starts = starts(text, &range);
    let ix = starts.partition_point(|start| *start <= at).checked_sub(1);
    // 字下げの上なら、最初の文まで。
    let Some(ix) = ix else {
        return Some(chars(range.start..starts.first().copied()?));
    };
    let next = starts.get(ix + 1).copied().unwrap_or(range.end);
    let start = starts[ix];
    let end = start + text[start..next].trim_end().len();
    if at >= end {
        let last = starts.get(ix + 2).copied().unwrap_or(range.end);
        let with_next = next + text[next..last].trim_end().len();
        return Some(chars(end..if around { with_next } else { next }));
    }
    if !around {
        return Some(chars(start..end));
    }
    if next > end {
        return Some(chars(start..next));
    }
    let before = text[range.start..start].trim_end().len();
    Some(chars(range.start + before..end))
}

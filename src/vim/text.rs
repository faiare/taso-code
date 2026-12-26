//! 本文の中の、文字と行の位置の計算。位置はバイトで数える。

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

pub fn edited(text: &str, range: &Range<usize>, new: &str) -> String {
    [&text[..range.start], new, &text[range.end..]].concat()
}

/// 行を消すときの範囲。後ろの改行も含め、最後の行なら前の改行を含める。
pub fn with_line_break(text: &str, range: Range<usize>) -> Range<usize> {
    let end = line_break_end(text, range.end);
    if end > range.end || range.start == 0 {
        return range.start..end;
    }
    let before = &text[..range.start - 1];
    before.len() - usize::from(before.ends_with('\r'))..range.end
}

/// 行を消した所の、カーソルを置く行の先頭。最後の行を消したら、前の行。
pub fn line_start_after_removal(text: &str, at: usize) -> usize {
    let is_past_the_last = at == text.len() && text.ends_with('\n');
    line_start(text, at - usize::from(is_past_the_last))
}

pub fn without_last_break(text: &str) -> &str {
    text.strip_suffix('\n').unwrap_or(text)
}

pub fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// 次の文字の先頭。見た目の 1 文字ずつ進む。
pub fn next_char(text: &str, at: usize) -> usize {
    at + text[at..].graphemes(true).next().map_or(0, str::len)
}

pub fn prev_char(text: &str, at: usize) -> usize {
    at - text[..at].graphemes(true).next_back().map_or(0, str::len)
}

/// 行の中での次の文字の先頭。行の終わりでは動かない。
pub fn after_char(text: &str, at: usize) -> usize {
    if at >= line_end(text, at) {
        at
    } else {
        next_char(text, at)
    }
}

pub fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |ix| ix + 1)
}

/// 行の終わり（改行の手前）。
pub fn line_end(text: &str, at: usize) -> usize {
    let start = line_start(text, at);
    let end = text[at..].find('\n').map_or(text.len(), |ix| at + ix);
    if end < text.len() && text[start..end].ends_with('\r') {
        end - 1
    } else {
        end
    }
}

/// 行の終わり `end` にある改行の後ろ。
pub fn line_break_end(text: &str, end: usize) -> usize {
    let rest = &text[end..];
    if rest.starts_with("\r\n") {
        end + 2
    } else {
        end + usize::from(rest.starts_with('\n'))
    }
}

pub fn first_non_blank(text: &str, at: usize) -> usize {
    let line = &text[line_start(text, at)..line_end(text, at)];
    line_start(text, at) + line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// ノーマルモードのカーソルの位置。行の終わりの後ろには置かず、最後の文字に載せる。
pub fn on_char(text: &str, at: usize) -> usize {
    let at = floor_boundary(text, at);
    let (start, end) = (line_start(text, at), line_end(text, at));
    if at >= end && end > start {
        prev_char(text, end)
    } else {
        at.min(end)
    }
}

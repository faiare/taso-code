//! テキストオブジェクト（`iw`・`a"`・`i(`・`ip` など）の範囲。

use std::ops::Range;

use super::brackets;
use super::motion::Class;
use super::text::{line_break_end, line_end, line_start};
use super::{Span, View, chars, lines_of, sentence, tags};

/// `at` を含む、`kind` のテキストオブジェクト。`times` は、並ぶものなら続けて含める数、囲むものなら
/// 内側から数えた順番。`selected` は、広げる前の選択。
pub fn find(
    view: &View,
    at: usize,
    selected: Option<&Range<usize>>,
    kind: char,
    around: bool,
    times: usize,
) -> Option<Span> {
    let surrounding = |find: &dyn Fn(usize) -> Option<Span>| {
        let Some(selected) = selected else {
            return find(times);
        };
        // 選択より広くなる、最も内側のものから数える。
        let is_wider = |span: &Span| {
            span.range.start <= selected.start
                && selected.end <= span.range.end
                && span.range != *selected
        };
        let first = (1..).map(find).take_while(Option::is_some);
        let ix = first.flatten().position(|span| is_wider(&span))?;
        find(ix + times)
    };
    match kind {
        '(' | ')' | 'b' => surrounding(&|times| bracketed(view, at, ('(', ')'), around, times)),
        '{' | '}' | 'B' => surrounding(&|times| bracketed(view, at, ('{', '}'), around, times)),
        '[' | ']' => surrounding(&|times| bracketed(view, at, ('[', ']'), around, times)),
        '<' | '>' => surrounding(&|times| bracketed(view, at, ('<', '>'), around, times)),
        't' => {
            let from = selected.map_or(at..at + 1, Range::clone);
            let elements = tags::around(view.text, &from);
            // 選んでいるときに `it` を続ければ、中身の次は、そのタグも含める。
            let widens = selected.is_some() && !around;
            let ranges: Vec<&Range<usize>> = elements
                .iter()
                .flat_map(|element| {
                    let inner = (!around).then_some(&element.inner);
                    let outer = (around || widens).then_some(&element.outer);
                    inner.into_iter().chain(outer)
                })
                .collect();
            surrounding(&|times| Some(chars((*ranges.get(times - 1)?).clone())))
        }
        '"' | '\'' | '`' => quoted(view.text, at, kind, around),
        _ => following(view.text, at, selected, kind, around, times),
    }
}

/// 並んだもの（語・文・段落）を、`times` 個続けて含める。
fn following(
    text: &str,
    at: usize,
    selected: Option<&Range<usize>>,
    kind: char,
    around: bool,
    times: usize,
) -> Option<Span> {
    let next = |end: usize| {
        let next = if matches!(kind, 'w' | 'W') {
            end
        } else {
            line_break_end(text, end)
        };
        (next < text.len()).then_some(next)
    };
    let mut span = match selected {
        Some(selected) => Span {
            range: selected.clone(),
            ..one(text, next(selected.end)?, kind, around)?
        },
        None => one(text, at, kind, around)?,
    };
    let more = if selected.is_some() { times } else { times - 1 };
    for _ in 0..more {
        let Some(added) = next(span.range.end)
            .and_then(|at| one(text, at, kind, around))
            .filter(|added| added.range.end > span.range.end)
        else {
            break;
        };
        span.range.end = added.range.end;
    }
    Some(span)
}

fn one(text: &str, at: usize, kind: char, around: bool) -> Option<Span> {
    match kind {
        'w' | 'W' => word(text, at, kind == 'W', around),
        's' => sentence::object(text, at, around),
        'p' => Some(paragraph(text, at, around)),
        _ => None,
    }
}

fn word(text: &str, at: usize, big: bool, around: bool) -> Option<Span> {
    let (start, end) = (line_start(text, at), line_end(text, at));
    let line = &text[start..end];
    let class = |char: char| Class::of(char, big);
    let here = class(line[at - start..].chars().next()?);
    let run_end = |from: usize| {
        let Some(first) = line[from..].chars().next().map(class) else {
            return from;
        };
        line[from..]
            .find(|char| class(char) != first)
            .map_or(line.len(), |ix| from + ix)
    };
    let run_start = |to: usize, of: Class| line[..to].trim_end_matches(|c| class(c) == of).len();

    let first = run_start(at - start, here);
    let last = run_end(at - start);
    let (first, last) = if !around {
        (first, last)
    } else if here == Class::Blank || line[last..].starts_with(char::is_whitespace) {
        (first, run_end(last))
    } else {
        // 後ろに空白がなければ、前の空白を含める。
        (run_start(first, Class::Blank), last)
    };
    Some(chars(start + first..start + last))
}

/// 行の中の、引用符で囲んだ所。カーソルを含むものか、後ろで最初のもの。
fn quoted(text: &str, at: usize, quote: char, around: bool) -> Option<Span> {
    let start = line_start(text, at);
    let line = &text[start..line_end(text, at)];
    let mut quotes = Vec::new();
    let mut escaped = false;
    for (ix, char) in line.char_indices() {
        if escaped {
            escaped = false;
        } else if char == '\\' {
            escaped = true;
        } else if char == quote {
            quotes.push(ix);
        }
    }
    let (open, close) = quotes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[open, close]| (*open, *close))
        .find(|(_, close)| at - start <= *close)?;
    if !around {
        return Some(chars(start + open + 1..start + close));
    }
    let after = &line[close + 1..];
    let blanks = after.len() - after.trim_start().len();
    let first = if blanks == 0 {
        line[..open].trim_end().len()
    } else {
        open
    };
    Some(chars(start + first..start + close + 1 + blanks))
}

fn bracketed(
    view: &View,
    at: usize,
    pair: (char, char),
    around: bool,
    times: usize,
) -> Option<Span> {
    let text = view.text;
    let (start, end) = brackets::around(view, at, pair, times)?;
    if around {
        return Some(chars(start..end + 1));
    }
    // 括弧だけの行に挟まれていれば、間の行を対象にする。
    let inner = &text[start + 1..end];
    let opens_line = text[start + 1..line_end(text, start)].trim().is_empty();
    let closes_line = text[line_start(text, end)..end].trim().is_empty();
    if opens_line && closes_line && inner.matches('\n').count() > 1 {
        let first = line_break_end(text, line_end(text, start));
        return Some(lines_of(text, first, line_start(text, end) - 1));
    }
    Some(chars(start + 1..end))
}

fn paragraph(text: &str, at: usize, around: bool) -> Span {
    let is_blank = |line: usize| text[line..line_end(text, line)].trim().is_empty();
    let next = |line: usize| {
        let next = line_break_end(text, line_end(text, line));
        (next != line && next < text.len()).then_some(next)
    };
    let last_like = |mut line: usize| {
        let wanted = is_blank(line);
        while let Some(next) = next(line).filter(|next| is_blank(*next) == wanted) {
            line = next;
        }
        line
    };
    let first_like = |mut line: usize| {
        let wanted = is_blank(line);
        while line > 0 && is_blank(line_start(text, line - 1)) == wanted {
            line = line_start(text, line - 1);
        }
        line
    };
    let line = line_start(text, at);
    let (mut first, mut last) = (first_like(line), last_like(line));
    if around {
        if let Some(next) = next(last) {
            last = last_like(next);
        } else if first > 0 {
            first = first_like(line_start(text, first - 1));
        }
    }
    lines_of(text, first, last)
}

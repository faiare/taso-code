//! `:s` の置換。検索と同じく、時間の上限で止める。止めたときは、何も変えない。

use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::{Duration, Instant};

use regex::Captures;

use super::Message;
use super::command::Lines;
use super::indent::compact;
use super::pattern::Pattern;
use super::text::{first_non_blank, line_break_end, line_end, line_start};
use crate::editing::{Edit, TextChange};

const TIME_LIMIT: Duration = Duration::from_secs(1);
/// 置き換えた後に増える大きさの上限（バイト）。
const MAX_ADDED: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Substitution {
    pub pattern: Rc<Pattern>,
    replacement: Vec<Part>,
    /// 行の中のすべてを置き換える。
    all: bool,
}

/// 置き換える文字の部品。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Group(usize),
    Case(Casing),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Casing {
    /// `\u`・`\l`。次の 1 文字だけ。
    NextUpper,
    NextLower,
    /// `\U`・`\L`。`\E` まで。
    Upper,
    Lower,
    End,
}

impl Substitution {
    /// `/pattern/replacement/flags`。区切りは、英数字と `\`・`"`・`|` のほかの記号なら何でもよい。
    /// パターンが空なら `last`。
    pub fn parse(arguments: &str, last: Option<Rc<Pattern>>) -> Result<Self, Message> {
        let mut chars = arguments.chars();
        let delimiter = chars
            .next()
            .filter(|char| char.is_ascii_punctuation() && !r#"\"|"#.contains(*char))
            .ok_or_else(|| Message::Arguments(arguments.to_owned()))?;
        let (pattern, rest) = split(chars.as_str(), delimiter);
        let (replacement, flags) = split(rest, delimiter);
        let mut all = false;
        let mut ignore_case = None;
        for flag in flags.trim().chars() {
            match flag {
                'g' => all = true,
                'i' => ignore_case = Some(true),
                'I' => ignore_case = Some(false),
                flag => return Err(Message::UnknownFlag(flag)),
            }
        }
        let pattern = match last.filter(|_| pattern.is_empty()) {
            Some(last) if ignore_case.is_none() => last,
            Some(last) => Rc::new(Pattern::parse(last.source(), ignore_case)?),
            None if pattern.is_empty() => return Err(Message::NotFound),
            None => Rc::new(Pattern::parse(&pattern, ignore_case)?),
        };
        Ok(Self {
            pattern,
            replacement: parts(&replacement),
            all,
        })
    }

    fn expand(&self, captures: &Captures) -> String {
        let mut text = String::new();
        let mut casing = Casing::End;
        let mut next = None;
        for part in &self.replacement {
            let piece = match part {
                Part::Text(text) => text,
                Part::Group(ix) => captures.get(*ix).map_or("", |group| group.as_str()),
                Part::Case(case @ (Casing::NextUpper | Casing::NextLower)) => {
                    next = Some(*case);
                    continue;
                }
                Part::Case(case) => {
                    casing = *case;
                    next = None;
                    continue;
                }
            };
            for char in piece.chars() {
                match next.take().unwrap_or(casing) {
                    Casing::NextUpper | Casing::Upper => text.extend(char.to_uppercase()),
                    Casing::NextLower | Casing::Lower => text.extend(char.to_lowercase()),
                    Casing::End => text.push(char),
                }
            }
        }
        text
    }
}

/// 区切りまでと、その後ろ。`\` を付けた区切りは、区切りの文字そのものにする。
fn split(text: &str, delimiter: char) -> (String, &str) {
    let mut part = String::new();
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        if char == delimiter {
            return (part, chars.as_str());
        }
        if char == '\\' {
            match chars.next() {
                Some(next) if next == delimiter => part.push(next),
                Some(next) => part.extend([char, next]),
                None => part.push(char),
            }
            continue;
        }
        part.push(char);
    }
    (part, "")
}

fn parts(replacement: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut chars = replacement.chars();
    while let Some(char) = chars.next() {
        let part = match char {
            '&' => Part::Group(0),
            '\\' => match chars.next() {
                Some(digit @ '0'..='9') => Part::Group(digit as usize - '0' as usize),
                Some('u') => Part::Case(Casing::NextUpper),
                Some('l') => Part::Case(Casing::NextLower),
                Some('U') => Part::Case(Casing::Upper),
                Some('L') => Part::Case(Casing::Lower),
                Some('e' | 'E') => Part::Case(Casing::End),
                Some('r' | 'n') => {
                    text.push('\n');
                    continue;
                }
                Some('t') => {
                    text.push('\t');
                    continue;
                }
                next => {
                    text.push(next.unwrap_or('\\'));
                    continue;
                }
            },
            char => {
                text.push(char);
                continue;
            }
        };
        if !text.is_empty() {
            parts.push(Part::Text(std::mem::take(&mut text)));
        }
        parts.push(part);
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    parts
}

/// `lines` の行で置き換える。一致する所がなければ `None`。
pub fn run(
    substitution: &Substitution,
    lines: RangeInclusive<usize>,
    text: &str,
) -> Result<Option<TextChange>, Message> {
    let deadline = Instant::now() + TIME_LIMIT;
    let regex = &substitution.pattern.regex;
    let mut edits: Vec<Edit> = Vec::new();
    let mut added = 0;
    let mut add = |captures: &Captures, offset: usize| {
        let Some(whole) = captures.get(0) else {
            return Ok(());
        };
        let new = substitution.expand(captures);
        added += new.len();
        if added > MAX_ADDED || Instant::now() > deadline {
            return Err(Message::TooSlow);
        }
        edits.push(Edit {
            range: offset + whole.start()..offset + whole.end(),
            text: new,
        });
        Ok(())
    };
    let count = lines.end() - lines.start() + 1;
    let mut line = Lines::new(text).start(*lines.start());
    if substitution.pattern.spans_lines {
        if text.len() - line > substitution.pattern.reach {
            return Err(Message::TooSlow);
        }
        let end = (1..count).fold(line, |at, _| line_break_end(text, line_end(text, at)));
        let end = line_end(text, end);
        let mut last_line = None;
        for captures in regex.captures_iter(&text[line..]) {
            let start = line + captures.get(0).map_or(0, |whole| whole.start());
            if start > end {
                break;
            }
            let own = line_start(text, start);
            if substitution.all || last_line != Some(own) {
                add(&captures, line)?;
                last_line = Some(own);
            }
        }
    } else {
        for _ in 0..count {
            let end = line_end(text, line);
            if end - line > substitution.pattern.reach {
                return Err(Message::TooSlow);
            }
            let limit = if substitution.all { usize::MAX } else { 1 };
            for captures in regex.captures_iter(&text[line..end]).take(limit) {
                add(&captures, line)?;
            }
            if Instant::now() > deadline {
                return Err(Message::TooSlow);
            }
            let next = line_break_end(text, end);
            if next == end || next == text.len() {
                break;
            }
            line = next;
        }
    }
    let Some(last) = edits.last() else {
        return Ok(None);
    };
    // カーソルは、最後に置き換えた行の、空白でない文字に置く。
    let last_line = line_start(text, last.range.start);
    let before = edits.iter().take_while(|edit| edit.range.start < last_line);
    let shift = before.fold(0_isize, |shift, edit| {
        shift + edit.text.len().cast_signed() - edit.range.len().cast_signed()
    });
    let cursor = first_non_blank(text, last_line).saturating_add_signed(shift);
    // 同じ行の前の空白が消えていれば、部品が行の中に収める。
    Ok(Some(TextChange {
        edits: compact(text, edits),
        selections: std::iter::once(cursor..cursor).collect(),
    }))
}

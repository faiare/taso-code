//! カーソルの移動。

use super::text::{first_non_blank, line_break_end, line_end, line_start, next_char, prev_char};
use super::{Key, Span, chars, lines_of, sentence};

/// 操作に使うときの範囲の取り方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// 後ろの端の文字を含めない。行をまたぐときは [`exclusive_span`] で調整する。
    Exclusive,
    /// 後ろの端の文字を含める。
    Inclusive,
    /// 位置の間を、そのまま使う。
    Exact,
    Linewise,
    /// 上下の移動。行ごとで、桁を保つ。
    Vertical,
}

/// 行の中の文字を探す移動（`f`・`t`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Find {
    pub char: char,
    pub forward: bool,
    /// 文字の手前で止まる。
    pub till: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    HalfPageUp,
    HalfPageDown,
    PageUp,
    PageDown,
    NextWord {
        big: bool,
    },
    WordEnd {
        big: bool,
    },
    PreviousWord {
        big: bool,
    },
    PreviousWordEnd {
        big: bool,
    },
    LineStart,
    FirstNonBlank,
    LineEnd,
    NextLineStart,
    FirstLine,
    LastLine,
    NextParagraph,
    PreviousParagraph,
    MatchingBracket,
    Find(Find),
    RepeatFind {
        reverse: bool,
    },
    SearchNext {
        reverse: bool,
    },
    SearchWord {
        forward: bool,
    },
    NextSentence,
    PreviousSentence,
    /// 画面に見えている、上・中央・下の行。
    ScreenTop,
    ScreenMiddle,
    ScreenBottom,
    /// 折り返した行での上下。
    RowUp,
    RowDown,
    /// マークへ移る。`line` なら、その行の最初の文字。
    Mark {
        name: char,
        line: bool,
    },
}

impl Motion {
    pub fn of(key: Key) -> Option<Self> {
        Some(match key {
            Key::Char('h') | Key::Left | Key::Backspace => Self::Left,
            Key::Char('l' | ' ') | Key::Right => Self::Right,
            Key::Char('j') | Key::Down => Self::Down,
            Key::Char('k') | Key::Up => Self::Up,
            Key::Ctrl('d') => Self::HalfPageDown,
            Key::Ctrl('u') => Self::HalfPageUp,
            Key::Ctrl('f') | Key::PageDown => Self::PageDown,
            Key::Ctrl('b') | Key::PageUp => Self::PageUp,
            Key::Char(char @ ('w' | 'W')) => Self::NextWord { big: char == 'W' },
            Key::Char(char @ ('e' | 'E')) => Self::WordEnd { big: char == 'E' },
            Key::Char(char @ ('b' | 'B')) => Self::PreviousWord { big: char == 'B' },
            Key::Char('0') | Key::Home => Self::LineStart,
            Key::Char('^') => Self::FirstNonBlank,
            Key::Char('$') | Key::End => Self::LineEnd,
            Key::Enter => Self::NextLineStart,
            Key::Char('G') => Self::LastLine,
            Key::Char('}') => Self::NextParagraph,
            Key::Char('{') => Self::PreviousParagraph,
            Key::Char('%') => Self::MatchingBracket,
            Key::Char(';') => Self::RepeatFind { reverse: false },
            Key::Char(',') => Self::RepeatFind { reverse: true },
            Key::Char('n') => Self::SearchNext { reverse: false },
            Key::Char('N') => Self::SearchNext { reverse: true },
            Key::Char('*') => Self::SearchWord { forward: true },
            Key::Char('#') => Self::SearchWord { forward: false },
            Key::Char(')') => Self::NextSentence,
            Key::Char('(') => Self::PreviousSentence,
            Key::Char('H') => Self::ScreenTop,
            Key::Char('M') => Self::ScreenMiddle,
            Key::Char('L') => Self::ScreenBottom,
            _ => return None,
        })
    }

    /// 離れた場所への移動か。戻る先として覚える。
    pub fn is_jump(self) -> bool {
        matches!(
            self,
            Self::FirstLine
                | Self::LastLine
                | Self::NextParagraph
                | Self::PreviousParagraph
                | Self::NextSentence
                | Self::PreviousSentence
                | Self::MatchingBracket
                | Self::SearchNext { .. }
                | Self::SearchWord { .. }
                | Self::ScreenTop
                | Self::ScreenMiddle
                | Self::ScreenBottom
                | Self::Mark { .. }
        )
    }

    /// `at` から動いた先。動けなければ `None`。本文だけで決まらないものは、呼ぶ側が決める。
    pub fn run(self, text: &str, at: usize, count: Option<usize>) -> Option<(usize, Shape)> {
        let times = count.unwrap_or(1);
        let exclusive = |to: usize| Some((to, Shape::Exclusive));
        match self {
            Self::Left => {
                let start = line_start(text, at);
                let to = repeat(
                    at,
                    times,
                    |at| {
                        if at > start { prev_char(text, at) } else { at }
                    },
                );
                moved(at, to, Shape::Exclusive)
            }
            Self::Right => {
                let end = line_end(text, at);
                let to = repeat(
                    at,
                    times,
                    |at| {
                        if at < end { next_char(text, at) } else { at }
                    },
                );
                moved(at, to, Shape::Exact)
            }
            Self::NextWord { big } => exclusive(repeat(at, times, |at| next_word(text, at, big))),
            Self::WordEnd { big } => Some((
                repeat(at, times, |at| word_end(text, next_char(text, at), big)),
                Shape::Inclusive,
            )),
            Self::PreviousWord { big } => {
                exclusive(repeat(at, times, |at| previous_word(text, at, big)))
            }
            Self::PreviousWordEnd { big } => Some((
                repeat(at, times, |at| previous_word_end(text, at, big)),
                Shape::Inclusive,
            )),
            Self::LineStart => exclusive(line_start(text, at)),
            Self::FirstNonBlank => exclusive(first_non_blank(text, at)),
            Self::LineEnd => {
                let line = if times > 1 {
                    vertical(text, at, true, times - 1, None)?
                } else {
                    at
                };
                let end = line_end(text, line);
                Some((end, Shape::Exact))
            }
            Self::NextLineStart => {
                let line = vertical(text, at, true, times, None)?;
                Some((first_non_blank(text, line), Shape::Linewise))
            }
            Self::FirstLine => Some((line_of_number(text, times), Shape::Linewise)),
            Self::LastLine => {
                let line = line_of_number(text, count.unwrap_or(usize::MAX));
                Some((line, Shape::Linewise))
            }
            Self::NextParagraph => exclusive(repeat(at, times, |at| next_paragraph(text, at))),
            Self::PreviousParagraph => {
                exclusive(repeat(at, times, |at| previous_paragraph(text, at)))
            }
            Self::Find(find) => find.run(text, at, false, times),
            Self::NextSentence => exclusive(repeat(at, times, |at| sentence::next(text, at))),
            Self::PreviousSentence => {
                exclusive(repeat(at, times, |at| sentence::previous(text, at)))
            }
            Self::Up
            | Self::Down
            | Self::HalfPageUp
            | Self::HalfPageDown
            | Self::PageUp
            | Self::PageDown
            | Self::MatchingBracket
            | Self::RepeatFind { .. }
            | Self::SearchNext { .. }
            | Self::SearchWord { .. }
            | Self::ScreenTop
            | Self::ScreenMiddle
            | Self::ScreenBottom
            | Self::RowUp
            | Self::RowDown
            | Self::Mark { .. } => None,
        }
    }
}

impl Find {
    pub fn reversed(self) -> Self {
        Self {
            forward: !self.forward,
            ..self
        }
    }

    /// `again` は `;` での繰り返し。手前で止まっている文字を、もう一度見つけない。
    pub fn run(self, text: &str, at: usize, again: bool, times: usize) -> Option<(usize, Shape)> {
        let skip = |at: usize| {
            if self.till && again {
                if self.forward {
                    next_char(text, at)
                } else {
                    prev_char(text, at)
                }
            } else {
                at
            }
        };
        let (start, end) = (line_start(text, at), line_end(text, at));
        let from = skip(at).clamp(start, end);
        if self.forward {
            let first = next_char(text, from).min(end);
            let (ix, _) = text[first..end].match_indices(self.char).nth(times - 1)?;
            let found = first + ix;
            let to = if self.till {
                prev_char(text, found)
            } else {
                found
            };
            Some((to, Shape::Inclusive))
        } else {
            let (ix, found) = text[start..from].rmatch_indices(self.char).nth(times - 1)?;
            let to = start + ix + if self.till { found.len() } else { 0 };
            Some((to, Shape::Exclusive))
        }
    }
}

/// 動かなくなるか、`times` 回になるまで繰り返す。
fn repeat(at: usize, times: usize, step: impl Fn(usize) -> usize) -> usize {
    let mut at = at;
    for _ in 0..times {
        let next = step(at);
        if next == at {
            break;
        }
        at = next;
    }
    at
}

fn moved(from: usize, to: usize, shape: Shape) -> Option<(usize, Shape)> {
    (from != to).then_some((to, shape))
}

/// 語を分ける、文字の種類。日本語は、ひらがな・カタカナ・漢字の変わり目でも分ける。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Blank,
    Mark,
    Word,
    Hiragana,
    Katakana,
    Han,
}

impl Class {
    pub fn of(char: char, big: bool) -> Self {
        match char {
            char if char.is_whitespace() => Self::Blank,
            _ if big => Self::Word,
            '\u{3041}'..='\u{309f}' => Self::Hiragana,
            '\u{30a1}'..='\u{30fa}' | '\u{30fc}'..='\u{30ff}' | '\u{ff66}'..='\u{ff9f}' => {
                Self::Katakana
            }
            '々'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{20000}'..='\u{3ffff}' => Self::Han,
            char if char.is_alphanumeric() || char == '_' => Self::Word,
            _ => Self::Mark,
        }
    }
}

fn class_at(text: &str, at: usize, big: bool) -> Option<Class> {
    Some(Class::of(text[at..].chars().next()?, big))
}

/// `at` が、文字のない行か。
fn is_empty_line(text: &str, at: usize) -> bool {
    at == line_start(text, at) && at == line_end(text, at) && at < text.len()
}

/// `at` から同じ種類の続く終わり。
fn run_end(text: &str, at: usize, big: bool) -> usize {
    let Some(class) = class_at(text, at, big) else {
        return at;
    };
    text[at..]
        .char_indices()
        .find(|(_, char)| Class::of(*char, big) != class)
        .map_or(text.len(), |(ix, _)| at + ix)
}

/// `at` の手前まで同じ種類の続く始まり。
fn run_start(text: &str, at: usize, class: Class, big: bool) -> usize {
    text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, char)| Class::of(*char, big) == class)
        .last()
        .map_or(at, |(ix, _)| ix)
}

fn next_word(text: &str, at: usize, big: bool) -> usize {
    let mut to = at;
    if class_at(text, at, big) != Some(Class::Blank) {
        to = run_end(text, at, big);
    }
    while class_at(text, to, big) == Some(Class::Blank) {
        // 空行も 1 語に数える。
        if to != at && is_empty_line(text, to) {
            return to;
        }
        to = next_char(text, to);
    }
    to
}

/// `from` から先の、最初の語の最後の文字。
fn word_end(text: &str, from: usize, big: bool) -> usize {
    let start = from
        + text[from..]
            .find(|char: char| !char.is_whitespace())
            .unwrap_or(text.len() - from);
    prev_char(text, run_end(text, start, big))
}

/// `cw` の終わり。カーソルが語の最後にあっても、その語で止まる。
pub fn current_word_end(text: &str, at: usize, big: bool, count: usize) -> usize {
    let end = word_end(text, at, big);
    repeat(end, count - 1, |at| {
        word_end(text, next_char(text, at), big)
    })
}

pub fn is_in_word(text: &str, at: usize) -> bool {
    class_at(text, at, false).is_some_and(|class| class != Class::Blank)
}

fn previous_word(text: &str, at: usize, big: bool) -> usize {
    let mut to = at;
    while to > 0 {
        to = prev_char(text, to);
        match class_at(text, to, big) {
            Some(Class::Blank) if is_empty_line(text, to) => return to,
            Some(Class::Blank) | None => {}
            Some(class) => return run_start(text, to, class, big),
        }
    }
    0
}

fn previous_word_end(text: &str, at: usize, big: bool) -> usize {
    let mut to = match class_at(text, at, big) {
        Some(class) if class != Class::Blank => run_start(text, at, class, big),
        _ => at,
    };
    while to > 0 {
        to = prev_char(text, to);
        if class_at(text, to, big) != Some(Class::Blank) || is_empty_line(text, to) {
            return to;
        }
    }
    0
}

/// `dw` などの範囲の終わり。最後の語が行の終わりにあれば、次の行までは進まない。
pub fn word_operation_end(text: &str, at: usize, target: usize) -> usize {
    let passed = &text[at..target];
    if !passed.contains('\n') {
        return target;
    }
    let words = passed.trim_end();
    if words.is_empty() {
        line_end(text, at).max(at)
    } else {
        at + words.len()
    }
}

/// 終わりの文字を含めない移動での範囲。行の先頭で終わるときは、前の行の終わりまでにし、
/// 行の先頭の空白から始まっていれば行ごとにする。
pub fn exclusive_span(text: &str, first: usize, last: usize) -> Span {
    let ends_at_line_start = last > first && text[..last].ends_with('\n');
    if !ends_at_line_start || line_start(text, first) == last {
        return chars(first..last);
    }
    let end = line_end(text, last - 1);
    if first <= first_non_blank(text, first) {
        lines_of(text, first, end)
    } else {
        chars(first..end)
    }
}

/// 上か下へ `lines` 行動いた、行の先頭。1 行も動けなければ `None`。最後の改行の後ろは行に数えない。
pub fn vertical(
    text: &str,
    at: usize,
    down: bool,
    lines: usize,
    is_hidden: Option<&dyn Fn(usize) -> bool>,
) -> Option<usize> {
    let mut line = line_start(text, at);
    let mut number = is_hidden.map_or(0, |_| text[..line].matches('\n').count());
    let mut left = lines;
    let mut reached = line;
    while left > 0 {
        if down {
            let next = line_break_end(text, line_end(text, line));
            if next == line || next == text.len() {
                break;
            }
            line = next;
            number += 1;
        } else {
            if line == 0 {
                break;
            }
            line = line_start(text, line - 1);
            number = number.saturating_sub(1);
        }
        if !is_hidden.is_some_and(|is_hidden| is_hidden(number)) {
            left -= 1;
            reached = line;
        }
    }
    (lines == 0 || reached != line_start(text, at)).then_some(reached)
}

/// 1 から数えて `number` 行目の、最初の文字。
fn line_of_number(text: &str, number: usize) -> usize {
    let line = vertical(text, 0, true, number - 1, None).unwrap_or(0);
    first_non_blank(text, line)
}

fn next_paragraph(text: &str, at: usize) -> usize {
    let mut line = line_start(text, at);
    let mut in_text = !is_empty_line(text, line);
    loop {
        let next = line_break_end(text, line_end(text, line));
        if next == line || next == text.len() {
            return line_end(text, line);
        }
        line = next;
        if !is_empty_line(text, line) {
            in_text = true;
        } else if in_text {
            return line;
        }
    }
}

fn previous_paragraph(text: &str, at: usize) -> usize {
    let mut line = line_start(text, at);
    let mut in_text = !is_empty_line(text, line);
    while line > 0 {
        line = line_start(text, line - 1);
        if !is_empty_line(text, line) {
            in_text = true;
        } else if in_text {
            return line;
        }
    }
    0
}

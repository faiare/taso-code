//! ファイルの中の検索（`/`・`n`・`*`）。打った文字をそのまま探す。

use std::ops::Range;

use super::motion::Class;
use super::text::{line_end, line_start};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Search {
    text: String,
    forward: bool,
    whole_word: bool,
}

impl Search {
    pub fn new(text: String, forward: bool) -> Self {
        Self {
            text,
            forward,
            whole_word: false,
        }
    }

    /// カーソルの所か、行の中で後ろの最初の語を探す。
    pub fn word_at(text: &str, at: usize, forward: bool) -> Option<Self> {
        Some(Self {
            text: text[word_range(text, at)?].to_owned(),
            forward,
            whole_word: true,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// `at` から `times` 個目に見つかる位置。端まで来たら、反対の端から続ける。
    pub fn find(&self, text: &str, at: usize, reverse: bool, times: usize) -> Option<usize> {
        let found = self.all(text);
        if found.is_empty() {
            return None;
        }
        let len = found.len();
        let steps = (times - 1) % len;
        Some(if self.forward == reverse {
            let before = found.partition_point(|start| *start < at);
            found[(before + len - 1 - steps) % len]
        } else {
            let after = found.partition_point(|start| *start <= at);
            found[(after + steps) % len]
        })
    }

    /// 見つかる位置のすべて。大文字を打っていなければ、大文字と小文字を区別しない。
    fn all(&self, text: &str) -> Vec<usize> {
        if self.text.is_empty() {
            return Vec::new();
        }
        let is_exact = self.whole_word || self.text.chars().any(char::is_uppercase);
        let mut found: Vec<usize> = if is_exact {
            text.match_indices(&self.text).map(|(ix, _)| ix).collect()
        } else {
            let wanted = self.text.as_bytes();
            text.as_bytes()
                .windows(wanted.len())
                .enumerate()
                .filter(|(_, bytes)| bytes.eq_ignore_ascii_case(wanted))
                .map(|(ix, _)| ix)
                .collect()
        };
        if self.whole_word {
            found.retain(|start| {
                let is_word = |char: char| Class::of(char, false) == Class::Word;
                let end = start + self.text.len();
                !(self.text.starts_with(is_word) && text[..*start].ends_with(is_word)
                    || self.text.ends_with(is_word) && text[end..].starts_with(is_word))
            });
        }
        found
    }
}

/// カーソルの所か、行の中で後ろの最初の語。
pub fn word_range(text: &str, at: usize) -> Option<Range<usize>> {
    let (line, end) = (line_start(text, at), line_end(text, at));
    let class = |char: char| Class::of(char, false);
    let is_word = |char: char| !matches!(class(char), Class::Blank | Class::Mark);
    let first = at + text[at..end].find(is_word)?;
    let kind = class(text[first..].chars().next()?);
    let start = line
        + text[line..first]
            .trim_end_matches(|char| class(char) == kind)
            .len();
    let stop = text[first..end]
        .find(|char| class(char) != kind)
        .map_or(end, |ix| first + ix);
    Some(start..stop)
}

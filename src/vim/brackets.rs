//! 対応する括弧。文字列とコメントの中の括弧は、コードの括弧と対応させない。

use std::ops::Range;

use super::View;
use super::text::line_end;
use crate::editing::selection::literals;

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// 括弧を探す範囲。
struct Scope {
    range: Range<usize>,
    /// 中の括弧を数えない、文字列とコメント。前から順。
    skipped: Vec<Range<usize>>,
}

impl Scope {
    fn code(view: &View, at: usize) -> Self {
        let (range, skipped) = literals(view.text, view.language, at);
        Self { range, skipped }
    }

    /// `at` を含む文字列かコメント。
    fn literal_at(&self, at: usize) -> Option<&Range<usize>> {
        let after = self.skipped.partition_point(|literal| literal.end <= at);
        self.skipped
            .get(after)
            .filter(|literal| literal.start <= at)
    }

    /// `range` にある `open` と `close`。
    fn brackets<'a>(
        &'a self,
        text: &'a str,
        range: Range<usize>,
        open: char,
        close: char,
    ) -> impl DoubleEndedIterator<Item = (usize, char)> + 'a {
        let start = range.start.max(self.range.start);
        let end = range.end.min(self.range.end).max(start);
        text[start..end]
            .char_indices()
            .filter(move |(_, char)| *char == open || *char == close)
            .map(move |(ix, char)| (start + ix, char))
            .filter(|(ix, _)| self.literal_at(*ix).is_none())
    }

    /// `from` より後ろの、まだ開いていない括弧を閉じる位置。
    fn closing(&self, text: &str, from: usize, open: char, close: char) -> Option<usize> {
        let mut depth = 0;
        for (ix, char) in self.brackets(text, from..text.len(), open, close) {
            if char == open {
                depth += 1;
            } else if depth == 0 {
                return Some(ix);
            } else {
                depth -= 1;
            }
        }
        None
    }

    /// `before` より前の、まだ閉じていない括弧の位置。
    fn opening(&self, text: &str, before: usize, open: char, close: char) -> Option<usize> {
        let mut depth = 0;
        for (ix, char) in self.brackets(text, 0..before, open, close).rev() {
            if char == close {
                depth += 1;
            } else if depth == 0 {
                return Some(ix);
            } else {
                depth -= 1;
            }
        }
        None
    }

    /// `at` を囲む、`times` 番目に内側の括弧の、始まりと終わりの位置。
    fn around(
        &self,
        text: &str,
        at: usize,
        (open, close): (char, char),
        times: usize,
    ) -> Option<(usize, usize)> {
        let mut start = if text[at..].starts_with(open) {
            at
        } else {
            self.opening(text, at, open, close)?
        };
        for _ in 1..times {
            start = self.opening(text, start, open, close)?;
        }
        let end = self.closing(text, start + open.len_utf8(), open, close)?;
        Some((start, end))
    }
}

/// `at` を囲む括弧の、始まりと終わりの位置。文字列やコメントの中なら、まずその中で探す。
pub fn around(view: &View, at: usize, pair: (char, char), times: usize) -> Option<(usize, usize)> {
    let code = Scope::code(view, at);
    let Some(literal) = code.literal_at(at).cloned() else {
        return code.around(view.text, at, pair, times);
    };
    let inside = Scope {
        range: literal.clone(),
        skipped: Vec::new(),
    };
    inside
        .around(view.text, at, pair, times)
        .or_else(|| code.around(view.text, literal.start, pair, times))
}

/// カーソルから行の終わりまでの、最初の括弧に対応する括弧。
pub fn matching(view: &View, at: usize) -> Option<usize> {
    let text = view.text;
    let is_bracket = |(_, char): &(usize, char)| PAIRS.iter().any(|(a, b)| char == a || char == b);
    let mut found = text[at..line_end(text, at)]
        .char_indices()
        .map(|(ix, char)| (at + ix, char))
        .filter(is_bracket)
        .peekable();
    let first = *found.peek()?;
    let mut scope = Scope::code(view, at);
    // コードの上にいれば、行の先にある文字列の中の括弧は飛ばす。それしかなければ、その中で探す。
    let in_code = scope
        .literal_at(at)
        .is_none()
        .then(|| found.find(|(ix, _)| scope.literal_at(*ix).is_none()))
        .flatten();
    let (from, bracket) = in_code.unwrap_or(first);
    if let Some(literal) = scope.literal_at(from).cloned() {
        scope = Scope {
            range: literal,
            skipped: Vec::new(),
        };
    }
    let (open, close) = *PAIRS
        .iter()
        .find(|(open, close)| bracket == *open || bracket == *close)?;
    if bracket == open {
        scope.closing(text, from + 1, open, close)
    } else {
        scope.opening(text, from, open, close)
    }
}

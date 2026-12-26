//! ファイルの中の検索（`/`・`n`・`*`）。
//!
//! 大きなファイルや重い書き方でも固まらないよう、行の区切りで少しずつ調べ、時間の上限で止める。

use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::motion::Class;
use super::pattern::{Pattern, PatternError};
use super::text::{line_end, line_start, next_char, on_char};

/// 1 度の検索にかける時間の上限。
pub const TIME_LIMIT: Duration = Duration::from_millis(500);
/// 1 度に調べる長さ。時間は、この区切りごとに確かめる。
const CHUNK: usize = 16 * 1024;

#[derive(Clone, Debug)]
pub struct Search {
    pub pattern: Rc<Pattern>,
    forward: bool,
}

/// 時間の上限までに見つからなかった。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooSlow;

impl Search {
    pub fn new(pattern: Rc<Pattern>, forward: bool) -> Self {
        Self { pattern, forward }
    }

    /// カーソルの所か、行の中で後ろの最初の語を探す。大文字と小文字を区別する。
    pub fn word_at(text: &str, at: usize, forward: bool) -> Result<Option<Self>, PatternError> {
        let Some(range) = word_range(text, at) else {
            return Ok(None);
        };
        let mut source = String::from(r"\<");
        for char in text[range].chars() {
            if r"\/.*$^~[]".contains(char) {
                source.push('\\');
            }
            source.push(char);
        }
        source.push_str(r"\>");
        let pattern = Rc::new(Pattern::parse(&source, Some(false))?);
        Ok(Some(Self { pattern, forward }))
    }

    /// `at` から `times` 個目に見つかる位置。端まで来たら、反対の端から続ける。
    pub fn find(
        &self,
        text: &str,
        at: usize,
        reverse: bool,
        times: usize,
        limit: Duration,
    ) -> Result<Option<Range<usize>>, TooSlow> {
        let finder = Finder::new(&self.pattern, text, limit);
        let mut found: Option<Range<usize>> = None;
        for _ in 0..times {
            let from = found.as_ref().map_or(at, |range| range.start);
            let next = if self.forward == reverse {
                match finder.before(from)? {
                    Some(range) => Some(range),
                    None => finder.before(text.len() + 1)?,
                }
            } else {
                finder.after(from)?
            };
            if next.is_none() || next == found {
                return Ok(next);
            }
            found = next;
        }
        Ok(found)
    }
}

/// 時間の上限のある検索。
pub struct Finder<'a> {
    pattern: &'a Pattern,
    text: &'a str,
    deadline: Instant,
}

impl<'a> Finder<'a> {
    pub fn new(pattern: &'a Pattern, text: &'a str, limit: Duration) -> Self {
        Self {
            pattern,
            text,
            deadline: Instant::now() + limit,
        }
    }

    fn check(&self) -> Result<(), TooSlow> {
        if Instant::now() > self.deadline {
            Err(TooSlow)
        } else {
            Ok(())
        }
    }

    fn check_spanning(&self) -> Result<(), TooSlow> {
        if self.text.len() > self.pattern.reach {
            Err(TooSlow)
        } else {
            self.check()
        }
    }

    /// 区切りは行の途中に置けないので、長い行では、区切りも長くなる。
    fn check_length(&self, length: usize) -> Result<(), TooSlow> {
        if length > self.pattern.reach {
            Err(TooSlow)
        } else {
            Ok(())
        }
    }

    /// カーソルが `at` にあるときの、次の一致。終わりまでなければ、先頭から探す。
    fn after(&self, at: usize) -> Result<Option<Range<usize>>, TooSlow> {
        let mut from = next_char(self.text, at);
        while from > at {
            let Some(found) = self.next(from)? else {
                break;
            };
            // 行の終わりでの一致は、カーソルが最後の文字に載るので、同じ所を見つけ続けないようにする。
            if on_char(self.text, found.start) > at {
                return Ok(Some(found));
            }
            let next = next_char(self.text, found.start);
            if next == found.start {
                break;
            }
            from = next;
        }
        self.next(0)
    }

    /// `from` 以降で始まる、最初の一致。
    pub fn next(&self, from: usize) -> Result<Option<Range<usize>>, TooSlow> {
        let regex = &self.pattern.regex;
        if self.pattern.spans_lines {
            self.check_spanning()?;
            return Ok(regex.find_at(self.text, from).map(|found| found.range()));
        }
        let (mut start, mut from) = (line_start(self.text, from), from);
        loop {
            self.check()?;
            let end = self.chunk_end(start.max(from));
            self.check_length(end - start)?;
            if let Some(found) = regex.find_at(&self.text[start..end], from - start) {
                return Ok(Some(start + found.start()..start + found.end()));
            }
            // 最後の改行の後ろは、行に数えない。
            if end + 1 >= self.text.len() {
                return Ok(None);
            }
            start = end + 1;
            from = start;
        }
    }

    /// `from` を含む行から [`CHUNK`] ほど先の、行の終わり。
    fn chunk_end(&self, from: usize) -> usize {
        let mut end = (from + CHUNK).min(self.text.len());
        while !self.text.is_char_boundary(end) {
            end += 1;
        }
        let rest = &self.text[end..];
        rest.find('\n').map_or(self.text.len(), |ix| end + ix)
    }

    /// `before` より前で始まる、最後の一致。
    fn before(&self, before: usize) -> Result<Option<Range<usize>>, TooSlow> {
        let regex = &self.pattern.regex;
        if self.pattern.spans_lines {
            self.check_spanning()?;
            let mut last = None;
            for found in regex.find_iter(self.text) {
                if found.start() >= before {
                    break;
                }
                self.check()?;
                last = Some(found.range());
            }
            return Ok(last);
        }
        let mut end = line_end(self.text, before.min(self.text.len()));
        loop {
            let mut start = end.saturating_sub(CHUNK);
            while !self.text.is_char_boundary(start) {
                start -= 1;
            }
            start = line_start(self.text, start);
            self.check_length(end - start)?;
            let mut last = None;
            for found in regex.find_iter(&self.text[start..end]) {
                if start + found.start() >= before {
                    break;
                }
                self.check()?;
                last = Some(start + found.start()..start + found.end());
            }
            // 最後の改行の後ろは、行に数えない。
            let last =
                last.filter(|range| range.start < self.text.len() || !self.text.ends_with('\n'));
            if last.is_some() || start == 0 {
                return Ok(last);
            }
            self.check()?;
            end = start - 1;
        }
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

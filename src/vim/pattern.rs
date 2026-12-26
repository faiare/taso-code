//! vim の書き方の正規表現を、`regex` のものに直す。
//!
//! 行をまたぐのは、`\n` か `\_` を書いたときだけにする。ほかの書き方は行の中だけを見ればよいので、
//! 大きなファイルを少しずつ調べて、時間がかかりすぎたら止められる。

use std::iter::Peekable;
use std::ops::Range;
use std::str::Chars;

use regex::{Regex, RegexBuilder};

/// 組み立てた正規表現の大きさの上限（バイト）。探す時間は、これと本文の長さの積に比例する。
const SIZE_LIMIT: usize = 256 * 1024;
/// 小さいとみなす、組み立てた正規表現の大きさ。
const SMALL_SIZE: usize = 16 * 1024;

#[derive(Debug)]
pub struct Pattern {
    source: String,
    pub regex: Regex,
    /// 一致が行をまたぎうるか。
    pub spans_lines: bool,
    /// 途中で止められない 1 度の検索で、調べてよい長さ（バイト）。書き方によっては 1 文字ごとに
    /// パターンの大きさだけの手間がかかるので、大きいものほど短くする。
    pub reach: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    /// 使えない書き方。
    Unsupported(String),
    Invalid,
    TooComplex,
}

impl Pattern {
    /// `ignore_case` が `None` なら、大文字を打っていないときに大文字と小文字を区別しない。
    pub fn parse(source: &str, ignore_case: Option<bool>) -> Result<Self, PatternError> {
        let mut translator = Translator {
            chars: source.chars().peekable(),
            magic: Magic::Usual,
            regex: String::new(),
            has_uppercase: false,
            ignore_case,
            spans_lines: false,
            at_start: true,
            last: None,
            marks: 0,
        };
        translator.run()?;
        let ignore_case = translator.ignore_case.unwrap_or(!translator.has_uppercase);
        let build = |size_limit| {
            RegexBuilder::new(&translator.regex)
                .multi_line(true)
                .crlf(true)
                .case_insensitive(ignore_case)
                .size_limit(size_limit)
                .dfa_size_limit(4 * SIZE_LIMIT)
                .build()
        };
        let (regex, reach) = match build(SMALL_SIZE) {
            Ok(regex) if translator.marks == 0 => (Ok(regex), usize::MAX),
            Ok(regex) => (Ok(regex), 2 * 1024 * 1024),
            Err(_) => (build(SIZE_LIMIT), 64 * 1024),
        };
        let regex = regex.map_err(|error| match error {
            regex::Error::CompiledTooBig(_) => PatternError::TooComplex,
            _ => PatternError::Invalid,
        })?;
        Ok(Self {
            source: source.to_owned(),
            regex,
            spans_lines: translator.spans_lines,
            reach,
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// `text` の中で一致する所を、`limit` 個まで。空の一致は含めない。
    pub fn matches(&self, text: &str, limit: usize) -> Vec<Range<usize>> {
        self.regex
            .find_iter(text)
            .map(|found| found.range())
            .filter(|range| !range.is_empty())
            .take(limit)
            .collect()
    }
}

/// 記号のうち、`\` を付けずに特別な意味を持つものの範囲。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Magic {
    /// `\v`。すべての記号。
    Very,
    /// 既定（`\m`）。`^ $ . * [ ~`。
    Usual,
    /// `\M`。`^ $`。
    No,
    /// `\V`。先頭の `^` と末尾の `$` だけ。
    VeryNo,
}

struct Translator<'a> {
    chars: Peekable<Chars<'a>>,
    magic: Magic,
    regex: String,
    has_uppercase: bool,
    ignore_case: Option<bool>,
    spans_lines: bool,
    /// 選択肢の先頭か。`^` と `*` の意味が変わる。
    at_start: bool,
    /// 最後に書いたそのままの文字。
    last: Option<char>,
    /// そのままの文字でないものの数。
    marks: usize,
}

impl Translator<'_> {
    fn run(&mut self) -> Result<(), PatternError> {
        while let Some(char) = self.chars.next() {
            if char != '\\' {
                self.symbol(char, false)?;
                continue;
            }
            let Some(char) = self.chars.next() else {
                self.literal('\\');
                break;
            };
            if char.is_ascii_alphanumeric() || char == '_' {
                self.escape(char)?;
            } else {
                self.symbol(char, true)?;
            }
        }
        Ok(())
    }

    fn is_special(&self, char: char, escaped: bool) -> bool {
        match char {
            '^' | '$' => !escaped,
            '.' | '*' | '[' => escaped != matches!(self.magic, Magic::Very | Magic::Usual),
            '(' | ')' | '|' | '+' | '?' | '=' | '{' | '<' | '>' | '@' | '%' | '&' => {
                escaped != (self.magic == Magic::Very)
            }
            _ => false,
        }
    }

    fn literal(&mut self, char: char) {
        self.has_uppercase |= char.is_uppercase();
        self.regex
            .push_str(&regex::escape(char.encode_utf8(&mut [0; 4])));
        self.at_start = false;
        self.last = Some(char);
    }

    fn push(&mut self, regex: &str) {
        self.regex.push_str(regex);
        self.marks += 1;
        self.at_start = false;
        self.last = None;
    }

    fn symbol(&mut self, char: char, escaped: bool) -> Result<(), PatternError> {
        if !self.is_special(char, escaped) {
            self.literal(char);
            return Ok(());
        }
        match char {
            '^' if self.at_start || self.magic == Magic::Very => {
                self.push("^");
                self.at_start = true;
            }
            '$' if self.is_at_end() || self.magic == Magic::Very => self.push("$"),
            '^' | '$' => self.literal(char),
            '*' if self.at_start => self.literal(char),
            '.' | '*' | '+' => self.push(char.encode_utf8(&mut [0; 4])),
            '?' | '=' => self.push("?"),
            '(' | '|' => {
                self.push(char.encode_utf8(&mut [0; 4]));
                self.at_start = true;
            }
            ')' => self.push(")"),
            '%' if self.next_is_open() => {
                self.push("(?:");
                self.at_start = true;
            }
            '{' => self.repeat()?,
            // 語の境目。日本語などは ASCII の語の文字ではないので、境目を求めない。
            '<' => {
                if self.chars.peek().is_none_or(char::is_ascii) {
                    self.push(r"(?-u:\b{start})");
                }
            }
            '>' => {
                if self.last.is_none_or(|last| last.is_ascii()) {
                    self.push(r"(?-u:\b{end})");
                }
            }
            '[' => self.class(false),
            _ => {
                let mark = if escaped { "\\" } else { "" };
                let next = self.chars.peek().copied().map(String::from);
                let next = next.unwrap_or_default();
                return Err(PatternError::Unsupported(format!("{mark}{char}{next}")));
            }
        }
        Ok(())
    }

    /// `%` の後の `(` を読む。
    fn next_is_open(&mut self) -> bool {
        // `\%(` でも `\v%(` でも、`(` に `\` は付かない。
        self.chars.next_if_eq(&'(').is_some()
    }

    /// 選択肢か組の終わりか。
    fn is_at_end(&self) -> bool {
        let mut rest = self.chars.clone();
        match rest.next() {
            None => true,
            Some('\\') => matches!(rest.next(), Some('|' | ')' | 'n' | '&')),
            Some(_) => false,
        }
    }

    /// `{n,m}`。`{-` で始まれば、短いほうを優先する。
    fn repeat(&mut self) -> Result<(), PatternError> {
        let mut inside = String::new();
        loop {
            match self.chars.next() {
                Some('}') => break,
                Some('\\') if self.chars.peek() == Some(&'}') => {}
                Some(char) => inside.push(char),
                None => return Err(PatternError::Invalid),
            }
        }
        let (body, lazy) = match inside.strip_prefix('-') {
            Some(body) => (body, "?"),
            None => (&*inside, ""),
        };
        let is_number = |text: &str| text.chars().all(|char| char.is_ascii_digit());
        let bounds = match body.split_once(',') {
            _ if body.is_empty() || body == "," => "*".to_owned(),
            Some((min, max)) if is_number(min) && is_number(max) => {
                format!("{{{},{max}}}", if min.is_empty() { "0" } else { min })
            }
            None if is_number(body) => format!("{{{body}}}"),
            _ => return Err(PatternError::Invalid),
        };
        self.push(&format!("{bounds}{lazy}"));
        Ok(())
    }

    /// `[` の後。閉じていなければ、`[` をそのままの文字にする。
    fn class(&mut self, with_line_break: bool) {
        let before = self.chars.clone();
        let mut class = String::from("[");
        let is_negated = self.chars.next_if_eq(&'^').is_some();
        if is_negated {
            class.push('^');
        }
        let mut is_first = true;
        let mut has_uppercase = false;
        loop {
            let Some(char) = self.chars.next() else {
                self.chars = before;
                self.literal('[');
                return;
            };
            match char {
                ']' if !is_first => break,
                '[' if self.chars.peek() == Some(&':') => {
                    let rest: String = self.chars.clone().collect();
                    let Some(end) = rest.find(":]") else {
                        class.push_str(r"\[");
                        continue;
                    };
                    class.push('[');
                    class.push_str(&rest[..end + 2]);
                    self.chars.nth(rest[..end + 2].chars().count() - 1);
                }
                '\\' => match self.chars.next_if(|next| "etrn\\]^-".contains(*next)) {
                    Some('e') => class.push_str(r"\x1b"),
                    Some('n') => {
                        class.push_str(r"\n");
                        self.spans_lines = true;
                    }
                    Some(letter @ ('t' | 'r')) => class.extend(['\\', letter]),
                    Some(mark) => class.extend(['\\', mark]),
                    None => class.push_str(r"\\"),
                },
                '-' if is_first || self.chars.peek() == Some(&']') => class.push_str(r"\-"),
                '-' => class.push('-'),
                char => {
                    has_uppercase |= char.is_uppercase();
                    if char.is_ascii_punctuation() {
                        class.push('\\');
                    }
                    class.push(char);
                }
            }
            is_first = false;
        }
        self.has_uppercase |= has_uppercase;
        if with_line_break && !is_negated {
            class.push_str(r"\n");
        } else if is_negated && !with_line_break {
            class.push_str(r"\r\n");
        }
        class.push(']');
        self.push(&class);
    }

    /// `\` と英数字。
    fn escape(&mut self, char: char) -> Result<(), PatternError> {
        match char {
            'c' => self.ignore_case = Some(true),
            'C' => self.ignore_case = Some(false),
            'v' => self.magic = Magic::Very,
            'm' => self.magic = Magic::Usual,
            'M' => self.magic = Magic::No,
            'V' => self.magic = Magic::VeryNo,
            't' => self.push(r"\t"),
            'r' => self.push(r"\r"),
            'e' => self.push(r"\x1b"),
            'n' => {
                self.push(r"\r?\n");
                self.at_start = true;
                self.spans_lines = true;
            }
            '_' => {
                self.spans_lines = true;
                match self.chars.next() {
                    Some('.') => self.push("(?s:.)"),
                    Some('[') => self.class(true),
                    Some(letter) if named_class(letter).is_some() => {
                        let class = named_class(letter).unwrap_or_default();
                        self.push(&format!(r"(?:{class}|\r?\n)"));
                    }
                    next => {
                        let next = next.map_or_default(String::from);
                        return Err(PatternError::Unsupported(format!("\\_{next}")));
                    }
                }
            }
            letter => {
                let Some(class) = named_class(letter) else {
                    // `\zs` のように、次の文字まで見せる。
                    let next = self.chars.next_if(|_| letter == 'z');
                    let next = next.map_or_default(String::from);
                    return Err(PatternError::Unsupported(format!("\\{letter}{next}")));
                };
                self.push(class);
            }
        }
        Ok(())
    }
}

/// `\d` などの文字の種類。ASCII だけを見て、改行は含めない。
fn named_class(letter: char) -> Option<&'static str> {
    Some(match letter {
        'd' => "[0-9]",
        'D' => r"[^0-9\r\n]",
        'w' => "[0-9A-Za-z_]",
        'W' => r"[^0-9A-Za-z_\r\n]",
        's' => r"[ \t]",
        'S' => r"[^ \t\r\n]",
        'a' => "[A-Za-z]",
        'A' => r"[^A-Za-z\r\n]",
        'l' => "(?-i:[a-z])",
        'L' => r"(?-i:[^a-z\r\n])",
        'u' => "(?-i:[A-Z])",
        'U' => r"(?-i:[^A-Z\r\n])",
        'x' => "[0-9A-Fa-f]",
        'X' => r"[^0-9A-Fa-f\r\n]",
        'o' => "[0-7]",
        'O' => r"[^0-7\r\n]",
        'h' => "[A-Za-z_]",
        'H' => r"[^A-Za-z_\r\n]",
        // 名前に使う文字。日本語なども含める。
        'i' | 'k' => r"[0-9A-Za-z_[^\x00-\x7f]]",
        'I' | 'K' => r"[A-Za-z_[^\x00-\x7f]]",
        _ => return None,
    })
}

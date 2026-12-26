//! 括弧の対応と、文字列・コメントの中かどうかだけを追う、簡単な読み取り。
//!
//! 書きかけのコードを読むので、構文木は使わない（閉じていない括弧の後ろが、誤りとして
//! まとめられてしまう）。

use std::ops::Range;

/// 文字列とコメントの書き方が同じ言語のまとまり。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Rust,
    /// JavaScript と TypeScript。
    Script,
    Php,
    Css,
    Json,
    C,
    Cpp,
    /// Java・C#・Dart。
    Java,
    /// 文の終わりに `;` を書かない、Kotlin と Swift。
    Kotlin,
}

impl Family {
    pub fn of(language: &str) -> Option<Self> {
        Some(match language {
            "rust" => Self::Rust,
            "typescript" | "tsx" | "javascript" => Self::Script,
            "php" => Self::Php,
            "css" => Self::Css,
            "json" => Self::Json,
            "c" => Self::C,
            "cpp" => Self::Cpp,
            "java" | "csharp" | "dart" => Self::Java,
            "kotlin" | "swift" => Self::Kotlin,
            _ => return None,
        })
    }

    fn is_quote(self, ch: char) -> bool {
        match self {
            Self::Rust | Self::Json => ch == '"',
            Self::Script => matches!(ch, '"' | '\'' | '`'),
            Self::Php | Self::Css | Self::C | Self::Cpp | Self::Java | Self::Kotlin => {
                matches!(ch, '"' | '\'')
            }
        }
    }

    /// `quote` で始まる文字列が、行をまたげるか。
    fn spans_lines(self, quote: char) -> bool {
        match self {
            Self::Rust | Self::Php => true,
            Self::Script => quote == '`',
            Self::Css | Self::Json | Self::C | Self::Cpp | Self::Java | Self::Kotlin => false,
        }
    }

    /// `"""` で囲む、行をまたぐ文字列があるか。
    fn has_text_blocks(self) -> bool {
        matches!(self, Self::Java | Self::Kotlin)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Code,
    /// `start` の位置から始まった文字列。Rust の生文字列なら、終わりに付く `#` の数を持つ。
    String {
        quote: char,
        start: usize,
        raw: Option<usize>,
    },
    /// 引用符 3 つで囲む文字列。
    TextBlock {
        quote: char,
    },
    LineComment {
        start: usize,
    },
    BlockComment,
}

/// 読み取る書き方。
#[derive(Clone, Copy)]
enum Syntax {
    Family(Family),
    /// 書き方を決めていない言語。1 行の中で閉じる引用符と、行のコメントだけを見分ける。
    Plain {
        line_comment: Option<&'static str>,
    },
}

#[derive(Clone)]
pub struct Scanner {
    syntax: Syntax,
    pub state: State,
    /// 閉じていない括弧の位置と文字。
    pub open: Vec<(usize, char)>,
}

pub fn closer(open: char) -> char {
    match open {
        '(' => ')',
        '[' => ']',
        _ => '}',
    }
}

impl Scanner {
    pub fn new(family: Family) -> Self {
        Self::with_syntax(Syntax::Family(family))
    }

    /// [`Family`] のない言語を、緩く読む。`line_comment` は行のコメントの始まり。
    pub fn plain(line_comment: Option<&'static str>) -> Self {
        Self::with_syntax(Syntax::Plain { line_comment })
    }

    fn with_syntax(syntax: Syntax) -> Self {
        Self {
            syntax,
            state: State::Code,
            open: Vec::new(),
        }
    }

    /// `text` の `range` を読み進める。
    pub fn advance(&mut self, text: &str, range: Range<usize>) {
        let mut at = range.start;
        while let Some(ch) = text[at..range.end].chars().next() {
            at += self.step(text, at, ch);
        }
    }

    /// `at` の文字 `ch` を読み、読んだ長さ（バイト）を返す。
    pub fn step(&mut self, text: &str, at: usize, ch: char) -> usize {
        let rest = &text[at..];
        match self.state {
            State::Code => {
                return match self.syntax {
                    Syntax::Family(family) => self.step_code(family, rest, at, ch),
                    Syntax::Plain { line_comment } => {
                        self.step_plain(line_comment, &text[..at], rest, ch)
                    }
                };
            }
            State::LineComment { .. } => {
                if ch == '\n' {
                    self.state = State::Code;
                }
            }
            State::BlockComment => {
                if rest.starts_with("*/") {
                    self.state = State::Code;
                    return 2;
                }
            }
            State::TextBlock { quote } => {
                if ch == '\\' {
                    return 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                }
                if starts_with_three(rest, quote) {
                    self.state = State::Code;
                    return 3;
                }
            }
            State::String {
                quote,
                raw: Some(hashes),
                ..
            } => {
                let end = rest[ch.len_utf8()..].bytes().take_while(|b| *b == b'#');
                if ch == quote && end.count() >= hashes {
                    self.state = State::Code;
                    return 1 + hashes;
                }
            }
            State::String { quote, .. } => {
                if ch == '\\' {
                    // 行の終わりの `\` は、次の行も読むので飛ばさない。
                    let next = rest[1..].chars().next().filter(|next| *next != '\n');
                    return 1 + next.map_or(0, char::len_utf8);
                }
                if ch == quote || (ch == '\n' && !self.spans_lines(quote)) {
                    self.state = State::Code;
                }
            }
        }
        ch.len_utf8()
    }

    fn spans_lines(&self, quote: char) -> bool {
        matches!(self.syntax, Syntax::Family(family) if family.spans_lines(quote))
    }

    fn step_plain(
        &mut self,
        line_comment: Option<&str>,
        before: &str,
        rest: &str,
        ch: char,
    ) -> usize {
        let at = before.len();
        // `https://` や `$#` の途中を、コメントの始まりと取り違えない。
        if line_comment.is_some_and(|mark| rest.starts_with(mark))
            && !before.ends_with(|ch: char| !ch.is_whitespace())
        {
            self.state = State::LineComment { start: at };
            return ch.len_utf8();
        }
        // `don't` の `'` は引用符でない。
        let is_quote = matches!(ch, '"' | '`')
            || (ch == '\'' && !before.ends_with(|ch: char| ch.is_alphanumeric()));
        if is_quote
            && rest[1..]
                .find([ch, '\n'])
                .is_some_and(|ix| rest[1 + ix..].starts_with(ch))
        {
            self.state = State::String {
                quote: ch,
                start: at,
                raw: None,
            };
            return 1;
        }
        self.step_bracket_or_word(rest, at, ch)
    }

    fn step_code(&mut self, family: Family, rest: &str, at: usize, ch: char) -> usize {
        let line_comment = (family != Family::Css && rest.starts_with("//"))
            || (family == Family::Php && ch == '#' && !rest.starts_with("#["));
        if line_comment {
            self.state = State::LineComment { start: at };
        } else if rest.starts_with("/*") {
            self.state = State::BlockComment;
            return 2;
        } else if family == Family::Rust && ch == '\'' {
            return char_literal(rest);
        } else if family == Family::Rust
            && let Some(hashes) = raw_string(rest)
        {
            self.state = State::String {
                quote: '"',
                start: at,
                raw: Some(hashes),
            };
            return 2 + hashes;
        } else if family.has_text_blocks()
            && matches!(ch, '"' | '\'')
            && starts_with_three(rest, ch)
        {
            self.state = State::TextBlock { quote: ch };
            return 3;
        } else if family.is_quote(ch) {
            self.state = State::String {
                quote: ch,
                start: at,
                raw: None,
            };
        } else {
            return self.step_bracket_or_word(rest, at, ch);
        }
        ch.len_utf8()
    }

    fn step_bracket_or_word(&mut self, rest: &str, at: usize, ch: char) -> usize {
        if matches!(ch, '(' | '[' | '{') {
            self.open.push((at, ch));
        } else if matches!(ch, ')' | ']' | '}') {
            // 対応しない括弧の始まりは、閉じ忘れとして捨てる。
            if let Some(ix) = self.open.iter().rposition(|(_, open)| closer(*open) == ch) {
                self.open.truncate(ix);
            }
        }
        if ch.is_alphanumeric() || ch == '_' {
            // 名前の終わりの `r` を、生文字列の始まりと取り違えないよう、語はまとめて読む。
            return rest
                .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .unwrap_or(rest.len());
        }
        ch.len_utf8()
    }
}

fn starts_with_three(rest: &str, quote: char) -> bool {
    rest.chars().take(3).filter(|ch| *ch == quote).count() == 3
}

/// `'` で始まる Rust の文字の長さ。ライフタイムなら 1。
fn char_literal(rest: &str) -> usize {
    let mut chars = rest.char_indices().skip(1);
    match chars.next() {
        Some((_, '\\')) => rest[3.min(rest.len())..]
            .find(['\'', '\n'])
            .filter(|ix| rest[3 + ix..].starts_with('\''))
            .map_or(1, |ix| 3 + ix + 1),
        Some(_) => match chars.next() {
            Some((ix, '\'')) => ix + 1,
            _ => 1,
        },
        None => 1,
    }
}

/// `rest` が Rust の生文字列（`r"`・`r#"`）で始まれば、`#` の数。
fn raw_string(rest: &str) -> Option<usize> {
    let rest = rest.strip_prefix('r')?;
    let body = rest.trim_start_matches('#');
    body.starts_with('"').then_some(rest.len() - body.len())
}

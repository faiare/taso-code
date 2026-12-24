//! 正規表現の一致した部分（`$1` など）の取り出し。
//!
//! 検索は `git grep` の PCRE2 が行うが、一致した部分までは教えてくれない。ここでは `regex` で同じ
//! 場所を一致させ直し、`git` の答えと範囲が合うときだけ使う。範囲が同じでも部分だけが食い違いうる
//! 書き方（方言の違い）は、先に断る。

use std::ops::Range;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use regex_syntax::ast::parse::Parser;
use regex_syntax::ast::{
    self, AssertionKind, Ast, ClassPerl, ClassPerlKind, ClassSetItem, ClassUnicodeKind, ErrorKind,
    Flag, Flags, FlagsItemKind, GroupKind, LiteralKind, SpecialLiteralKind,
};
use regex_syntax::hir::{Hir, HirKind};

use crate::git::GrepQuery;

/// 版によって `\w` などに入るかが違う文字（結合文字・上付きの数字など）。
static UNSETTLED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\w\p{N}\p{M}\p{Pc}\x{85}\x{180E}&&[^\p{L}\p{Nd}_]]").expect("valid pattern")
});

/// 手元で同じ一致を作れる正規表現。
pub struct Captures {
    /// `git` と PCRE2 の版によって、`\w` や `\d` に日本語や全角の数字が入るかが違う。
    /// ありうる読み方をすべて持つ。
    readings: Vec<Regex>,
    /// `\w`・`\b` などを使っているか。
    uses_word_classes: bool,
    /// 括弧の数。
    groups: usize,
}

/// 手元で同じ一致を作れない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    LookAround,
    Backreference,
    /// 空の文にも一致するものを繰り返している。
    RepeatedEmpty,
    /// ほかの、検索と同じ読み方ができない書き方。
    Syntax,
}

/// 1 つの一致を、手元で確かめた結果。
#[derive(Debug, PartialEq, Eq)]
pub enum Check {
    /// 同じ範囲に一致した。`$0` から順の、それぞれの範囲。
    Same(Vec<Option<Range<usize>>>),
    /// 同じ範囲に一致しなかった。
    Different,
    /// 読み方が 1 つに決まらない。
    Unsure,
}

impl Captures {
    /// 手元で同じ一致を作れなければ、その理由を返す。
    pub fn new(query: &GrepQuery) -> Result<Self, Unreadable> {
        let pattern = &query.text;
        let ast = Parser::new()
            .parse(pattern)
            .map_err(|error| match error.kind() {
                ErrorKind::UnsupportedLookAround => Unreadable::LookAround,
                ErrorKind::UnsupportedBackreference => Unreadable::Backreference,
                _ => Unreadable::Syntax,
            })?;
        let found = ast::visit(
            &ast,
            Visitor {
                pattern,
                found: Found::default(),
            },
        )
        .map_err(|Unsupported| Unreadable::Syntax)?;
        let hir = regex_syntax::hir::translate::Translator::new()
            .translate(pattern, &ast)
            .map_err(|_| Unreadable::Syntax)?;
        if repeats_empty(&hir) {
            return Err(Unreadable::RepeatedEmpty);
        }
        let build = |pattern: &str| {
            RegexBuilder::new(pattern)
                .case_insensitive(!query.case_sensitive)
                .build()
                .map_err(|_| Unreadable::Syntax)
        };
        let mut readings = vec![build(pattern)?];
        if !found.word_classes.is_empty() {
            readings.push(build(&found.in_ascii(pattern, |_| true))?);
            readings.push(build(&found.in_ascii(pattern, |class| class.is_digit))?);
        }
        if readings
            .iter()
            .any(|regex| regex.captures_len() != found.groups + 1)
        {
            return Err(Unreadable::Syntax);
        }
        Ok(Self {
            readings,
            uses_word_classes: !found.word_classes.is_empty(),
            groups: found.groups,
        })
    }

    pub fn groups(&self) -> usize {
        self.groups
    }

    /// `line` の `range` に `git` が見つけた一致を確かめる。
    pub fn check(&self, line: &str, range: &Range<usize>) -> Check {
        if self.uses_word_classes && UNSETTLED.is_match(line) {
            return Check::Unsure;
        }
        let mut agreed = self.readings.iter().filter_map(|regex| {
            let captures = regex.captures_at(line, range.start)?;
            let groups: Vec<_> = captures
                .iter()
                .map(|group| group.map(|group| group.range()))
                .collect();
            (groups.first()?.as_ref() == Some(range)).then_some(groups)
        });
        match agreed.next() {
            None => Check::Different,
            Some(groups) if agreed.all(|other| other == groups) => Check::Same(groups),
            Some(_) => Check::Unsure,
        }
    }
}

/// 空の文にも一致するものを 2 度以上繰り返しているか。どこで繰り返しをやめるかが、実装で違う。
fn repeats_empty(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Repetition(repetition) => {
            (repetition.max != Some(1) && repetition.sub.properties().minimum_len() == Some(0))
                || repeats_empty(&repetition.sub)
        }
        HirKind::Capture(capture) => repeats_empty(&capture.sub),
        HirKind::Concat(parts) | HirKind::Alternation(parts) => parts.iter().any(repeats_empty),
        HirKind::Empty | HirKind::Literal(_) | HirKind::Class(_) | HirKind::Look(_) => false,
    }
}

struct Unsupported;

/// `\w`・`\d`・`\b` など、日本語を含めるかが版で違うもの。
struct WordClass {
    range: Range<usize>,
    /// ASCII だけを見る書き方。
    ascii: &'static str,
    is_digit: bool,
}

#[derive(Default)]
struct Found {
    groups: usize,
    /// 出てくる順に並ぶ。
    word_classes: Vec<WordClass>,
}

impl Found {
    /// `chosen` の選んだものを、ASCII だけを見る書き方に替えた正規表現。
    fn in_ascii(&self, pattern: &str, chosen: impl Fn(&WordClass) -> bool) -> String {
        let mut result = String::with_capacity(pattern.len());
        let mut copied = 0;
        for class in self.word_classes.iter().filter(|class| chosen(class)) {
            result.push_str(&pattern[copied..class.range.start]);
            result.push_str(class.ascii);
            copied = class.range.end;
        }
        result.push_str(&pattern[copied..]);
        result
    }
}

/// PCRE2 と読み方の違う書き方を断りながら、[`Found`] を集める。
struct Visitor<'a> {
    pattern: &'a str,
    found: Found,
}

impl Visitor<'_> {
    fn add_perl(&mut self, class: &ClassPerl) {
        let ascii = match (&class.kind, class.negated) {
            (ClassPerlKind::Digit, false) => "[0-9]",
            (ClassPerlKind::Digit, true) => "[^0-9]",
            (ClassPerlKind::Space, false) => r"[\t\n\x0B\f\r\x20]",
            (ClassPerlKind::Space, true) => r"[^\t\n\x0B\f\r\x20]",
            (ClassPerlKind::Word, false) => "[0-9A-Za-z_]",
            (ClassPerlKind::Word, true) => "[^0-9A-Za-z_]",
        };
        self.found.word_classes.push(WordClass {
            range: class.span.start.offset..class.span.end.offset,
            ascii,
            is_digit: class.kind == ClassPerlKind::Digit,
        });
    }

    fn check_flags(flags: &Flags) -> Result<(), Unsupported> {
        let same = flags.items.iter().all(|item| {
            matches!(
                item.kind,
                FlagsItemKind::Negation
                    | FlagsItemKind::Flag(
                        Flag::CaseInsensitive | Flag::MultiLine | Flag::DotMatchesNewLine
                    )
            )
        });
        same.then_some(()).ok_or(Unsupported)
    }

    /// `\v` は、PCRE2 では縦の空白すべてを指す。
    fn check_literal(kind: &LiteralKind) -> Result<(), Unsupported> {
        if *kind == LiteralKind::Special(SpecialLiteralKind::VerticalTab) {
            Err(Unsupported)
        } else {
            Ok(())
        }
    }

    /// 文字の種類のうち、大文字・小文字の区別に左右されないものだけを使う。文字体系（`\p{Han}`
    /// など）は、含む文字が違う。
    fn check_unicode(kind: &ClassUnicodeKind) -> Result<(), Unsupported> {
        let same = match kind {
            ClassUnicodeKind::OneLetter(letter) => "LMNPSZ".contains(*letter),
            ClassUnicodeKind::Named(name) => {
                matches!(name.as_str(), "L" | "M" | "N" | "P" | "S" | "Z" | "Nd")
            }
            ClassUnicodeKind::NamedValue { .. } => false,
        };
        same.then_some(()).ok_or(Unsupported)
    }
}

impl ast::Visitor for Visitor<'_> {
    type Output = Found;
    type Err = Unsupported;

    fn finish(self) -> Result<Found, Unsupported> {
        Ok(self.found)
    }

    fn visit_pre(&mut self, ast: &Ast) -> Result<(), Unsupported> {
        match ast {
            // 途中で切り替えると、`|` の先のどこまで効くかが違う。
            Ast::Flags(set) if set.span.start.offset > 0 => Err(Unsupported),
            Ast::Flags(set) => Self::check_flags(&set.flags),
            Ast::Literal(literal) => Self::check_literal(&literal.kind),
            Ast::Assertion(assertion) => match assertion.kind {
                AssertionKind::StartLine
                | AssertionKind::EndLine
                | AssertionKind::StartText
                | AssertionKind::EndText => Ok(()),
                AssertionKind::WordBoundary | AssertionKind::NotWordBoundary => {
                    let is_boundary = assertion.kind == AssertionKind::WordBoundary;
                    self.found.word_classes.push(WordClass {
                        range: assertion.span.start.offset..assertion.span.end.offset,
                        ascii: if is_boundary {
                            r"(?-u:\b)"
                        } else {
                            r"(?-u:\B)"
                        },
                        is_digit: false,
                    });
                    Ok(())
                }
                // `\<` は PCRE2 ではただの `<`。
                _ => Err(Unsupported),
            },
            Ast::ClassUnicode(class) => Self::check_unicode(&class.kind),
            Ast::ClassPerl(class) => {
                self.add_perl(class);
                Ok(())
            }
            Ast::Repetition(repetition) => {
                let op = &repetition.op.span;
                // `a++` は PCRE2 では戻らない繰り返し、`a{,3}` は版によってただの文字。
                if matches!(*repetition.ast, Ast::Repetition(_))
                    || self.pattern[op.start.offset..].starts_with("{,")
                {
                    return Err(Unsupported);
                }
                Ok(())
            }
            Ast::Group(group) => match &group.kind {
                GroupKind::CaptureIndex(_) | GroupKind::CaptureName { .. } => {
                    self.found.groups += 1;
                    Ok(())
                }
                GroupKind::NonCapturing(flags) => Self::check_flags(flags),
            },
            Ast::Empty(_)
            | Ast::Dot(_)
            | Ast::ClassBracketed(_)
            | Ast::Alternation(_)
            | Ast::Concat(_) => Ok(()),
        }
    }

    fn visit_class_set_item_pre(&mut self, item: &ClassSetItem) -> Result<(), Unsupported> {
        match item {
            ClassSetItem::Literal(literal) => Self::check_literal(&literal.kind),
            ClassSetItem::Range(range) => {
                Self::check_literal(&range.start.kind)?;
                Self::check_literal(&range.end.kind)
            }
            ClassSetItem::Unicode(class) => Self::check_unicode(&class.kind),
            ClassSetItem::Perl(class) => {
                self.add_perl(class);
                Ok(())
            }
            // PCRE2 では、中の `[` はただの文字。`[:alpha:]` は、日本語を含むかが違う。
            ClassSetItem::Bracketed(_) | ClassSetItem::Ascii(_) => Err(Unsupported),
            ClassSetItem::Empty(_) | ClassSetItem::Union(_) => Ok(()),
        }
    }

    /// `&&`・`--`・`~~` は、PCRE2 ではただの文字。
    fn visit_class_set_binary_op_pre(
        &mut self,
        _: &ast::ClassSetBinaryOp,
    ) -> Result<(), Unsupported> {
        Err(Unsupported)
    }
}

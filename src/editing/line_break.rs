//! 複数行にわたる文の後の改行。次の行を、最後の行でなく、文の始まりの行と同じ字下げにする。

use std::ops::Range;

use super::scanner::{Family, Scanner, State};
use super::{Edit, Piece, TextChange, indent_of, line_end, line_start};

/// `;` で終わる複数行の文の後で改行する。`region_at` は、位置の言語と、その言語の続く範囲。
///
/// すべてのカーソルが、そうした文の終わりになければ `None`（部品の、直前の行に合わせる改行に任せる）。
pub fn after_statement(
    text: &str,
    selections: &[Range<usize>],
    region_at: impl Fn(usize) -> (&'static str, Range<usize>),
) -> Option<TextChange> {
    let pieces = selections
        .iter()
        .enumerate()
        .map(|(ix, selection)| {
            let cursor = selection.end;
            let line = line_start(text, cursor)..line_end(text, cursor);
            // 打つたびにファイルを読まないよう、見ただけで違うと分かるものを先に除く。
            if !selection.is_empty()
                || !text[line.start..cursor].contains(';')
                || !text[cursor..line.end].trim().is_empty()
            {
                return None;
            }
            let (language, region) = region_at(cursor);
            let start = ended_statement(text, region.start..cursor, Family::of(language)?)?;
            let indent = indent_of(&text[line_start(text, start)..]);
            if indent.len() >= indent_of(&text[line]).len() {
                return None;
            }
            let new = format!("\n{indent}");
            let after = cursor + new.len();
            Some(Piece {
                edit: Edit {
                    range: cursor..cursor,
                    text: new,
                },
                selections: vec![(ix, after..after)],
            })
        })
        .collect::<Option<Vec<_>>>()?;
    TextChange::from_pieces(selections, pieces)
}

/// `range` の最後の行が文の終わりの `;` で終わっていれば（後ろにコメントがあってもよい）、その文の始まり。
fn ended_statement(text: &str, range: Range<usize>, family: Family) -> Option<usize> {
    let mut scanner = Scanner::new(family);
    let mut statements = Statements::new(family);
    let mut at = range.start;
    while let Some(ch) = text[at..range.end].chars().next() {
        if family == Family::Php
            && scanner.state == State::Code
            && let Some(tag) = ["<?php", "<?="]
                .into_iter()
                .find(|tag| text[at..range.end].starts_with(tag))
        {
            statements.levels.truncate(scanner.open.len());
            statements.levels.push(Level::default());
            at += tag.len();
            continue;
        }
        let was_code = scanner.state == State::Code;
        let depth = scanner.open.len();
        let length = scanner.step(text, at, ch);
        let is_comment = matches!(
            scanner.state,
            State::LineComment { .. } | State::BlockComment
        );
        if was_code && !is_comment {
            statements.read(text, at, ch, depth, &scanner);
        }
        at += length;
    }
    if !matches!(scanner.state, State::Code | State::LineComment { .. }) {
        return None;
    }
    let (start, end) = statements.ended?;
    (end >= line_start(text, range.end)).then_some(start)
}

/// 括弧の 1 つの深さで読んでいる文。
#[derive(Clone, Default)]
struct Level {
    /// 文の始まり。まだ始まっていなければ `None`。
    start: Option<usize>,
    /// 直前に閉じた `}`。後ろの行から、次の文が始まりうる。
    block_end: Option<usize>,
}

/// 文の始まりを、括弧の深さごとに追う。
struct Statements {
    family: Family,
    /// 開いている括弧の数より 1 つ多い。
    levels: Vec<Level>,
    /// 直前の語が文の終わりの `;` なら、その文の始まりと `;` の位置。
    ended: Option<(usize, usize)>,
    /// 文に含めない行（`#ifdef` など）の終わり。
    skipped_until: usize,
}

impl Statements {
    fn new(family: Family) -> Self {
        Self {
            family,
            levels: vec![Level::default()],
            ended: None,
            skipped_until: 0,
        }
    }

    /// `at` から始まるコードの 1 語を読む。`depth` は読む前の、`scanner` は読んだ後の括弧の深さを表す。
    fn read(&mut self, text: &str, at: usize, ch: char, depth: usize, scanner: &Scanner) {
        if ch.is_whitespace() {
            return;
        }
        self.ended = None;
        let open = &scanner.open;
        if open.len() < depth {
            self.levels.truncate(open.len() + 1);
            if ch == '}' {
                self.levels[open.len()].block_end = Some(at);
            }
            return;
        }
        let level = &mut self.levels[depth];
        if let Some(end) = level.block_end.take()
            && text[end..at].contains('\n')
            && !continues(ch)
        {
            level.start = None;
        }
        if ch == ';' {
            // `for (…; …)` の `;` は、文の終わりではない。
            let is_in_block = open.last().is_none_or(|(_, open)| *open == '{');
            self.ended = level
                .start
                .take()
                .filter(|_| is_in_block)
                .map(|start| (start, at));
            return;
        }
        if at < self.skipped_until {
            // 文に含めない行。
        } else if level.start.is_none() && ch == '#' && self.family != Family::Script {
            self.skipped_until = line_end(text, at);
        } else {
            let start = *level.start.get_or_insert(at);
            if ch == ':' && is_label(self.family, text, start, at) {
                level.start = None;
            }
        }
        if open.len() > depth {
            self.levels.push(Level::default());
        }
    }
}

/// `}` の次の行がこの文字で始まれば、前の文の続きか。
fn continues(ch: char) -> bool {
    matches!(
        ch,
        '.' | '?' | '-' | '+' | ':' | ',' | '=' | '|' | '&' | '/' | '%' | '<' | '>' | ';'
    )
}

/// `start` からの文が、`at` の `:` で終わるラベルか（`case 1:`・`public:`・PHP の `if (…):`）。
fn is_label(family: Family, text: &str, start: usize, at: usize) -> bool {
    if text[..at].ends_with(':') || text[at + 1..].starts_with(':') {
        return false;
    }
    let label = text[start..at].trim_end();
    let word = label
        .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .next()
        .unwrap_or_default();
    match word {
        "case" | "default" => true,
        "public" | "private" | "protected" => family == Family::Cpp,
        "else" => family == Family::Php,
        "if" | "elseif" | "for" | "foreach" | "while" | "switch" => {
            family == Family::Php && label.ends_with(')')
        }
        _ => false,
    }
}

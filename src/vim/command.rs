//! `:` のコマンド。

use std::ops::RangeInclusive;
use std::rc::Rc;

use super::pattern::Pattern;
use super::search::Search;
use super::substitute::{self, Substitution};
use super::text::{first_non_blank, line_break_end, line_end};
use super::{Message, Outcome, Shared, View, Vim, put_cursor};

/// ファイルやタブに対して、画面の側が行うコマンド。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Write,
    /// `force` なら、保存していない変更を捨てる。
    Quit {
        force: bool,
    },
    WriteQuit,
    /// 別のファイルを開く。パスは打ったまま。
    Edit {
        path: String,
    },
}

/// コマンドの名前と、省ける所までの長さ。
const NAMES: [(&str, usize); 7] = [
    ("write", 1),
    ("quit", 1),
    ("wq", 2),
    ("xit", 1),
    ("substitute", 1),
    ("nohlsearch", 3),
    ("edit", 1),
];

impl Vim {
    /// [`Outcome::AskCommand`] の答え。
    pub fn command(
        &mut self,
        input: &str,
        view: &View,
        shared: &mut Shared,
    ) -> Result<Outcome, Message> {
        let command = input.trim_start_matches([' ', ':']);
        self.forget_command();
        if command.is_empty() {
            return Ok(Outcome::Nothing);
        }
        shared.commands.add(command);
        let mut lines = Lines::new(view.text);
        let (range, rest) = self.range(command, view, &mut lines)?;
        let rest = rest.trim_start();
        if rest.is_empty() {
            let line = range.map_or(0, |range| *range.end());
            let at = self.head(view);
            self.marks.left(at);
            self.jumped = Some(at);
            self.column = None;
            let start = lines.start(line);
            return Ok(put_cursor(first_non_blank(view.text, start), view.text));
        }
        let length = rest
            .find(|char: char| !char.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let (name, arguments) = rest.split_at(length);
        let known = NAMES
            .iter()
            .find(|(known, least)| name.len() >= *least && known.starts_with(name))
            .map(|(known, _)| *known)
            .ok_or_else(|| Message::UnknownCommand(command.to_owned()))?;
        if known == "substitute" {
            let lines = range.unwrap_or_else(|| {
                let line = lines.number(self.head(view));
                line..=line
            });
            return self.substitute(arguments, lines, view, shared);
        }
        // `:w` に範囲や別の名前を渡されて、ファイル全体を元の名前で保存しない。
        if range.is_some() {
            return Err(Message::UnknownCommand(command.to_owned()));
        }
        let (force, arguments) = match arguments.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, arguments.trim()),
        };
        let command = match known {
            "edit" if !arguments.is_empty() => {
                return Ok(Outcome::Run(Command::Edit {
                    path: arguments.to_owned(),
                }));
            }
            _ if !arguments.is_empty() => {
                return Err(Message::Arguments(arguments.to_owned()));
            }
            "write" => Command::Write,
            "quit" => Command::Quit { force },
            "wq" | "xit" => Command::WriteQuit,
            "nohlsearch" => {
                shared.highlights = false;
                return Ok(Outcome::Nothing);
            }
            _ => return Err(Message::NoFileName),
        };
        Ok(Outcome::Run(command))
    }

    /// コマンドの前の行の範囲（0 から数える）と、残り。
    fn range<'a>(
        &self,
        input: &'a str,
        view: &View,
        lines: &mut Lines,
    ) -> Result<(Option<RangeInclusive<usize>>, &'a str), Message> {
        if let Some(rest) = input.strip_prefix('%') {
            return Ok((Some(0..=lines.last()), rest));
        }
        let (first, rest) = self.address(input, view, lines)?;
        let Some(rest) = rest.strip_prefix([',', ';']) else {
            return Ok((first.map(|line| line..=line), rest));
        };
        let here = lines.number(self.head(view));
        let first = first.unwrap_or(here);
        let (last, rest) = self.address(rest, view, lines)?;
        let last = last.unwrap_or(here);
        Ok((Some(first.min(last)..=first.max(last)), rest))
    }

    /// `12`・`.`・`$`・`'a` と、続く `+3`・`-1`。
    fn address<'a>(
        &self,
        input: &'a str,
        view: &View,
        lines: &mut Lines,
    ) -> Result<(Option<usize>, &'a str), Message> {
        let input = input.trim_start();
        let number = |input: &'a str| -> (Option<usize>, &'a str) {
            let length = input
                .find(|char: char| !char.is_ascii_digit())
                .unwrap_or(input.len());
            let (digits, rest) = input.split_at(length);
            let number = (!digits.is_empty()).then(|| digits.parse().unwrap_or(usize::MAX));
            (number, rest)
        };
        let mut chars = input.chars();
        let (mut line, mut rest) = match chars.next() {
            Some('.') => (Some(lines.number(self.head(view))), chars.as_str()),
            Some('$') => (Some(lines.last()), chars.as_str()),
            Some('\'') => {
                let name = chars.next().unwrap_or('\'');
                let at = self
                    .marks
                    .get(name, view.text)
                    .ok_or(Message::NoMark(name))?;
                (Some(lines.number(at)), chars.as_str())
            }
            _ => {
                let (line, rest) = number(input);
                (line.map(|line| line.saturating_sub(1)), rest)
            }
        };
        while let Some(sign) = rest.chars().next().filter(|char| "+-".contains(*char)) {
            let (by, after) = number(&rest[1..]);
            let by = by.unwrap_or(1);
            let from = line.unwrap_or_else(|| lines.number(self.head(view)));
            line = Some(if sign == '+' {
                from.saturating_add(by)
            } else {
                from.saturating_sub(by)
            });
            rest = after;
        }
        Ok((line.map(|line| line.min(lines.last())), rest))
    }

    /// `:s`。`arguments` は、名前の後ろ（`/a/b/g`）。空なら、前の置換を繰り返す。
    fn substitute(
        &mut self,
        arguments: &str,
        lines: RangeInclusive<usize>,
        view: &View,
        shared: &mut Shared,
    ) -> Result<Outcome, Message> {
        let substitution = if arguments.trim().is_empty() {
            shared.substitution.clone().ok_or(Message::NotFound)?
        } else {
            let last = shared.search.as_ref().map(|search| search.pattern.clone());
            Substitution::parse(arguments, last)?
        };
        let pattern: Rc<Pattern> = substitution.pattern.clone();
        shared.search = Some(Search::new(pattern, true));
        shared.highlights = true;
        let change = substitute::run(&substitution, lines, view.text)?;
        shared.substitution = Some(substitution);
        self.column = None;
        change.map(Outcome::Change).ok_or(Message::NotFound)
    }
}

/// 行の番号（0 から数える）と位置。最後の改行の後ろは、行に数えない。
pub struct Lines<'a> {
    text: &'a str,
    last: Option<usize>,
}

impl<'a> Lines<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, last: None }
    }

    fn number(&self, at: usize) -> usize {
        self.text[..at].matches('\n').count()
    }

    fn last(&mut self) -> usize {
        let text = self.text;
        *self.last.get_or_insert_with(|| {
            text.strip_suffix('\n')
                .unwrap_or(text)
                .matches('\n')
                .count()
        })
    }

    pub fn start(&self, line: usize) -> usize {
        let mut start = 0;
        for _ in 0..line {
            let end = line_end(self.text, start);
            let next = line_break_end(self.text, end);
            if next == end || next == self.text.len() {
                break;
            }
            start = next;
        }
        start
    }
}

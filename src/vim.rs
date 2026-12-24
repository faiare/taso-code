//! vim のモードと編集。エディタの本文・カーソル・打ったキーから、次のカーソルと変更を決める。
//!
//! 画面には依存しない。キーを受けてエディタに反映するのは `editor_tabs/vim_input.rs`。

mod motion;
mod object;
mod search;
#[cfg(test)]
mod tests;

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

use crate::editing::{Edit, TextChange, lines};
use motion::{Find, Motion, Shape};
pub use search::Search;

/// 1 度に効かせる回数の上限。打ち間違えた大きな数で固まらないようにする。
const MAX_COUNT: usize = 10_000;

/// vim が扱うキー。ほかのキーは、ふだんの割り当てに任せる。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Escape,
    Enter,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Visual {
        /// 選び始めた文字。
        anchor: usize,
        /// カーソルのある文字。選択に含まれる。
        head: usize,
        linewise: bool,
    },
}

/// 最後に消すか写した文字。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Register {
    pub text: String,
    /// 行ごと写したか。そうなら `text` は改行で終わる。
    pub linewise: bool,
}

/// 開いているファイルが共に使うもの。
#[derive(Default)]
pub struct Shared {
    pub register: Register,
    pub search: Option<Search>,
}

/// エディタのいまの状態。
pub struct View<'a> {
    pub text: &'a str,
    pub cursor: usize,
    /// 画面に入る行の数。
    pub page: usize,
    /// 1 段の字下げ。
    pub unit: &'a str,
    /// 折りたたんで見えない行（0 から数える）か。折りたたみがなければ `None`。
    pub is_hidden: Option<&'a dyn Fn(usize) -> bool>,
}

/// キーの結果、エディタに行うこと。モードは [`Vim::mode`] に入っている。
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// vim のキーではない。ふだんの割り当てに任せる。
    Pass,
    Nothing,
    /// 選択を変える。`true` なら、カーソルが前の端にある。
    Select(Range<usize>, bool),
    Change(TextChange),
    Undo(usize),
    Redo(usize),
    /// 検索する文字を尋ねる。答えは [`Vim::search`] に渡す。
    AskSearch {
        forward: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    Delete,
    Change,
    Yank,
}

/// 次の 1 文字を待っているもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prefix {
    /// `g`
    Go,
    /// `f`・`F`・`t`・`T`
    Find { forward: bool, till: bool },
    /// `r`
    Replace,
    /// `i`・`a`
    Object { around: bool },
    /// まだ扱わない命令。続く文字を、別の命令と取り違えないように捨てる。
    Unsupported,
}

/// 上下に動くときに保つ桁。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    /// 行の先頭からの文字の数。
    At(usize),
    End,
}

#[derive(Clone, Copy)]
enum Case {
    Toggle,
    Lower,
    Upper,
}

/// 操作の対象。行ごとなら、行の先頭から最後の行の終わり（改行の手前）まで。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Span {
    range: Range<usize>,
    linewise: bool,
}

/// 1 つのエディタの vim の状態。
#[derive(Default)]
pub struct Vim {
    mode: Mode,
    /// 打ちかけの数。
    count: Option<usize>,
    /// 対象を待っている操作と、その前に打った数。
    operator: Option<(Operator, Option<usize>)>,
    prefix: Option<Prefix>,
    /// いまのキーで命令が終わらず、続きを待つか。
    continues: bool,
    /// 打ちかけの命令。画面に出す。
    typed: String,
    column: Option<Column>,
    /// 最後の `f`・`t`。
    find: Option<Find>,
}

impl Vim {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// 画面に出す、モードと打ちかけの命令。
    pub fn label(&self) -> String {
        let mode = match self.mode {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual { linewise, .. } if linewise => "VISUAL LINE",
            Mode::Visual { .. } => "VISUAL",
        };
        if self.typed.is_empty() {
            mode.to_owned()
        } else {
            format!("{mode} {}", self.typed)
        }
    }

    /// vim のキーの外で選択が変わった。`selection` は、選んだ最初と最後の文字と、カーソルが前の端に
    /// あるか。選んでいなければ `None`。
    pub fn selection_changed(&mut self, selection: Option<(usize, usize, bool)>) {
        if self.mode == Mode::Insert {
            return;
        }
        self.column = None;
        self.mode = match selection {
            Some((first, last, reversed)) => Mode::Visual {
                anchor: if reversed { last } else { first },
                head: if reversed { first } else { last },
                linewise: false,
            },
            None => Mode::Normal,
        };
    }

    pub fn press(&mut self, key: Key, view: &View, shared: &mut Shared) -> Outcome {
        if self.mode == Mode::Insert {
            return self.press_in_insert(key, view);
        }
        if matches!(key, Key::Escape | Key::Ctrl('[')) {
            return self.escape(view);
        }
        self.continues = false;
        let outcome = self.interpret(key, view, shared);
        if self.continues {
            if let Key::Char(char) = key {
                self.typed.push(char);
            }
        } else if !matches!(outcome, Outcome::AskSearch { .. } | Outcome::Pass) {
            self.forget_command();
        }
        outcome
    }

    /// [`Outcome::AskSearch`] の答え。見つからなければ `None`。
    pub fn search(&mut self, search: Search, view: &View, shared: &mut Shared) -> Option<Outcome> {
        shared.search = Some(search);
        let at = self.head(view);
        let count = self.total_count().unwrap_or(1);
        let target = shared.search.as_ref()?.find(view.text, at, false, count)?;
        let outcome = self.move_or_operate(at, target, Shape::Exclusive, view, shared);
        self.forget_command();
        Some(outcome)
    }

    /// 打ちかけの命令をやめる。
    pub fn forget_command(&mut self) {
        self.count = None;
        self.operator = None;
        self.prefix = None;
        self.typed.clear();
    }

    fn is_waiting(&self) -> bool {
        self.count.is_some() || self.operator.is_some() || self.prefix.is_some()
    }

    fn total_count(&self) -> Option<usize> {
        let before = self.operator.and_then(|(_, count)| count);
        match (before, self.count) {
            (None, None) => None,
            (before, count) => Some(
                before
                    .unwrap_or(1)
                    .saturating_mul(count.unwrap_or(1))
                    .min(MAX_COUNT),
            ),
        }
    }

    /// カーソルのある文字。
    fn head(&self, view: &View) -> usize {
        match self.mode {
            Mode::Visual { head, .. } => head.min(view.text.len()),
            Mode::Normal | Mode::Insert => on_char(view.text, view.cursor),
        }
    }

    fn press_in_insert(&mut self, key: Key, view: &View) -> Outcome {
        if !matches!(key, Key::Escape | Key::Ctrl('[')) {
            return Outcome::Pass;
        }
        self.mode = Mode::Normal;
        self.column = None;
        let cursor = if view.cursor > line_start(view.text, view.cursor) {
            prev_char(view.text, view.cursor)
        } else {
            view.cursor
        };
        Outcome::Select(cursor..cursor, false)
    }

    fn escape(&mut self, view: &View) -> Outcome {
        if self.is_waiting() {
            self.forget_command();
            return Outcome::Nothing;
        }
        if self.mode == Mode::Normal {
            // 出ている説明などを、部品が閉じる。
            return Outcome::Pass;
        }
        let head = self.head(view);
        self.mode = Mode::Normal;
        put_cursor(head, view.text)
    }

    fn interpret(&mut self, key: Key, view: &View, shared: &mut Shared) -> Outcome {
        if let Some(prefix) = self.prefix.take() {
            return self.after_prefix(prefix, key, view, shared);
        }
        if let Key::Char(digit @ '0'..='9') = key
            && (digit != '0' || self.count.is_some())
        {
            let digit = digit as usize - '0' as usize;
            let count = self.count.unwrap_or(0) * 10 + digit;
            self.count = Some(count.min(MAX_COUNT));
            self.continues = true;
            return Outcome::Nothing;
        }
        if let Some(motion) = Motion::of(key) {
            return self.run_motion(motion, view, shared);
        }
        match key {
            Key::Char(char) => self.press_char(char, view, shared),
            Key::Delete => self.press_char('x', view, shared),
            Key::Ctrl('r') => Outcome::Redo(self.total_count().unwrap_or(1)),
            _ => Outcome::Pass,
        }
    }

    fn after_prefix(
        &mut self,
        prefix: Prefix,
        key: Key,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let char = match key {
            Key::Char(char) => char,
            Key::Enter if prefix == Prefix::Replace => '\n',
            _ => return self.cancel(),
        };
        match prefix {
            Prefix::Go => match char {
                'g' => self.run_motion(Motion::FirstLine, view, shared),
                'e' => self.run_motion(Motion::PreviousWordEnd { big: false }, view, shared),
                'E' => self.run_motion(Motion::PreviousWordEnd { big: true }, view, shared),
                _ => self.cancel(),
            },
            Prefix::Find { forward, till } => {
                let find = Find {
                    char,
                    forward,
                    till,
                };
                self.find = Some(find);
                self.run_motion(Motion::Find(find), view, shared)
            }
            Prefix::Replace => self.replace_chars(char, view),
            Prefix::Object { around } => {
                let at = self.head(view);
                match object::find(view.text, at, char, around) {
                    Some(span) => self.take_span(span, view, shared),
                    None => self.cancel(),
                }
            }
            Prefix::Unsupported => self.cancel(),
        }
    }

    fn cancel(&mut self) -> Outcome {
        self.forget_command();
        Outcome::Nothing
    }

    fn wait(&mut self, prefix: Prefix) -> Outcome {
        self.prefix = Some(prefix);
        self.continues = true;
        Outcome::Nothing
    }

    fn press_char(&mut self, char: char, view: &View, shared: &mut Shared) -> Outcome {
        match char {
            'g' => return self.wait(Prefix::Go),
            'f' | 'F' | 't' | 'T' => {
                return self.wait(Prefix::Find {
                    forward: char.is_lowercase(),
                    till: char.eq_ignore_ascii_case(&'t'),
                });
            }
            '/' | '?' => {
                return Outcome::AskSearch {
                    forward: char == '/',
                };
            }
            '"' | '\'' | '`' | 'm' | 'q' | '@' | 'z' | 'Z' | '[' | ']' | '>' | '<' | '=' => {
                return self.wait(Prefix::Unsupported);
            }
            _ => {}
        }
        if let Some((operator, _)) = self.operator {
            return self.press_after_operator(operator, char, view, shared);
        }
        match self.mode {
            Mode::Visual {
                anchor,
                head,
                linewise,
            } => self.press_in_visual(char, anchor, head, linewise, view, shared),
            Mode::Normal | Mode::Insert => self.press_in_normal(char, view, shared),
        }
    }

    fn press_after_operator(
        &mut self,
        operator: Operator,
        char: char,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        match (char, operator) {
            ('i' | 'a', _) => self.wait(Prefix::Object {
                around: char == 'a',
            }),
            ('d', Operator::Delete) | ('c', Operator::Change) | ('y', Operator::Yank) => {
                let count = self.total_count().unwrap_or(1);
                self.operate_on_lines(operator, count, view, shared)
            }
            _ => self.cancel(),
        }
    }

    fn press_in_normal(&mut self, char: char, view: &View, shared: &mut Shared) -> Outcome {
        let (text, at) = (view.text, self.head(view));
        let count = self.count.unwrap_or(1);
        match char {
            'd' | 'c' | 'y' => {
                let operator = match char {
                    'd' => Operator::Delete,
                    'c' => Operator::Change,
                    _ => Operator::Yank,
                };
                self.operator = Some((operator, self.count.take()));
                self.continues = true;
                Outcome::Nothing
            }
            'i' => self.insert_at(at),
            'a' => self.insert_at(after_char(text, at)),
            'I' => self.insert_at(first_non_blank(text, at)),
            'A' => self.insert_at(line_end(text, at)),
            'o' | 'O' => {
                let change = if char == 'o' {
                    lines::open_below(text, &[at], view.unit)
                } else {
                    lines::open_above(text, &[at])
                };
                self.mode = Mode::Insert;
                change.map_or(Outcome::Nothing, Outcome::Change)
            }
            'v' | 'V' => self.select(at, at, char == 'V', text),
            'x' | 's' => {
                let end = (0..count).fold(at, |end, _| after_char(text, end));
                let operator = if char == 'x' {
                    Operator::Delete
                } else {
                    Operator::Change
                };
                self.operate(operator, chars(at..end), at, view, shared)
            }
            'X' => {
                let first = line_start(text, at);
                let start = (0..count).fold(at, |start, _| {
                    if start > first {
                        prev_char(text, start)
                    } else {
                        start
                    }
                });
                self.operate(Operator::Delete, chars(start..at), at, view, shared)
            }
            'S' => self.operate_on_lines(Operator::Change, count, view, shared),
            'Y' => self.operate_on_lines(Operator::Yank, count, view, shared),
            'D' | 'C' => {
                let operator = if char == 'D' {
                    Operator::Delete
                } else {
                    Operator::Change
                };
                self.operator = Some((operator, None));
                self.run_motion(Motion::LineEnd, view, shared)
            }
            'p' | 'P' => self.put(at, char == 'p', count, text, &shared.register),
            'r' => self.wait(Prefix::Replace),
            'J' => self.join(at..at, text),
            '~' => {
                let end = (0..count).fold(at, |end, _| after_char(text, end));
                self.replace_text(at..end, &recase(&text[at..end], Case::Toggle), end, text)
            }
            'u' => Outcome::Undo(count),
            _ => Outcome::Nothing,
        }
    }

    fn press_in_visual(
        &mut self,
        char: char,
        anchor: usize,
        head: usize,
        linewise: bool,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let text = view.text;
        let selected = selected(text, anchor, head, linewise);
        let start = selected.range.start;
        let whole_lines = || self::selected(text, anchor, head, true);
        let (operator, span) = match char {
            'd' | 'x' => (Operator::Delete, selected),
            'D' | 'X' => (Operator::Delete, whole_lines()),
            'c' | 's' => (Operator::Change, selected),
            'C' | 'S' | 'R' => (Operator::Change, whole_lines()),
            'y' => (Operator::Yank, selected),
            'Y' => (Operator::Yank, whole_lines()),
            'v' | 'V' => {
                let wanted = char == 'V';
                if wanted == linewise {
                    self.mode = Mode::Normal;
                    return put_cursor(head, text);
                }
                return self.select(anchor, head, wanted, text);
            }
            'o' | 'O' => return self.select(head, anchor, linewise, text),
            'i' | 'a' => {
                return self.wait(Prefix::Object {
                    around: char == 'a',
                });
            }
            'I' => return self.insert_at(start),
            'A' => return self.insert_at(selected.range.end),
            'r' => return self.wait(Prefix::Replace),
            'J' => {
                self.mode = Mode::Normal;
                return self.join(selected.range, text);
            }
            '~' | 'u' | 'U' => {
                let case = match char {
                    '~' => Case::Toggle,
                    'u' => Case::Lower,
                    _ => Case::Upper,
                };
                self.mode = Mode::Normal;
                let changed = recase(&text[selected.range.clone()], case);
                return self.replace_text(selected.range, &changed, start, text);
            }
            'p' | 'P' => return self.put_over(&selected, text, shared),
            _ => return Outcome::Nothing,
        };
        self.mode = Mode::Normal;
        self.operate(operator, span, start, view, shared)
    }

    fn run_motion(&mut self, motion: Motion, view: &View, shared: &mut Shared) -> Outcome {
        let at = self.head(view);
        let changes_word = matches!(motion, Motion::NextWord { .. })
            && matches!(self.operator, Some((Operator::Change, _)))
            && motion::is_in_word(view.text, at);
        // `cw` は、語の後ろの空白を残す。
        let target = if let (true, Motion::NextWord { big }) = (changes_word, motion) {
            let count = self.total_count().unwrap_or(1);
            Some((
                motion::current_word_end(view.text, at, big, count),
                Shape::Inclusive,
            ))
        } else {
            self.motion_target(motion, at, view, shared)
        };
        let Some((target, shape)) = target else {
            return self.cancel();
        };
        if !matches!(shape, Shape::Vertical) {
            self.column = (motion == Motion::LineEnd).then_some(Column::End);
        }
        let shape = match (motion, self.operator) {
            (Motion::NextWord { .. }, Some(_)) if shape == Shape::Exclusive => {
                let end = motion::word_operation_end(view.text, at, target);
                return self.move_or_operate(at, end, Shape::Exact, view, shared);
            }
            _ => shape,
        };
        self.move_or_operate(at, target, shape, view, shared)
    }

    /// `at` から動いた先と、操作に使うときの範囲の取り方。
    fn motion_target(
        &mut self,
        motion: Motion,
        at: usize,
        view: &View,
        shared: &mut Shared,
    ) -> Option<(usize, Shape)> {
        let count = self.total_count();
        let times = count.unwrap_or(1);
        let half = (view.page / 2).max(1);
        let vertical = match motion {
            Motion::Down => Some((true, times)),
            Motion::Up => Some((false, times)),
            Motion::HalfPageDown => Some((true, count.unwrap_or(half))),
            Motion::HalfPageUp => Some((false, count.unwrap_or(half))),
            Motion::PageDown => Some((true, view.page.max(1).saturating_mul(times))),
            Motion::PageUp => Some((false, view.page.max(1).saturating_mul(times))),
            _ => None,
        };
        if let Some((down, lines)) = vertical {
            let column = *self
                .column
                .get_or_insert_with(|| Column::At(column_of(view.text, at)));
            let line = motion::vertical(view.text, at, down, lines, view.is_hidden)?;
            return Some((offset_at(view.text, line, column), Shape::Vertical));
        }
        match motion {
            Motion::RepeatFind { reverse } => {
                let find = self.find?;
                let find = if reverse { find.reversed() } else { find };
                find.run(view.text, at, true, times)
            }
            Motion::SearchNext { reverse } => {
                let target = shared
                    .search
                    .as_ref()?
                    .find(view.text, at, reverse, times)?;
                Some((target, Shape::Exclusive))
            }
            Motion::SearchWord { forward } => {
                let search = Search::word_at(view.text, at, forward)?;
                let start = search::word_range(view.text, at)?.start;
                let target = search.find(view.text, start, false, times);
                shared.search = Some(search);
                Some((target?, Shape::Exclusive))
            }
            _ => motion.run(view.text, at, count),
        }
    }

    /// 操作を待っていれば `at` から `target` までに行い、そうでなければカーソルを移す。
    fn move_or_operate(
        &mut self,
        at: usize,
        target: usize,
        shape: Shape,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let text = view.text;
        if let Some((operator, _)) = self.operator {
            let (first, last) = (at.min(target), at.max(target));
            let span = match shape {
                Shape::Linewise | Shape::Vertical => lines_of(text, first, last),
                Shape::Inclusive => chars(first..after_char(text, last)),
                Shape::Exact => chars(first..last),
                Shape::Exclusive => motion::exclusive_span(text, first, last),
            };
            return self.operate(operator, span, first, view, shared);
        }
        match self.mode {
            Mode::Visual {
                anchor, linewise, ..
            } => self.select(anchor, on_char(text, target), linewise, text),
            Mode::Normal | Mode::Insert => put_cursor(target, text),
        }
    }

    /// テキストオブジェクトの範囲を、操作の対象か選択にする。
    fn take_span(&mut self, span: Span, view: &View, shared: &mut Shared) -> Outcome {
        if let Some((operator, _)) = self.operator {
            let start = span.range.start;
            return self.operate(operator, span, start, view, shared);
        }
        if span.range.is_empty() {
            return Outcome::Nothing;
        }
        let last = prev_char(view.text, span.range.end);
        self.select(span.range.start, last, span.linewise, view.text)
    }

    /// カーソルの行から `count` 行に行う。
    fn operate_on_lines(
        &mut self,
        operator: Operator,
        count: usize,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let at = self.head(view);
        let last = motion::vertical(view.text, at, true, count - 1, None).unwrap_or(at);
        self.operate(operator, lines_of(view.text, at, last), at, view, shared)
    }

    /// `span` に `operator` を行う。`cursor` は、写した後のカーソルの位置。
    fn operate(
        &mut self,
        operator: Operator,
        span: Span,
        cursor: usize,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let text = view.text;
        let Span { range, linewise } = span;
        let was_visual = matches!(self.mode, Mode::Visual { .. });
        self.column = None;
        if !range.is_empty() || linewise {
            shared.register = register(&text[range.clone()], linewise);
        }
        match operator {
            Operator::Yank => {
                self.mode = Mode::Normal;
                put_cursor(cursor, text)
            }
            Operator::Change => {
                self.mode = Mode::Insert;
                let start = if linewise {
                    // 1 行目の字下げを残す。
                    first_non_blank(text, range.start).min(range.end)
                } else {
                    range.start
                };
                change(start..range.end, "", start)
            }
            Operator::Delete => {
                self.mode = Mode::Normal;
                if range.is_empty() && !linewise {
                    return if was_visual {
                        put_cursor(cursor, text)
                    } else {
                        Outcome::Nothing
                    };
                }
                let range = if linewise {
                    with_line_break(text, range)
                } else {
                    range
                };
                let after = edited(text, &range, "");
                let start = range.start.min(after.len());
                let cursor = if linewise {
                    first_non_blank(&after, line_start_after_removal(&after, start))
                } else {
                    start
                };
                change(range, "", on_char(&after, cursor))
            }
        }
    }

    /// 写した文字を、カーソルの後ろ（`after`）か前に入れる。
    fn put(
        &mut self,
        at: usize,
        after: bool,
        count: usize,
        text: &str,
        register: &Register,
    ) -> Outcome {
        if register.text.is_empty() {
            return Outcome::Nothing;
        }
        let repeated = register.text.repeat(count);
        if !register.linewise {
            let at = if after { after_char(text, at) } else { at };
            return self.insert_text(at..at, &repeated, None, text);
        }
        if !after {
            let at = line_start(text, at);
            return self.insert_text(at..at, &repeated, Some(0), text);
        }
        if let Some(ix) = text[at..].find('\n') {
            let next = at + ix + 1;
            return self.insert_text(next..next, &repeated, Some(0), text);
        }
        let lines = format!("\n{}", without_last_break(&repeated));
        self.insert_text(text.len()..text.len(), &lines, Some(1), text)
    }

    /// 選択を、写した文字に置き換える。消えた文字を、次に入れるものにする。
    fn put_over(&mut self, selected: &Span, text: &str, shared: &mut Shared) -> Outcome {
        let replaced = register(&text[selected.range.clone()], selected.linewise);
        let put = std::mem::replace(&mut shared.register, replaced);
        self.mode = Mode::Normal;
        let (new, first_line) = match (selected.linewise, put.linewise) {
            (_, false) => (put.text, None),
            (false, true) => (format!("\n{}", put.text), Some(1)),
            (true, true) => (without_last_break(&put.text).to_owned(), Some(0)),
        };
        self.insert_text(selected.range.clone(), &new, first_line, text)
    }

    /// `range` を `new` に置き換える。行ごと入れるなら、`first_line` は `new` の中での最初の行の位置。
    fn insert_text(
        &mut self,
        range: Range<usize>,
        new: &str,
        first_line: Option<usize>,
        text: &str,
    ) -> Outcome {
        self.column = None;
        let after = edited(text, &range, new);
        let cursor = if let Some(first) = first_line {
            first_non_blank(&after, range.start + first)
        } else if new.contains('\n') || new.is_empty() {
            range.start
        } else {
            prev_char(&after, range.start + new.len())
        };
        change(range, new, on_char(&after, cursor))
    }

    fn join(&mut self, selection: Range<usize>, text: &str) -> Outcome {
        self.column = None;
        let start = selection.start;
        match lines::join(text, &[selection]) {
            Some(mut change) => {
                // 選択の範囲は残さず、つないだ所にカーソルを置く。
                change.selections = change
                    .selections
                    .into_iter()
                    .map(|selection| selection.end..selection.end)
                    .collect();
                Outcome::Change(change)
            }
            None => put_cursor(start, text),
        }
    }

    /// `r` の後の文字で置き換える。
    fn replace_chars(&mut self, char: char, view: &View) -> Outcome {
        let text = view.text;
        let at = self.head(view);
        if let Mode::Visual {
            anchor,
            head,
            linewise,
        } = self.mode
        {
            let range = selected(text, anchor, head, linewise).range;
            self.mode = Mode::Normal;
            let new: String = text[range.clone()]
                .graphemes(true)
                .map(|old| {
                    if matches!(old, "\n" | "\r\n") {
                        old.to_owned()
                    } else {
                        char.to_string()
                    }
                })
                .collect();
            let start = range.start;
            return self.replace_text(range, &new, start, text);
        }
        let count = self.count.unwrap_or(1);
        let mut end = at;
        for _ in 0..count {
            let next = after_char(text, end);
            if next == end {
                // 行に足りなければ、何もしない。
                return self.cancel();
            }
            end = next;
        }
        if char == '\n' {
            return self.replace_text(at..end, "\n", at + 1, text);
        }
        let new = char.to_string().repeat(count);
        let cursor = at + new.len() - char.len_utf8();
        self.replace_text(at..end, &new, cursor, text)
    }

    fn replace_text(
        &mut self,
        range: Range<usize>,
        new: &str,
        cursor: usize,
        text: &str,
    ) -> Outcome {
        self.column = None;
        if text[range.clone()] == *new {
            return put_cursor(cursor, text);
        }
        let after = edited(text, &range, new);
        let cursor = floor_boundary(&after, cursor);
        change(range, new, on_char(&after, cursor))
    }

    fn insert_at(&mut self, at: usize) -> Outcome {
        self.mode = Mode::Insert;
        self.column = None;
        Outcome::Select(at..at, false)
    }

    fn select(&mut self, anchor: usize, head: usize, linewise: bool, text: &str) -> Outcome {
        self.mode = Mode::Visual {
            anchor,
            head,
            linewise,
        };
        let range = selected(text, anchor, head, linewise).range;
        Outcome::Select(range, head < anchor)
    }
}

fn put_cursor(at: usize, text: &str) -> Outcome {
    let at = on_char(text, at);
    Outcome::Select(at..at, false)
}

fn chars(range: Range<usize>) -> Span {
    Span {
        range,
        linewise: false,
    }
}

/// `first` と `last` のある行を含む、行ごとの範囲。
fn lines_of(text: &str, first: usize, last: usize) -> Span {
    Span {
        range: line_start(text, first)..line_end(text, last),
        linewise: true,
    }
}

fn selected(text: &str, anchor: usize, head: usize, linewise: bool) -> Span {
    let (first, last) = (
        anchor.min(head).min(text.len()),
        anchor.max(head).min(text.len()),
    );
    if linewise {
        lines_of(text, first, last)
    } else {
        chars(first..next_char(text, last))
    }
}

fn register(text: &str, linewise: bool) -> Register {
    let mut text = text.to_owned();
    if linewise {
        text.push('\n');
    }
    Register { text, linewise }
}

fn change(range: Range<usize>, new: &str, cursor: usize) -> Outcome {
    Outcome::Change(TextChange {
        edits: vec![Edit {
            range,
            text: new.to_owned(),
        }],
        selections: std::iter::once(cursor..cursor).collect(),
    })
}

fn edited(text: &str, range: &Range<usize>, new: &str) -> String {
    [&text[..range.start], new, &text[range.end..]].concat()
}

/// 行を消すときの範囲。後ろの改行も含め、最後の行なら前の改行を含める。
fn with_line_break(text: &str, range: Range<usize>) -> Range<usize> {
    let end = line_break_end(text, range.end);
    if end > range.end || range.start == 0 {
        return range.start..end;
    }
    let before = &text[..range.start - 1];
    before.len() - usize::from(before.ends_with('\r'))..range.end
}

/// 行を消した所の、カーソルを置く行の先頭。最後の行を消したら、前の行。
fn line_start_after_removal(text: &str, at: usize) -> usize {
    let is_past_the_last = at == text.len() && text.ends_with('\n');
    line_start(text, at - usize::from(is_past_the_last))
}

fn without_last_break(text: &str) -> &str {
    text.strip_suffix('\n').unwrap_or(text)
}

fn recase(text: &str, case: Case) -> String {
    text.chars()
        .flat_map(|char| -> Box<dyn Iterator<Item = char>> {
            match case {
                Case::Lower => Box::new(char.to_lowercase()),
                Case::Toggle if char.is_uppercase() => Box::new(char.to_lowercase()),
                Case::Toggle | Case::Upper => Box::new(char.to_uppercase()),
            }
        })
        .collect()
}

fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// 次の文字の先頭。見た目の 1 文字ずつ進む。
fn next_char(text: &str, at: usize) -> usize {
    at + text[at..].graphemes(true).next().map_or(0, str::len)
}

fn prev_char(text: &str, at: usize) -> usize {
    at - text[..at].graphemes(true).next_back().map_or(0, str::len)
}

/// 行の中での次の文字の先頭。行の終わりでは動かない。
fn after_char(text: &str, at: usize) -> usize {
    if at >= line_end(text, at) {
        at
    } else {
        next_char(text, at)
    }
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |ix| ix + 1)
}

/// 行の終わり（改行の手前）。
fn line_end(text: &str, at: usize) -> usize {
    let start = line_start(text, at);
    let end = text[at..].find('\n').map_or(text.len(), |ix| at + ix);
    if end < text.len() && text[start..end].ends_with('\r') {
        end - 1
    } else {
        end
    }
}

/// 行の終わり `end` にある改行の後ろ。
fn line_break_end(text: &str, end: usize) -> usize {
    let rest = &text[end..];
    if rest.starts_with("\r\n") {
        end + 2
    } else {
        end + usize::from(rest.starts_with('\n'))
    }
}

fn first_non_blank(text: &str, at: usize) -> usize {
    let line = &text[line_start(text, at)..line_end(text, at)];
    line_start(text, at) + line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// ノーマルモードのカーソルの位置。行の終わりの後ろには置かず、最後の文字に載せる。
fn on_char(text: &str, at: usize) -> usize {
    let at = floor_boundary(text, at);
    let (start, end) = (line_start(text, at), line_end(text, at));
    if at >= end && end > start {
        prev_char(text, end)
    } else {
        at.min(end)
    }
}

fn column_of(text: &str, at: usize) -> usize {
    text[line_start(text, at)..at].graphemes(true).count()
}

/// `line` から始まる行の、`column` の位置。
fn offset_at(text: &str, line: usize, column: Column) -> usize {
    let end = line_end(text, line);
    let at = match column {
        Column::End => end,
        Column::At(column) => text[line..end]
            .grapheme_indices(true)
            .nth(column)
            .map_or(end, |(ix, _)| line + ix),
    };
    on_char(text, at)
}

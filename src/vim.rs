//! vim のモードと編集。エディタの本文・カーソル・打ったキーから、次のカーソルと変更を決める。
//!
//! 画面には依存しない。キーを受けてエディタに反映するのは `editor_tabs/vim_input.rs`。
//!
//! 命令はどれも 1 つのカーソルについて書き、複数のカーソルには `cursors.rs` が 1 つずつ行う。

mod block;
mod brackets;
pub mod column;
mod command;
mod cursors;
mod history;
mod indent;
pub mod mappings;
mod marks;
mod message;
mod motion;
mod object;
mod pattern;
mod registers;
mod repeat;
mod search;
mod sentence;
mod substitute;
mod tags;
#[cfg(test)]
mod tests;
mod text;
pub mod typing;

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use unicode_segmentation::UnicodeSegmentation as _;

use crate::editing::{Edit, TextChange, lines};
use column::Widths;
pub use command::Command;
use cursors::Caret;
pub use cursors::Picked;
pub use history::History;
use indent::{Indent, shift};
pub use marks::FileMark;
use marks::{Chosen, Marks};
pub use message::Message;
use motion::{Find, Motion, Shape};
pub use pattern::Pattern;
pub use registers::Registers;
use registers::{Kind, Origin, Register};
use repeat::LastChange;
pub use repeat::{Insertion, Step};
pub use search::Search;
use substitute::Substitution;
use text::{
    after_char, edited, first_non_blank, floor_boundary, line_end, line_start,
    line_start_after_removal, next_char, on_char, prev_char, with_line_break, without_last_break,
};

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
        kind: Kind,
    },
}

/// 開いているすべてのファイルが、ウィンドウをまたいで共に使うもの。
#[derive(Default)]
pub struct Shared {
    pub registers: Registers,
    pub search: Option<Search>,
    /// 最後に検索したものと一致する所を、強調するか。
    pub highlights: bool,
    /// `/` と `?` で検索したもの。
    pub searches: History,
    /// `:` のコマンド。
    pub commands: History,
    /// 大文字のマーク。
    pub file_marks: HashMap<char, FileMark>,
    /// `.` で繰り返すもの。
    last_change: Option<LastChange>,
    substitution: Option<Substitution>,
}

/// 標準のキーでの、クリップボードの操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clipboard {
    Copy,
    Cut,
    Paste,
}

/// 選択の範囲と、カーソルが前の端にあるか。
pub type Selection = (Range<usize>, bool);

/// エディタのいまの状態。
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub text: &'a str,
    /// すべてのカーソルの選択。主なカーソルが先頭で、ほかは前から順。
    pub selections: &'a [Selection],
    /// いま命令を行っているカーソルの位置と、前から数えた順番。
    pub cursor: usize,
    pub rank: usize,
    /// 画面に入る行の数。
    pub page: usize,
    /// 1 段の字下げ。
    pub unit: &'a str,
    pub widths: Widths,
    /// ファイルの種類。文字列とコメントを見分けるのに使う。
    pub language: &'static str,
    /// 折りたたんで見えない行（0 から数える）か。折りたたみがなければ `None`。
    pub is_hidden: Option<&'a dyn Fn(usize) -> bool>,
    /// クリップボードの文字を読む。
    pub clipboard: &'a dyn Fn() -> Option<String>,
    pub path: &'a Path,
    /// スクロールせずにカーソルを置ける、最初の行と最後の行の先頭。
    pub screen: (usize, usize),
    /// ある位置の行から、折り返した行で数えて上か下に離れた行の範囲。折り返していなければ `None`。
    pub rows: Option<&'a dyn Fn(usize, isize) -> Range<usize>>,
}

/// キーの結果、エディタに行うこと。モードは [`Vim::mode`] に入っている。
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// vim のキーではない。ふだんの割り当てに任せる。
    Pass,
    Nothing,
    /// 選択を変える。主なカーソルが先頭。
    Select(Vec<Selection>),
    Change(TextChange),
    Undo(usize),
    Redo(usize),
    /// 検索する文字を尋ねる。答えは [`Vim::search`] に渡す。
    AskSearch {
        forward: bool,
    },
    /// `:` のコマンドを尋ねる。答えは [`Vim::command`] に渡す。
    AskCommand {
        /// 初めから入れておく文字。
        input: String,
    },
    Run(Command),
    /// 範囲の行を整形する。
    Reformat(Range<usize>),
    /// 最後の変更を繰り返す。[`Vim::begin_repeat`] で得たことを順に行う。
    Repeat {
        count: Option<usize>,
    },
    /// 折り返した行で数えて、下（負なら上）へスクロールする。
    Scroll(isize),
    /// ほかのファイルのマークへ移る。
    OpenMark {
        name: char,
        line: bool,
    },
    Act {
        action: Action,
        times: usize,
    },
}

/// 画面の中の、行を寄せる所。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Top,
    Center,
    Bottom,
}

/// アプリの操作につなぐもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Back,
    Forward,
    GoToDefinition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
    Reformat,
}

impl Operator {
    fn of(char: char) -> Option<Self> {
        Some(match char {
            'd' => Self::Delete,
            'c' => Self::Change,
            'y' => Self::Yank,
            '>' => Self::Indent,
            '<' => Self::Outdent,
            '=' => Self::Reformat,
            _ => return None,
        })
    }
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
    /// `"`
    Register,
    /// `m`
    SetMark,
    /// `'`（`line`）と `` ` ``
    Mark { line: bool },
    /// `z`
    View,
    /// まだ扱わない命令。続く文字を、別の命令と取り違えないように捨てる。
    Unsupported,
}

/// 上下に動くときに保つ桁。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    /// 見た目の桁（[`column::CELL`] が半角 1 文字）。
    At(usize),
    End,
    /// 折り返した行の中での、見た目の桁。
    Row(usize),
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
    kind: Kind,
}

impl Span {
    fn is_lines(&self) -> bool {
        self.kind == Kind::Line
    }
}

/// 1 つのエディタの vim の状態。
#[derive(Clone, Default)]
pub struct Vim {
    mode: Mode,
    /// 打ちかけの数。
    count: Option<usize>,
    /// 対象を待っている操作と、その前に打った数。
    operator: Option<(Operator, Option<usize>)>,
    /// `"` で選んだレジスタ。
    register: Option<char>,
    prefix: Option<Prefix>,
    /// いまのキーで命令が終わらず、続きを待つか。
    continues: bool,
    /// 打ちかけの命令。画面に出す。
    typed: String,
    column: Option<Column>,
    /// 最後の `f`・`t`。
    find: Option<Find>,
    /// 主なカーソルのほかの、カーソルごとの状態。[`View::selections`] の 2 つ目からと同じ順。
    others: Vec<Caret>,
    /// いまの命令が写すか消した文字。すべてのカーソルに行ってから、レジスタに入れる。
    taken: Option<(Register, Origin)>,
    /// いまの命令ができなかった理由。
    message: Option<Message>,
    marks: Marks,
    /// いまの命令で、離れた場所へ移る前の位置。
    jumped: Option<usize>,
    /// 打っている途中の命令。
    recording: LastChange,
    insertion: Option<Insertion>,
    is_repeating: bool,
    /// 矩形に文字を入れている間の、最初の行で入れ始めた位置。
    block_insert: Option<usize>,
    /// カーソルを移した後に、行を寄せる所。
    revealing: Option<Place>,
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
            Mode::Visual { kind, .. } => match kind {
                Kind::Char => "VISUAL",
                Kind::Line => "VISUAL LINE",
                Kind::Block => "VISUAL BLOCK",
            },
        };
        if self.typed.is_empty() {
            mode.to_owned()
        } else {
            format!("{mode} {}", self.typed)
        }
    }

    /// ⌘C・⌘X・⌘V。クリップボードのレジスタに対して行う。部品に任せるものは `Pass`。
    pub fn use_clipboard(&mut self, using: Clipboard, view: &View, shared: &mut Shared) -> Outcome {
        let is_visual = matches!(self.mode, Mode::Visual { .. });
        if self.mode == Mode::Insert || (!is_visual && using != Clipboard::Paste) {
            return Outcome::Pass;
        }
        self.forget_command();
        self.register = Some('+');
        let before = self.clone();
        let outcome = self.for_each_cursor(view, shared, |vim, view, shared| {
            let char = match using {
                Clipboard::Copy => 'y',
                Clipboard::Cut => 'd',
                Clipboard::Paste => 'P',
            };
            vim.press_char(char, view, shared)
        });
        if using == Clipboard::Copy {
            // 写しても、選択は残す。
            *self = before;
            self.forget_command();
            return Outcome::Nothing;
        }
        self.forget_command();
        outcome
    }

    pub fn press(&mut self, key: Key, view: &View, shared: &mut Shared) -> Outcome {
        if self.mode == Mode::Insert {
            return self.press_in_insert(key, view, shared);
        }
        if matches!(key, Key::Escape | Key::Ctrl('[')) {
            return self.escape(view, shared);
        }
        // 矩形は、主なカーソルからだけ選ぶ。
        let view = &if key == Key::Ctrl('v') && !self.is_block() {
            self.others.clear();
            View {
                selections: &view.selections[..1],
                ..*view
            }
        } else {
            *view
        };
        // 回数とレジスタは、繰り返すときに変わるので、キーとしては覚えない。
        let is_setting = match self.prefix {
            None => self.is_count(key) || key == Key::Char('"'),
            prefix => prefix == Some(Prefix::Register),
        };
        if !is_setting {
            let starts = self.operator.is_none() && self.prefix.is_none();
            self.record(Step::Key(key), starts, view);
        }
        self.continues = false;
        let outcome = self.for_each_cursor(view, shared, |vim, view, shared| {
            vim.interpret(key, view, shared)
        });
        self.keep_change(false, &outcome, shared);
        if self.continues {
            if let Key::Char(char) = key {
                self.typed.push(char);
            }
        } else if !matches!(outcome, Outcome::AskSearch { .. } | Outcome::Pass) {
            self.forget_command();
        }
        outcome
    }

    fn is_count(&self, key: Key) -> bool {
        matches!(key, Key::Char(digit @ '0'..='9') if digit != '0' || self.count.is_some())
    }

    /// [`Outcome::AskSearch`] の答え。`input` が空なら、前と同じものを探す。
    pub fn search(
        &mut self,
        input: &str,
        forward: bool,
        view: &View,
        shared: &mut Shared,
    ) -> Result<Outcome, Message> {
        let pattern = if input.is_empty() {
            let last = shared.search.as_ref().ok_or(Message::NotFound)?;
            last.pattern.clone()
        } else {
            if !self.is_repeating {
                shared.searches.add(input);
            }
            Rc::new(Pattern::parse(input, None)?)
        };
        let search = Search::new(pattern, forward);
        let count = self.total_count().unwrap_or(1);
        let found = search.find(view.text, self.head(view), false, count, search::TIME_LIMIT)?;
        shared.search = Some(search);
        shared.highlights = true;
        if found.is_none() {
            return Err(Message::NotFound);
        }
        let step = Step::Search {
            input: input.to_owned(),
            forward,
        };
        self.record(step, false, view);
        let outcome = self.for_each_cursor(view, shared, |vim, view, shared| {
            vim.run_motion(Motion::SearchNext { reverse: false }, view, shared)
        });
        self.keep_change(false, &outcome, shared);
        self.forget_command();
        Ok(outcome)
    }

    /// 検索する文字を打っている間に見せる、一致する所。`limit` までに見つからなければ `None`。
    pub fn preview_search(
        &self,
        input: &str,
        forward: bool,
        view: &View,
        limit: Duration,
    ) -> Option<(Rc<Pattern>, Range<usize>)> {
        if input.is_empty() {
            return None;
        }
        let pattern = Rc::new(Pattern::parse(input, None).ok()?);
        let search = Search::new(pattern.clone(), forward);
        let count = self.total_count().unwrap_or(1);
        let found = search.find(view.text, self.head(view), false, count, limit);
        Some((pattern, found.ok()??))
    }

    /// いまの命令ができなかった理由があれば取り出す。
    pub fn take_message(&mut self) -> Option<Message> {
        self.message.take()
    }

    fn refuse(&mut self, message: Message) -> Outcome {
        self.message = Some(message);
        Outcome::Nothing
    }

    /// 選択を変えた後に行を寄せる所があれば取り出す。
    pub fn take_place(&mut self) -> Option<Place> {
        self.revealing.take()
    }

    /// いまの命令で離れた場所へ移っていれば、移る前の位置を取り出す。
    pub fn take_jump(&mut self) -> Option<usize> {
        self.jumped.take()
    }

    /// 本文の `old` が、`new_len` バイトの文字に置き換わった。
    pub fn text_edited(&mut self, old: &Range<usize>, new_len: usize) {
        let extends = self.insertion.is_some();
        self.marks.edited(old, new_len, extends);
    }

    /// 開いているファイルのマークの、いまの位置。
    pub fn mark(&self, name: char, text: &str) -> Option<usize> {
        self.marks.get(name, text)
    }

    /// スクロールして見えなくなったカーソルを、見える行に移す。
    pub fn stay_on_screen(&mut self, view: &View) -> Outcome {
        let at = self.head(view);
        let line = line_start(view.text, at);
        let (top, bottom) = view.screen;
        let to = line.clamp(top, bottom.max(top));
        if to == line {
            return Outcome::Nothing;
        }
        let column = self.kept_column(view, at);
        self.move_or_operate(at, self.offset_at(view, to, column), Shape::Vertical, view)
    }

    /// 打ちかけの命令をやめる。
    pub fn forget_command(&mut self) {
        self.count = None;
        self.operator = None;
        self.register = None;
        self.prefix = None;
        self.typed.clear();
    }

    /// 次の 1 文字を、命令でなく文字として待っているか。
    pub fn awaits_char(&self) -> bool {
        self.prefix.is_some()
    }

    fn is_waiting(&self) -> bool {
        self.count.is_some()
            || self.operator.is_some()
            || self.register.is_some()
            || self.prefix.is_some()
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

    fn press_in_insert(&mut self, key: Key, view: &View, shared: &mut Shared) -> Outcome {
        if !matches!(key, Key::Escape | Key::Ctrl('[')) {
            return Outcome::Pass;
        }
        self.keep_insertion(view, shared);
        self.mode = Mode::Normal;
        self.column = None;
        self.others.clear();
        if let Some(start) = self.block_insert.take() {
            return put_cursor(start.min(view.text.len()), view.text);
        }
        let cursors = view.selections.iter().map(|selection| {
            let cursor = cursors::cursor_of(selection);
            let cursor = repeat::cursor_after_insertion(view.text, cursor);
            (cursor..cursor, false)
        });
        Outcome::Select(cursors.collect())
    }

    /// ビジュアルモードをやめる。選んでいたものは、`gv` のために覚える。
    fn leave_visual(&mut self) {
        if let Mode::Visual { anchor, head, kind } = self.mode {
            self.marks.visual = Some(Chosen {
                anchor,
                head,
                kind,
                to_end: self.column == Some(Column::End),
            });
        }
        self.mode = Mode::Normal;
        self.column = None;
    }

    fn escape(&mut self, view: &View, shared: &mut Shared) -> Outcome {
        if self.is_waiting() {
            self.forget_command();
            return Outcome::Nothing;
        }
        if self.mode == Mode::Normal {
            if view.selections.len() > 1 {
                self.others.clear();
                return put_cursor(self.head(view), view.text);
            }
            // 出ている説明などを、部品が閉じる。
            return Outcome::Pass;
        }
        self.for_each_cursor(view, shared, |vim, view, _| {
            let head = vim.head(view);
            let column = vim.column;
            vim.leave_visual();
            vim.column = column;
            put_cursor(head, view.text)
        })
    }

    fn interpret(&mut self, key: Key, view: &View, shared: &mut Shared) -> Outcome {
        if let Some(prefix) = self.prefix.take() {
            return self.after_prefix(prefix, key, view, shared);
        }
        if let Key::Char(digit) = key
            && self.is_count(key)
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
            Key::Ctrl(char) => self.press_ctrl(char, view),
            _ => Outcome::Pass,
        }
    }

    fn press_ctrl(&mut self, char: char, view: &View) -> Outcome {
        let times = self.total_count().unwrap_or(1);
        let act = |action| Outcome::Act { action, times };
        match char {
            'r' => Outcome::Redo(times),
            'v' if self.operator.is_none() => {
                if self.is_block() {
                    let head = self.head(view);
                    self.leave_visual();
                    return put_cursor(head, view.text);
                }
                let at = self.head(view);
                let anchor = match self.mode {
                    Mode::Visual { anchor, .. } => anchor,
                    _ => at,
                };
                self.select(anchor, at, Kind::Block, view)
            }
            'e' => Outcome::Scroll(times.cast_signed()),
            'y' => Outcome::Scroll(-times.cast_signed()),
            'o' => act(Action::Back),
            'i' => act(Action::Forward),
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
            Key::Enter if matches!(prefix, Prefix::Replace | Prefix::View) => '\n',
            Key::Down if prefix == Prefix::Go => 'j',
            Key::Up if prefix == Prefix::Go => 'k',
            _ => return self.cancel(),
        };
        match prefix {
            Prefix::Go => match char {
                'g' => self.run_motion(Motion::FirstLine, view, shared),
                'e' => self.run_motion(Motion::PreviousWordEnd { big: false }, view, shared),
                'E' => self.run_motion(Motion::PreviousWordEnd { big: true }, view, shared),
                'j' => self.run_motion(Motion::RowDown, view, shared),
                'k' => self.run_motion(Motion::RowUp, view, shared),
                'd' if self.operator.is_none() => Outcome::Act {
                    action: Action::GoToDefinition,
                    times: 1,
                },
                'v' if self.operator.is_none() => self.select_again(view),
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
                let times = self.total_count().unwrap_or(1);
                let chosen = match self.mode {
                    Mode::Visual { anchor, head, kind } if anchor != head => {
                        Some(selected(view.text, anchor, head, kind).range)
                    }
                    _ => None,
                };
                match object::find(view, at, chosen.as_ref(), char, around, times) {
                    Some(span) => self.take_span(span, view),
                    None => self.cancel(),
                }
            }
            Prefix::SetMark if Marks::is_name(char) => self.set_mark(char, view, shared),
            Prefix::Mark { line } => {
                let is_elsewhere = char.is_ascii_uppercase()
                    && shared
                        .file_marks
                        .get(&char)
                        .is_some_and(|mark| mark.path != view.path);
                if is_elsewhere {
                    self.forget_command();
                    return Outcome::OpenMark { name: char, line };
                }
                self.run_motion(Motion::Mark { name: char, line }, view, shared)
            }
            Prefix::View => self.reveal(char, view),
            Prefix::Register if Registers::is_name(char) => {
                self.register = Some(char);
                self.continues = true;
                Outcome::Nothing
            }
            Prefix::Register | Prefix::SetMark | Prefix::Unsupported => self.cancel(),
        }
    }

    fn set_mark(&mut self, name: char, view: &View, shared: &mut Shared) -> Outcome {
        let at = self.head(view);
        self.marks.set(name, at);
        if name.is_ascii_uppercase() {
            let start = line_start(view.text, at);
            shared.file_marks.insert(
                name,
                FileMark {
                    path: view.path.to_owned(),
                    line: view.text[..start].matches('\n').count(),
                    column: view.text[start..at].chars().count(),
                },
            );
        }
        Outcome::Nothing
    }

    /// `z` の後の文字で、カーソルの行か、数で選んだ行を寄せる。
    fn reveal(&mut self, char: char, view: &View) -> Outcome {
        let place = match char {
            'z' | '.' => Place::Center,
            't' | '\n' => Place::Top,
            'b' | '-' => Place::Bottom,
            _ => return self.cancel(),
        };
        // どこへ寄せるかは、選択を変えた後のカーソルで決まる。
        self.revealing = Some(place);
        let at = self.head(view);
        let line = match self.count {
            Some(line) => Motion::LastLine
                .run(view.text, at, Some(line))
                .map_or(at, |(line, _)| line),
            None => at,
        };
        let to = if matches!(char, '.' | '\n' | '-') {
            first_non_blank(view.text, line)
        } else if self.count.is_some() {
            let column = self.kept_column(view, at);
            self.offset_at(view, line_start(view.text, line), column)
        } else {
            return Outcome::Nothing;
        };
        if to == at {
            return Outcome::Nothing;
        }
        self.move_or_operate(at, to, Shape::Exclusive, view)
    }

    /// `gv`。前に選んだ範囲を選び直す。
    fn select_again(&mut self, view: &View) -> Outcome {
        let Some(chosen) = self.marks.visual else {
            return Outcome::Nothing;
        };
        // 選んでいる間なら、入れ替える。
        self.leave_visual();
        self.column = chosen.to_end.then_some(Column::End);
        let at = |at| floor_boundary(view.text, at);
        self.select(at(chosen.anchor), at(chosen.head), chosen.kind, view)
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
            '"' => return self.wait(Prefix::Register),
            '\'' | '`' => return self.wait(Prefix::Mark { line: char == '\'' }),
            'm' if self.operator.is_none() => return self.wait(Prefix::SetMark),
            'z' if self.operator.is_none() => return self.wait(Prefix::View),
            'm' | 'z' | 'q' | '@' | 'Z' | '[' | ']' => return self.wait(Prefix::Unsupported),
            ':' if self.operator.is_none() => return self.ask_command(),
            '\t' if self.operator.is_none() => return self.press_ctrl('i', view),
            _ => {}
        }
        if let Some((operator, _)) = self.operator {
            return self.press_after_operator(operator, char, view);
        }
        match self.mode {
            Mode::Visual { anchor, head, kind } => {
                if kind == Kind::Block
                    && let Some(outcome) = self.press_in_block(char, anchor, head, view, shared)
                {
                    return outcome;
                }
                self.press_in_visual(char, anchor, head, kind, view, shared)
            }
            Mode::Normal | Mode::Insert => self.press_in_normal(char, view, shared),
        }
    }

    fn ask_command(&mut self) -> Outcome {
        let input = if matches!(self.mode, Mode::Visual { .. }) {
            self.leave_visual();
            "'<,'>".to_owned()
        } else {
            match self.count {
                None => String::new(),
                Some(1) => ".".to_owned(),
                Some(count) => format!(".,.+{}", count - 1),
            }
        };
        Outcome::AskCommand { input }
    }

    fn press_after_operator(&mut self, operator: Operator, char: char, view: &View) -> Outcome {
        match char {
            'i' | 'a' => self.wait(Prefix::Object {
                around: char == 'a',
            }),
            _ if Operator::of(char) == Some(operator) => {
                let count = self.total_count().unwrap_or(1);
                self.operate_on_lines(operator, count, view)
            }
            _ => self.cancel(),
        }
    }

    fn press_in_normal(&mut self, char: char, view: &View, shared: &mut Shared) -> Outcome {
        let (text, at) = (view.text, self.head(view));
        let count = self.count.unwrap_or(1);
        if let Some(operator) = Operator::of(char) {
            self.operator = Some((operator, self.count.take()));
            self.continues = true;
            return Outcome::Nothing;
        }
        match char {
            '.' => Outcome::Repeat { count: self.count },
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
            'v' => self.select(at, at, Kind::Char, view),
            'V' => self.select(at, at, Kind::Line, view),
            'x' | 's' => {
                let end = (0..count).fold(at, |end, _| after_char(text, end));
                let operator = if char == 'x' {
                    Operator::Delete
                } else {
                    Operator::Change
                };
                self.operate(operator, chars(at..end), at, view)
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
                self.operate(Operator::Delete, chars(start..at), at, view)
            }
            'S' => self.operate_on_lines(Operator::Change, count, view),
            'Y' => self.operate_on_lines(Operator::Yank, count, view),
            'D' | 'C' => {
                let operator = if char == 'D' {
                    Operator::Delete
                } else {
                    Operator::Change
                };
                self.operator = Some((operator, None));
                self.run_motion(Motion::LineEnd, view, shared)
            }
            'p' | 'P' => {
                let register = self.read_register(view, shared);
                self.put(at, char == 'p', count, view, &register)
            }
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
        kind: Kind,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let text = view.text;
        let selected = selected(text, anchor, head, kind);
        let start = selected.range.start;
        let whole_lines = || self::selected(text, anchor, head, Kind::Line);
        let (operator, span) = match char {
            'd' | 'x' => (Operator::Delete, selected),
            'D' | 'X' => (Operator::Delete, whole_lines()),
            'c' | 's' => (Operator::Change, selected),
            'C' | 'S' | 'R' => (Operator::Change, whole_lines()),
            'y' => (Operator::Yank, selected),
            'Y' => (Operator::Yank, whole_lines()),
            '>' => (Operator::Indent, whole_lines()),
            '<' => (Operator::Outdent, whole_lines()),
            '=' => (Operator::Reformat, whole_lines()),
            'v' | 'V' => {
                let wanted = if char == 'V' { Kind::Line } else { Kind::Char };
                if wanted == kind {
                    self.leave_visual();
                    return put_cursor(head, text);
                }
                return self.select(anchor, head, wanted, view);
            }
            'o' | 'O' => {
                self.column = None;
                return self.select(head, anchor, kind, view);
            }
            'i' | 'a' => {
                return self.wait(Prefix::Object {
                    around: char == 'a',
                });
            }
            'I' | 'A' => {
                self.leave_visual();
                let end = selected.range.end;
                return self.insert_at(if char == 'I' { start } else { end });
            }
            'r' => return self.wait(Prefix::Replace),
            'J' => {
                self.leave_visual();
                return self.join(selected.range, text);
            }
            '~' | 'u' | 'U' => {
                let case = match char {
                    '~' => Case::Toggle,
                    'u' => Case::Lower,
                    _ => Case::Upper,
                };
                self.leave_visual();
                let changed = recase(&text[selected.range.clone()], case);
                return self.replace_text(selected.range, &changed, start, text);
            }
            'p' | 'P' => return self.put_over(&selected, char == 'p', view, shared),
            _ => return Outcome::Nothing,
        };
        self.operate(operator, span, start, view)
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
        if motion.is_jump() && self.operator.is_none() && target != at {
            self.marks.left(at);
            self.jumped = Some(at);
        }
        if !matches!(shape, Shape::Vertical) && !matches!(motion, Motion::RowUp | Motion::RowDown) {
            self.column = (motion == Motion::LineEnd).then_some(Column::End);
        }
        let shape = match (motion, self.operator) {
            (Motion::NextWord { .. }, Some(_)) if shape == Shape::Exclusive => {
                let end = motion::word_operation_end(view.text, at, target);
                return self.move_or_operate(at, end, Shape::Exact, view);
            }
            _ => shape,
        };
        self.move_or_operate(at, target, shape, view)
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
            let column = self.kept_column(view, at);
            self.column = Some(column);
            let line = motion::vertical(view.text, at, down, lines, view.is_hidden)?;
            return Some((self.offset_at(view, line, column), Shape::Vertical));
        }
        match motion {
            Motion::RepeatFind { reverse } => {
                let find = self.find?;
                let find = if reverse { find.reversed() } else { find };
                find.run(view.text, at, true, times)
            }
            Motion::SearchNext { reverse } => {
                let search = shared.search.clone()?;
                shared.highlights = true;
                self.find_match(&search, view.text, at, reverse, times)
            }
            Motion::SearchWord { forward } => {
                let search = match Search::word_at(view.text, at, forward) {
                    Ok(search) => search?,
                    Err(error) => {
                        self.message = Some(error.into());
                        return None;
                    }
                };
                let start = search::word_range(view.text, at)?.start;
                shared.searches.add(search.pattern.source());
                shared.search = Some(search.clone());
                shared.highlights = true;
                self.find_match(&search, view.text, start, false, times)
            }
            Motion::RowUp | Motion::RowDown => {
                self.move_rows(motion == Motion::RowDown, at, times, view, shared)
            }
            Motion::ScreenTop | Motion::ScreenMiddle | Motion::ScreenBottom => {
                let (top, bottom) = view.screen;
                let step = |from, down, lines| {
                    motion::vertical(view.text, from, down, lines, view.is_hidden)
                };
                let line = match motion {
                    Motion::ScreenTop => step(top, true, times - 1),
                    Motion::ScreenBottom => step(bottom, false, times - 1),
                    _ => {
                        let last = bottom.max(top);
                        let lines = view.text[top..last].matches('\n').count();
                        step(top, true, lines / 2)
                    }
                };
                let line = line.unwrap_or(top).clamp(top, bottom.max(top));
                Some((first_non_blank(view.text, line), Shape::Linewise))
            }
            Motion::Mark { name, line } => {
                let Some(to) = self.marks.get(name, view.text) else {
                    self.message = Some(Message::NoMark(name));
                    return None;
                };
                Some(if line {
                    (first_non_blank(view.text, to), Shape::Linewise)
                } else {
                    (to, Shape::Exclusive)
                })
            }
            Motion::MatchingBracket => Some((brackets::matching(view, at)?, Shape::Inclusive)),
            _ => motion.run(view.text, at, count),
        }
    }

    /// 上下に動くときに保つ桁。
    fn kept_column(&self, view: &View, at: usize) -> Column {
        match self.column {
            Some(column @ (Column::At(_) | Column::End)) => column,
            Some(Column::Row(_)) | None => Column::At(column_of(view, at)),
        }
    }

    /// `gj`・`gk`。
    fn move_rows(
        &mut self,
        down: bool,
        at: usize,
        times: usize,
        view: &View,
        shared: &mut Shared,
    ) -> Option<(usize, Shape)> {
        let Some(rows) = view.rows else {
            let motion = if down { Motion::Down } else { Motion::Up };
            let (to, _) = self.motion_target(motion, at, view, shared)?;
            return Some((to, Shape::Exclusive));
        };
        let here = rows(at, 0);
        let x = match self.column {
            Some(Column::Row(x)) => x,
            _ => view.widths.width(&view.text[here.start.min(at)..at]),
        };
        self.column = Some(Column::Row(x));
        let by = times.cast_signed();
        let there = rows(at, if down { by } else { -by });
        if there == here {
            return None;
        }
        let row = &view.text[there.clone()];
        let to = there.start + view.widths.at(row, x);
        // 折り返しの境目は、次の行の先頭になる。
        let to = if to >= there.end && to > there.start {
            prev_char(view.text, to)
        } else {
            to
        };
        Some((to, Shape::Exclusive))
    }

    fn find_match(
        &mut self,
        search: &Search,
        text: &str,
        at: usize,
        reverse: bool,
        times: usize,
    ) -> Option<(usize, Shape)> {
        match search.find(text, at, reverse, times, search::TIME_LIMIT) {
            Ok(found) => Some((found?.start, Shape::Exclusive)),
            Err(error) => {
                self.message = Some(error.into());
                None
            }
        }
    }

    /// 操作を待っていれば `at` から `target` までに行い、そうでなければカーソルを移す。
    fn move_or_operate(&mut self, at: usize, target: usize, shape: Shape, view: &View) -> Outcome {
        let text = view.text;
        if let Some((operator, _)) = self.operator {
            let (first, last) = (at.min(target), at.max(target));
            let span = match shape {
                Shape::Linewise | Shape::Vertical => lines_of(text, first, last),
                Shape::Inclusive => chars(first..after_char(text, last)),
                Shape::Exact => chars(first..last),
                Shape::Exclusive => motion::exclusive_span(text, first, last),
            };
            return self.operate(operator, span, first, view);
        }
        match self.mode {
            Mode::Visual { anchor, kind, .. } => {
                // `$` は、改行まで選ぶ。
                let head = if self.column == Some(Column::End) {
                    target
                } else {
                    on_char(text, target)
                };
                self.select(anchor, head, kind, view)
            }
            Mode::Normal | Mode::Insert => put_cursor(target, text),
        }
    }

    /// テキストオブジェクトの範囲を、操作の対象か選択にする。
    fn take_span(&mut self, span: Span, view: &View) -> Outcome {
        if let Some((operator, _)) = self.operator {
            let start = span.range.start;
            return self.operate(operator, span, start, view);
        }
        if span.range.is_empty() {
            return Outcome::Nothing;
        }
        self.column = None;
        let last = prev_char(view.text, span.range.end);
        let kind = if self.is_block() {
            Kind::Block
        } else {
            span.kind
        };
        self.select(span.range.start, last, kind, view)
    }

    /// カーソルの行から `count` 行に行う。
    fn operate_on_lines(&mut self, operator: Operator, count: usize, view: &View) -> Outcome {
        let at = self.head(view);
        let last = motion::vertical(view.text, at, true, count - 1, None).unwrap_or(at);
        self.operate(operator, lines_of(view.text, at, last), at, view)
    }

    /// `span` に `operator` を行う。`cursor` は、写した後のカーソルの位置。
    fn operate(&mut self, operator: Operator, span: Span, cursor: usize, view: &View) -> Outcome {
        let text = view.text;
        let linewise = span.is_lines();
        let range = span.range;
        let was_visual = matches!(self.mode, Mode::Visual { .. });
        // 選んでいるときの数は、字下げの段数。
        let levels = if was_visual {
            self.count.unwrap_or(1)
        } else {
            1
        };
        self.leave_visual();
        if matches!(
            operator,
            Operator::Indent | Operator::Outdent | Operator::Reformat
        ) {
            let lines = line_start(text, range.start)..line_end(text, range.end);
            if operator == Operator::Reformat {
                return Outcome::Reformat(lines);
            }
            let indent = Indent {
                unit: view.unit,
                tab: view.widths.tab,
            };
            let change = shift(text, lines, levels, operator == Operator::Outdent, indent);
            if change.edits.is_empty() {
                return put_cursor(first_non_blank(text, range.start), text);
            }
            return Outcome::Change(change);
        }
        if operator == Operator::Yank {
            self.marks.yanked(range.clone());
        }
        if !range.is_empty() || linewise {
            let origin = if operator == Operator::Yank {
                Origin::Yank
            } else {
                Origin::Delete
            };
            self.taken = Some((register(&text[range.clone()], span.kind), origin));
        }
        match operator {
            Operator::Yank => put_cursor(cursor, text),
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
            _ => {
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
        view: &View,
        register: &Register,
    ) -> Outcome {
        let text = view.text;
        if register.text.is_empty() {
            return Outcome::Nothing;
        }
        if register.kind == Kind::Block {
            return self.put_block(at, after, count, view, register);
        }
        let repeated = register.text.repeat(count);
        if register.kind != Kind::Line {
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

    /// 選んだレジスタの、このカーソルに入れるもの。
    fn read_register(&self, view: &View, shared: &Shared) -> Register {
        if self.register == Some('/') {
            let search = shared.search.as_ref();
            let text = search.map_or("", |search| search.pattern.source());
            return Register::new(text, Kind::Char);
        }
        let register = shared.registers.read(self.register, view.clipboard);
        register.piece(view.rank, view.selections.len())
    }

    /// 選択を、写した文字に置き換える。`keep` なら、消えた文字を次に入れるものにする。
    fn put_over(
        &mut self,
        selected: &Span,
        keep: bool,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let text = view.text;
        let put = self.read_register(view, shared);
        if keep {
            let replaced = register(&text[selected.range.clone()], selected.kind);
            // 選んだレジスタから入れても、そのレジスタの中身は変えない。
            self.register = None;
            self.taken = Some((replaced, Origin::Delete));
        }
        self.leave_visual();
        let (new, first_line) = match (selected.is_lines(), put.kind == Kind::Line) {
            (_, false) => (put.text.to_string(), None),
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
        if let Mode::Visual { anchor, head, kind } = self.mode {
            if kind == Kind::Block {
                return self.replace_block(char, anchor, head, view);
            }
            let range = selected(text, anchor, head, kind).range;
            self.leave_visual();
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
        Outcome::Select(vec![(at..at, false)])
    }

    fn select(&mut self, anchor: usize, head: usize, kind: Kind, view: &View) -> Outcome {
        self.mode = Mode::Visual { anchor, head, kind };
        if kind == Kind::Block {
            return self.select_block(anchor, head, view);
        }
        let range = selected(view.text, anchor, head, kind).range;
        Outcome::Select(vec![(range, head < anchor)])
    }

    /// `line` から始まる行の、`column` の位置。
    fn offset_at(&self, view: &View, line: usize, column: Column) -> usize {
        let text = view.text;
        let end = line_end(text, line);
        match column {
            Column::End if self.operator.is_none() && self.mode != Mode::Normal => end,
            Column::End => on_char(text, end),
            Column::At(x) | Column::Row(x) => {
                on_char(text, line + view.widths.at(&text[line..end], x))
            }
        }
    }
}

/// `at` の文字の、見た目の桁。
fn column_of(view: &View, at: usize) -> usize {
    let start = line_start(view.text, at);
    view.widths.width(&view.text[start..at])
}

fn put_cursor(at: usize, text: &str) -> Outcome {
    let at = on_char(text, at);
    Outcome::Select(vec![(at..at, false)])
}

fn chars(range: Range<usize>) -> Span {
    Span {
        range,
        kind: Kind::Char,
    }
}

/// `first` と `last` のある行を含む、行ごとの範囲。
fn lines_of(text: &str, first: usize, last: usize) -> Span {
    Span {
        range: line_start(text, first)..line_end(text, last),
        kind: Kind::Line,
    }
}

/// 選択の範囲。矩形は、行ごとに扱う。
fn selected(text: &str, anchor: usize, head: usize, kind: Kind) -> Span {
    let (first, last) = (
        anchor.min(head).min(text.len()),
        anchor.max(head).min(text.len()),
    );
    if kind == Kind::Char {
        chars(first..next_char(text, last))
    } else {
        lines_of(text, first, last)
    }
}

fn register(text: &str, kind: Kind) -> Register {
    if kind == Kind::Line {
        Register::new(&format!("{text}\n"), Kind::Line)
    } else {
        Register::new(text, Kind::Char)
    }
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

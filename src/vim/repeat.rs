//! `.` での繰り返し。最後の変更を、打ったキーの並びとして覚える。
//!
//! 挿入モードで打った文字は部品が本文に入れるので、挿入の前後の本文の違いから求める。

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

use super::registers::Kind;
use super::text::{after_char, floor_boundary, line_start, prev_char};
use super::{Column, Key, Mode, Outcome, Shared, View, Vim, column_of, cursors, motion, typing};

/// 挿入の始まりの前から、消された文字を探す長さ。
const LOOK_BEHIND: usize = 1024;

/// 最後の変更。
#[derive(Clone, Debug, Default)]
pub struct LastChange {
    steps: Vec<Step>,
    count: Option<usize>,
    register: Option<char>,
    extent: Option<Extent>,
    inserted: Option<Inserted>,
}

/// 繰り返すときに、1 つずつ行うこと。
#[derive(Clone, Debug)]
pub enum Step {
    /// 回数・レジスタ・選択の大きさを戻す。
    Begin {
        count: Option<usize>,
        register: Option<char>,
        extent: Option<Extent>,
    },
    Key(Key),
    Search {
        input: String,
        forward: bool,
    },
    Type(Inserted),
}

/// ビジュアルモードで選んでいた大きさ。同じ大きさを、カーソルから選び直す。
#[derive(Clone, Copy, Debug)]
pub struct Extent {
    kind: Kind,
    /// 最初の行より後ろの行の数。
    lines: usize,
    /// 1 行なら文字の数。何行かなら、最後の行の文字の数。
    chars: usize,
    /// 矩形の幅（桁）。
    width: usize,
    to_end: bool,
}

/// 挿入モードで、本文に行ったこと。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inserted {
    /// カーソルの前から消した文字の数。
    erased: usize,
    text: String,
    /// カーソルの後ろに残った文字（自動で入った閉じ括弧など）。
    tail: String,
}

/// 挿入を始めたときの、最初のカーソルのまわり。
#[derive(Clone, Debug, Default)]
pub struct Insertion {
    at: usize,
    before: String,
    len: usize,
    cursors: usize,
    /// カーソルを動かしたので、ここからを、新しい挿入とみなす。
    is_moved: bool,
}

impl Insertion {
    /// `text` は、本文の `range` を取り出す。
    pub fn new(
        cursors: &[usize],
        len: usize,
        is_moved: bool,
        text: impl FnOnce(Range<usize>) -> String,
    ) -> Self {
        let at = cursors.iter().copied().min().unwrap_or(0);
        Self {
            at,
            before: text(at.saturating_sub(LOOK_BEHIND)..at),
            len,
            cursors: cursors.len().max(1),
            is_moved,
        }
    }

    /// いまの本文との違い。
    fn inserted(&self, view: &View) -> Inserted {
        let text = view.text;
        let cursors = view.selections.iter().map(cursors::cursor_of);
        let end = cursors.min().unwrap_or(0);
        let from = self.at - self.before.len();
        let now = text.get(from..end).unwrap_or_default();
        let same = self
            .before
            .bytes()
            .zip(now.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let same = floor_boundary(now, floor_boundary(&self.before, same));
        let erased = &self.before[same..];
        let typed = &now[same..];
        // 増えた長さから、カーソルの後ろに入ったものの長さを求める。
        let grown = (text.len() + self.cursors * erased.len()).checked_sub(self.len);
        let each = grown.map_or(0, |grown| grown / self.cursors);
        let tail_end = end + each.saturating_sub(typed.len());
        Inserted {
            erased: erased.graphemes(true).count(),
            text: typed.to_owned(),
            tail: text.get(end..tail_end).unwrap_or_default().to_owned(),
        }
    }
}

impl Vim {
    /// 命令の前の、選んでいる大きさ。
    pub(super) fn extent(&self, view: &View) -> Option<Extent> {
        let Mode::Visual { anchor, head, kind } = self.mode else {
            return None;
        };
        let text = view.text;
        let (first, last) = (
            anchor.min(head).min(text.len()),
            anchor.max(head).min(text.len()),
        );
        let lines = text[first..last].matches('\n').count();
        let from = if lines == 0 {
            first
        } else {
            line_start(text, last)
        };
        let (left, right) = (column_of(view, anchor), column_of(view, head));
        Some(Extent {
            kind,
            lines,
            chars: text[from..last].graphemes(true).count(),
            width: left.abs_diff(right),
            to_end: self.column == Some(Column::End),
        })
    }

    /// カーソルから、`extent` と同じ大きさを選ぶ。
    fn restore_extent(&mut self, extent: Extent, view: &View) -> Outcome {
        let text = view.text;
        let at = self.head(view);
        let line = motion::vertical(text, at, true, extent.lines, None).unwrap_or(at);
        let forward = |from: usize| (0..extent.chars).fold(from, |at, _| after_char(text, at));
        self.column = extent.to_end.then_some(Column::End);
        let head = match extent.kind {
            Kind::Line => line,
            Kind::Block => {
                let x = column_of(view, at) + extent.width;
                self.offset_at(view, line_start(text, line), Column::At(x))
            }
            Kind::Char if extent.to_end => super::line_end(text, line),
            Kind::Char if extent.lines == 0 => forward(at),
            Kind::Char => forward(line_start(text, line)),
        };
        self.select(at, head, extent.kind, view)
    }

    /// 打ったキーを、`.` のために覚える。命令の終わりで、変更だったら残す。
    pub(super) fn record(&mut self, step: Step, starts: bool, view: &View) {
        if self.is_repeating {
            return;
        }
        if starts {
            self.recording.steps.clear();
            self.recording.extent = self.extent(view);
        }
        self.recording.steps.push(step);
        self.recording.count = self.total_count();
        self.recording.register = self.register;
    }

    pub(super) fn keep_change(&mut self, was_insert: bool, outcome: &Outcome, shared: &mut Shared) {
        let is_change = matches!(outcome, Outcome::Change(_) | Outcome::Reformat(_))
            || (!was_insert && self.mode == Mode::Insert);
        if is_change && !self.is_repeating {
            shared.last_change = Some(LastChange {
                inserted: None,
                ..std::mem::take(&mut self.recording)
            });
        }
    }

    /// 挿入モードに入って本文が変わり終えたか、挿入の途中でカーソルだけが動いた。
    pub fn insertion_began(&mut self, insertion: Insertion) {
        self.insertion = Some(insertion);
    }

    pub(super) fn keep_insertion(&mut self, view: &View, shared: &mut Shared) {
        let Some(insertion) = self.insertion.take().filter(|_| !self.is_repeating) else {
            return;
        };
        let inserted = insertion.inserted(view);
        if insertion.is_moved {
            shared.last_change = Some(LastChange {
                steps: vec![Step::Key(Key::Char('i'))],
                ..LastChange::default()
            });
        }
        if let Some(last) = &mut shared.last_change {
            last.inserted = Some(inserted);
        }
    }

    /// 最後の変更を繰り返すために、順に [`Self::replay`] に渡すこと。`count` は、`.` の前に打った数。
    pub fn begin_repeat(&mut self, count: Option<usize>, shared: &mut Shared) -> Vec<Step> {
        let Some(last) = &mut shared.last_change else {
            return Vec::new();
        };
        if count.is_some() {
            last.count = count;
        }
        // `"1p` は、繰り返すたびに次の番号を入れる。
        let puts = matches!(last.steps[..], [Step::Key(Key::Char('p' | 'P'))]);
        if let Some(digit @ '1'..='8') = last.register.filter(|_| puts) {
            last.register = char::from_digit(digit as u32 - '0' as u32 + 1, 10);
        }
        self.is_repeating = true;
        let mut steps = vec![Step::Begin {
            count: last.count,
            register: last.register,
            extent: last.extent,
        }];
        steps.extend(last.steps.iter().cloned());
        if let Some(inserted) = &last.inserted {
            steps.push(Step::Type(inserted.clone()));
            steps.push(Step::Key(Key::Escape));
        }
        steps
    }

    pub fn replay(&mut self, step: &Step, view: &View, shared: &mut Shared) -> Outcome {
        match step {
            Step::Begin {
                count,
                register,
                extent,
            } => {
                let outcome = extent.map_or(Outcome::Nothing, |extent| {
                    self.for_each_cursor(view, shared, |vim, view, _| {
                        vim.restore_extent(extent, view)
                    })
                });
                self.count = *count;
                self.register = *register;
                outcome
            }
            // 変更ができず、挿入モードに入らなかった。
            Step::Key(Key::Escape) if self.mode != Mode::Insert => Outcome::Nothing,
            Step::Key(key) => self.press(*key, view, shared),
            Step::Search { input, forward } => match self.search(input, *forward, view, shared) {
                Ok(outcome) => outcome,
                Err(message) => {
                    self.forget_command();
                    self.refuse(message)
                }
            },
            Step::Type(inserted) if self.mode == Mode::Insert => {
                typing::type_text(view, inserted.erased, &inserted.text, &inserted.tail)
            }
            Step::Type(_) => Outcome::Nothing,
        }
    }

    pub fn end_repeat(&mut self) {
        self.is_repeating = false;
        self.forget_command();
    }
}

/// 挿入を終えたときのカーソル。行の先頭でなければ、1 文字戻る。
pub fn cursor_after_insertion(text: &str, cursor: usize) -> usize {
    if cursor > line_start(text, cursor) {
        prev_char(text, cursor)
    } else {
        cursor
    }
}

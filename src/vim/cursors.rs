//! 複数のカーソル。1 つのカーソルについて書いた命令をそれぞれに行い、結果を 1 つにまとめる。

use super::registers::{Kind, Register};
use super::text::prev_char;
use super::{Column, Mode, Outcome, Selection, Shared, View, Vim};
use crate::editing::{Edit, TextChange};

/// カーソルごとに違う状態。
#[derive(Clone, Copy, Debug, Default)]
pub struct Caret {
    mode: Mode,
    column: Option<Column>,
}

/// vim のキーの外で変わった選択。
#[derive(Clone, Copy, Debug)]
pub struct Picked {
    /// 選んだ最初と最後の文字。選んでいなければ、どちらもカーソルの位置。
    pub first: usize,
    pub last: usize,
    /// カーソルが前の端にあるか。
    pub reversed: bool,
    pub is_empty: bool,
}

impl Picked {
    fn mode(self) -> Mode {
        let (anchor, head) = if self.reversed {
            (self.last, self.first)
        } else {
            (self.first, self.last)
        };
        Mode::Visual {
            anchor,
            head,
            kind: Kind::Char,
        }
    }
}

pub fn cursor_of((range, reversed): &Selection) -> usize {
    if *reversed { range.start } else { range.end }
}

/// 1 つのカーソルに命令を行った結果。
struct Done {
    /// [`View::selections`] での番号。
    ix: usize,
    rank: usize,
    outcome: Outcome,
    caret: Caret,
    vim: Option<Vim>,
}

impl Vim {
    /// vim のキーの外で選択が変わった。主なカーソルが先頭。
    pub fn selection_changed(&mut self, picked: &[Picked]) {
        if self.mode == Mode::Insert {
            return;
        }
        let Some((primary, others)) = picked.split_first() else {
            return;
        };
        self.column = None;
        // 選んでいないカーソルだけなら、ノーマルモード。
        let is_visual = !primary.is_empty;
        let mode = |picked: &Picked| {
            if is_visual {
                picked.mode()
            } else {
                Mode::Normal
            }
        };
        self.mode = mode(primary);
        self.others = others
            .iter()
            .map(|picked| Caret {
                mode: mode(picked),
                column: None,
            })
            .collect();
    }

    /// ビジュアルモードのカーソルのある文字。[`View::selections`] と同じ順。
    pub fn heads(&self) -> Vec<Option<usize>> {
        let modes = self.others.iter().map(|caret| caret.mode);
        std::iter::once(self.mode)
            .chain(modes)
            .map(|mode| match mode {
                Mode::Visual { head, .. } => Some(head),
                Mode::Normal | Mode::Insert => None,
            })
            .collect()
    }

    /// `selection` のカーソルの状態。部品が選択をまとめて、覚えているものと合わなくなったときに使う。
    fn caret_of(&self, text: &str, selection: &Selection) -> Caret {
        let (range, reversed) = selection;
        let mode = match self.mode {
            Mode::Visual { kind, .. } => {
                let last = if range.is_empty() {
                    range.start
                } else {
                    prev_char(text, range.end)
                };
                let (anchor, head) = if *reversed {
                    (last, range.start)
                } else {
                    (range.start, last)
                };
                Mode::Visual { anchor, head, kind }
            }
            mode => mode,
        };
        Caret { mode, column: None }
    }

    /// すべてのカーソルに `run` を行う。
    pub(super) fn for_each_cursor(
        &mut self,
        view: &View,
        shared: &mut Shared,
        run: impl Fn(&mut Self, &View, &mut Shared) -> Outcome,
    ) -> Outcome {
        let mut others = std::mem::take(&mut self.others);
        // 矩形は行ごとの選択で見せているが、カーソルは 1 つ。
        let head = self.block_head().map(|head| head.min(view.text.len()));
        let single = head.map(|head| [(head..head, false)]);
        let view = &match &single {
            Some(single) => View {
                selections: single,
                cursor: single[0].0.start,
                ..*view
            },
            None => *view,
        };
        let count = view.selections.len();
        if count <= 1 {
            let outcome = run(self, view, shared);
            if let Some((register, origin)) = self.taken.take() {
                shared.registers.write(self.register, register, origin);
            }
            return outcome;
        }
        if others.len() + 1 != count {
            let selections = view.selections[1..].iter();
            others = selections
                .map(|selection| self.caret_of(view.text, selection))
                .collect();
        }
        let name = self.register;
        // 主なカーソルのほかは、前から順に並んでいる。
        let before_primary = view.selections[1..]
            .partition_point(|(range, _)| range.start < view.selections[0].0.start);
        let base = self.clone();
        let mut done = Vec::with_capacity(count);
        for (ix, caret) in others.iter().enumerate() {
            let mut vim = base.clone();
            vim.mode = caret.mode;
            vim.column = caret.column;
            let rank = ix + usize::from(ix >= before_primary);
            let view = View {
                cursor: cursor_of(&view.selections[ix + 1]),
                rank,
                ..*view
            };
            let outcome = run(&mut vim, &view, shared);
            done.push(Done {
                ix: ix + 1,
                rank,
                outcome,
                caret: Caret::default(),
                vim: Some(vim),
            });
        }
        // 検索など、共に使うものは、主なカーソルの結果を残すため最後に行う。
        let view = View {
            rank: before_primary,
            ..*view
        };
        let outcome = run(self, &view, shared);
        if !matches!(
            outcome,
            Outcome::Nothing | Outcome::Select(_) | Outcome::Change(_)
        ) {
            self.others = others;
            return outcome;
        }
        done.insert(
            0,
            Done {
                ix: 0,
                rank: before_primary,
                outcome,
                caret: Caret::default(),
                vim: None,
            },
        );
        self.finish(done, name, &view, shared)
    }

    fn finish(
        &mut self,
        mut done: Vec<Done>,
        name: Option<char>,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let mut taken = Vec::new();
        for item in &mut done {
            let vim = item.vim.as_mut().unwrap_or(self);
            item.caret = Caret {
                mode: vim.mode,
                column: vim.column,
            };
            if let Some((register, origin)) = vim.taken.take() {
                taken.push((item.rank, register, origin));
            }
        }
        taken.sort_by_key(|(rank, ..)| *rank);
        if let Some((_, _, origin)) = taken.first() {
            let origin = *origin;
            let pieces: Vec<Register> = taken.into_iter().map(|(_, piece, _)| piece).collect();
            let register = Register::joined(&pieces);
            shared.registers.write(name, register, origin);
        }

        // 挿入を始めたら、対象のなかったカーソルには文字を入れない。
        if done.iter().any(|item| item.caret.mode == Mode::Insert) {
            done.retain(|item| item.caret.mode == Mode::Insert);
        }
        let primary = done[0].caret;
        if done.iter().all(|item| item.outcome == Outcome::Nothing) {
            self.mode = primary.mode;
            self.others = done[1..].iter().map(|item| item.caret).collect();
            return Outcome::Nothing;
        }

        let mut changes = Vec::with_capacity(done.len());
        let mut selections = Vec::with_capacity(done.len());
        for item in &mut done {
            let mut selection = view.selections[item.ix].clone();
            let mut change = None;
            match std::mem::replace(&mut item.outcome, Outcome::Nothing) {
                Outcome::Select(selected) => {
                    selection = selected.into_iter().next().unwrap_or(selection);
                }
                Outcome::Change(made) => change = Some(made),
                _ => {}
            }
            selections.push(selection);
            changes.push(change);
        }
        self.mode = primary.mode;
        self.column = primary.column;
        if changes.iter().all(Option::is_none) {
            // 部品は、主なカーソルのほかを前から順に並べ直す。
            let mut rest: Vec<_> = selections
                .drain(1..)
                .zip(done[1..].iter().map(|item| item.caret))
                .collect();
            rest.sort_by_key(|((range, _), _)| range.start);
            for (selection, caret) in rest {
                selections.push(selection);
                self.others.push(caret);
            }
            return Outcome::Select(selections);
        }
        Outcome::Change(merge(changes, &selections))
    }
}

/// カーソルごとに求めた変更を 1 つにまとめる。重なるものは 1 度だけ行う。変更のないカーソルは、
/// `selections` の文字の所に残す。
fn merge(changes: Vec<Option<TextChange>>, selections: &[Selection]) -> TextChange {
    struct Merged {
        edit: Edit,
        /// この変更に、カーソルの位置を合わせるもの。
        leader: usize,
    }
    let mut edits: Vec<(Edit, usize)> = Vec::new();
    let mut after = Vec::with_capacity(changes.len());
    for (ix, change) in changes.into_iter().enumerate() {
        let mut own = None;
        if let Some(change) = change {
            own = Some((
                change.edits.first().map_or(0, |edit| edit.range.start),
                change.selections.into_iter().next().unwrap_or_default(),
            ));
            edits.extend(change.edits.into_iter().map(|edit| (edit, ix)));
        }
        after.push(own);
    }
    edits.sort_by_key(|(edit, _)| (edit.range.start, edit.range.end));
    let mut merged: Vec<Merged> = Vec::new();
    // 重なったために行わないカーソルが、代わりに従うカーソル。
    let mut follows: Vec<usize> = (0..after.len()).collect();
    for (edit, ix) in edits {
        if let Some(last) = merged.last_mut().filter(|last| last.leader != ix) {
            let is_same = last.edit == edit;
            if is_same || edit.range.start < last.edit.range.end {
                if edit.text.is_empty() && last.edit.text.is_empty() {
                    last.edit.range.end = last.edit.range.end.max(edit.range.end);
                }
                follows[ix] = last.leader;
                continue;
            }
        }
        merged.push(Merged { edit, leader: ix });
    }
    let shift = |at: usize, is_own: &dyn Fn(usize) -> bool| {
        let (mut added, mut removed) = (0, 0);
        for Merged { edit, leader } in &merged {
            if is_own(*leader) {
                continue;
            }
            if edit.range.end > at {
                return (at.min(edit.range.start), added, removed);
            }
            added += edit.text.len();
            removed += edit.range.len();
        }
        (at, added, removed)
    };
    let selections = follows
        .iter()
        .enumerate()
        .map(|(ix, leader)| {
            if let Some((start, selection)) = &after[*leader] {
                let (_, added, removed) = shift(*start, &|other| other == *leader);
                let moved = |at: usize| (at + added).saturating_sub(removed);
                moved(selection.start)..moved(selection.end)
            } else {
                let moved = |at: usize| {
                    let (at, added, removed) = shift(at, &|_| false);
                    (at + added).saturating_sub(removed)
                };
                let cursor = moved(cursor_of(&selections[ix]));
                cursor..cursor
            }
        })
        .collect();
    TextChange {
        edits: merged.into_iter().map(|merged| merged.edit).collect(),
        selections,
    }
}

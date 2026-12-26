//! 矩形の選択（⌃V）。論理上のカーソルは 1 つで、行ごとの範囲を桁から求める。

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

use super::column::CELL;
use super::indent::{blanks_within, compact};
use super::registers::{Kind, Origin, Register};
use super::text::{line_break_end, line_end, line_start, next_char, on_char};
use super::{
    Case, Column, Message, Mode, Outcome, Selection, Shared, View, Vim, change, column_of,
    put_cursor, recase,
};
use crate::editing::{Edit, TextChange};

/// 部品に見せる選択や、文字を入れるカーソルの数の上限。
const MAX_CARETS: usize = 1000;

struct Row {
    /// 矩形に入る文字。行が短ければ、行の終わりで空。
    range: Range<usize>,
    line: Range<usize>,
}

struct Block {
    /// 左と右の端の桁。
    left: usize,
    right: usize,
    /// `$` で、どの行も終わりまで選んでいる。
    to_end: bool,
    rows: Vec<Row>,
}

impl Block {
    fn new(view: &View, anchor: usize, head: usize, to_end: bool) -> Self {
        let text = view.text;
        let cells = |at: usize| {
            let left = column_of(view, at);
            let start = line_start(text, at);
            let end = next_char(text, at).min(line_end(text, at)).max(at);
            (left, view.widths.width(&text[start..end]).max(left + CELL))
        };
        let (a, b) = (
            cells(anchor.min(text.len())),
            cells(on_char(text, head.min(text.len()))),
        );
        let (left, right) = (a.0.min(b.0), a.1.max(b.1));
        let (first, last) = (anchor.min(head), anchor.max(head).min(text.len()));
        let mut rows = Vec::new();
        let mut line = line_start(text, first);
        loop {
            let end = line_end(text, line);
            let content = &text[line..end];
            let start = line + view.widths.at(content, left);
            let stop = if to_end {
                end
            } else {
                // 右の端の桁から始まる文字は含めない。
                line + view.widths.at(content, right)
            };
            rows.push(Row {
                range: start..stop.max(start),
                line: line..end,
            });
            let next = line_break_end(text, end);
            if next == end || next > last {
                break;
            }
            line = next;
        }
        Self {
            left,
            right,
            to_end,
            rows,
        }
    }

    fn first(&self) -> usize {
        self.rows[0].range.start
    }

    fn register(&self, text: &str) -> Register {
        let rows: Vec<&str> = self
            .rows
            .iter()
            .map(|row| &text[row.range.clone()])
            .collect();
        Register::new(&rows.join("\n"), Kind::Block)
    }

    /// 行ごとに `new` で置き換える。変わらない行には触らない。
    fn replace(&self, text: &str, new: impl Fn(&Row) -> String) -> Vec<Edit> {
        let edits = self.rows.iter().filter_map(|row| {
            let new = new(row);
            (text[row.range.clone()] != *new).then(|| Edit {
                range: row.range.clone(),
                text: new,
            })
        });
        edits.collect()
    }
}

impl Vim {
    pub(super) fn is_block(&self) -> bool {
        matches!(
            self.mode,
            Mode::Visual {
                kind: Kind::Block,
                ..
            }
        )
    }

    /// 矩形を選んでいる間の、カーソルのある文字。
    pub fn block_head(&self) -> Option<usize> {
        match self.mode {
            Mode::Visual {
                head,
                kind: Kind::Block,
                ..
            } => Some(head),
            _ => None,
        }
    }

    /// 矩形を、行ごとの選択として部品に見せる。
    pub(super) fn select_block(&self, anchor: usize, head: usize, view: &View) -> Outcome {
        let to_end = self.column == Some(Column::End);
        let block = Block::new(view, anchor, head, to_end);
        let on_head = |row: &Row| row.line.start <= head && head <= row.line.end;
        let own = block.rows.iter().position(on_head).unwrap_or(0);
        let reversed = !to_end && column_of(view, head) < column_of(view, anchor);
        let mut selections: Vec<Selection> = vec![(block.rows[own].range.clone(), reversed)];
        let first = own.saturating_sub(MAX_CARETS / 2);
        let shown = block.rows.iter().enumerate().skip(first).take(MAX_CARETS);
        selections.extend(
            shown
                .filter(|(ix, row)| *ix != own && !row.range.is_empty())
                .map(|(_, row)| (row.range.clone(), reversed)),
        );
        Outcome::Select(selections)
    }

    /// 矩形に対する命令。行ごとの選択と同じに扱うものは `None`。
    pub(super) fn press_in_block(
        &mut self,
        char: char,
        anchor: usize,
        head: usize,
        view: &View,
        shared: &mut Shared,
    ) -> Option<Outcome> {
        let text = view.text;
        let to_end = self.column == Some(Column::End) || matches!(char, 'C' | 'D');
        let block = Block::new(view, anchor, head, to_end);
        let cursor = block.first();
        let taken = |origin| Some((block.register(text), origin));
        Some(match char {
            'd' | 'x' | 'X' | 'D' => {
                self.taken = taken(Origin::Delete);
                self.leave_visual();
                edit(text, block.replace(text, |_| String::new()), cursor)
            }
            'y' | 'Y' => {
                self.taken = taken(Origin::Yank);
                self.leave_visual();
                put_cursor(cursor, text)
            }
            'c' | 's' | 'C' => {
                if block.rows.len() > MAX_CARETS {
                    return Some(self.refuse(Message::TooManyLines));
                }
                self.taken = taken(Origin::Delete);
                let rows = block.rows.iter().filter(|row| !row.range.is_empty());
                let edits = rows.map(|row| (row.range.clone(), String::new()));
                self.insert_in_rows(edits.collect(), view)
            }
            'I' | 'A' => {
                if block.rows.len() > MAX_CARETS {
                    return Some(self.refuse(Message::TooManyLines));
                }
                let edits = carets(&block, char == 'A', view);
                self.insert_in_rows(edits, view)
            }
            '~' | 'u' | 'U' => {
                let case = match char {
                    '~' => Case::Toggle,
                    'u' => Case::Lower,
                    _ => Case::Upper,
                };
                self.leave_visual();
                let edits = block.replace(text, |row| recase(&text[row.range.clone()], case));
                edit(text, edits, cursor)
            }
            '>' | '<' => {
                let levels = self.count.unwrap_or(1);
                self.leave_visual();
                shift_rows(&block, char == '<', levels, view)
            }
            'p' | 'P' => self.put_over_block(&block, char == 'p', view, shared),
            'O' => {
                // 同じ行の、反対の角へ移る。
                let at = |line: usize, x: usize| {
                    let start = line_start(text, line);
                    let end = line_end(text, line);
                    on_char(text, start + view.widths.at(&text[start..end], x))
                };
                let (left, right) = (column_of(view, anchor), column_of(view, head));
                let (anchor, head) = (at(anchor, right), at(head, left));
                return Some(self.select(anchor, head, Kind::Block, view));
            }
            _ => return None,
        })
    }

    /// `edits` を行い、それぞれの後ろにカーソルを置いて挿入を始める。
    fn insert_in_rows(&mut self, edits: Vec<(Range<usize>, String)>, view: &View) -> Outcome {
        let Some(first) = edits.first() else {
            return Outcome::Nothing;
        };
        self.block_insert = Some(first.0.start + first.1.len());
        self.leave_visual();
        self.mode = Mode::Insert;
        let (mut added, mut removed) = (0, 0);
        let mut selections = Vec::with_capacity(edits.len());
        for (range, new) in &edits {
            added += new.len();
            let at = range.start + added - removed;
            removed += range.len();
            selections.push(at..at);
        }
        let edits: Vec<Edit> = edits
            .into_iter()
            .filter(|(range, new)| !range.is_empty() || !new.is_empty())
            .map(|(range, text)| Edit { range, text })
            .collect();
        if edits.is_empty() {
            let cursors = selections.into_iter().map(|range| (range, false));
            return Outcome::Select(cursors.collect());
        }
        debug_assert!(edits.iter().all(|edit| edit.range.end <= view.text.len()));
        Outcome::Change(TextChange { edits, selections })
    }

    /// 矩形を、写した文字に置き換える。
    fn put_over_block(
        &mut self,
        block: &Block,
        keep: bool,
        view: &View,
        shared: &mut Shared,
    ) -> Outcome {
        let text = view.text;
        let put = self.read_register(view, shared);
        if keep {
            self.register = None;
            self.taken = Some((block.register(text), Origin::Delete));
        }
        self.leave_visual();
        let rows: Vec<&str> = put.text.split('\n').collect();
        let edits = match put.kind {
            // 1 行の文字は、どの行にも入れる。
            Kind::Char if rows.len() == 1 => block.replace(text, |_| put.text.to_string()),
            Kind::Block if rows.len() <= block.rows.len() => {
                let mut rows = rows.into_iter();
                let edits = block.rows.iter().map(|row| Edit {
                    range: row.range.clone(),
                    text: rows.next().unwrap_or_default().to_owned(),
                });
                edits.collect()
            }
            Kind::Char => {
                let mut edits = block.replace(text, |_| String::new());
                edits.retain(|edit| edit.range.start != block.first());
                edits.insert(
                    0,
                    Edit {
                        range: block.rows[0].range.clone(),
                        text: put.text.to_string(),
                    },
                );
                edits
            }
            // 矩形を消し、行は、その後ろに入れる。
            Kind::Line => {
                let mut edits = block.replace(text, |_| String::new());
                let end = block.rows.last().map_or(0, |row| row.line.end);
                let lines = put.text.strip_suffix('\n').unwrap_or(&put.text);
                edits.push(Edit {
                    range: end..end,
                    text: format!("\n{lines}"),
                });
                edits
            }
            Kind::Block => {
                // 入れる行のほうが多ければ、残りは下の行の同じ桁に入れる。
                let (over, below) = rows.split_at(block.rows.len());
                let mut edits: Vec<Edit> = block
                    .rows
                    .iter()
                    .zip(over)
                    .map(|(row, new)| Edit {
                        range: row.range.clone(),
                        text: (*new).to_owned(),
                    })
                    .collect();
                let end = block.rows.last().map_or(0, |row| row.line.end);
                edits.extend(put_rows(view, end, true, below, block.left, 1));
                edits
            }
        };
        edit(text, edits, block.first())
    }

    /// 矩形を写したレジスタを、カーソルの後ろ（`after`）か前に入れる。
    pub(super) fn put_block(
        &mut self,
        at: usize,
        after: bool,
        count: usize,
        view: &View,
        register: &Register,
    ) -> Outcome {
        self.column = None;
        let text = view.text;
        let at = if after {
            super::after_char(text, at)
        } else {
            at
        };
        let rows: Vec<&str> = register.text.split('\n').collect();
        let edits = put_rows(view, at, false, &rows, column_of(view, at), count);
        edit(text, edits, at)
    }

    /// 矩形の文字を、`char` に置き換える。
    pub(super) fn replace_block(
        &mut self,
        char: char,
        anchor: usize,
        head: usize,
        view: &View,
    ) -> Outcome {
        let text = view.text;
        let block = Block::new(view, anchor, head, self.column == Some(Column::End));
        self.leave_visual();
        let edits = block.replace(text, |row| {
            let chars = text[row.range.clone()].graphemes(true).count();
            char.to_string().repeat(chars)
        });
        edit(text, edits, block.first())
    }
}

/// 行ごとの、文字を入れる位置と、その前に足す空白。
fn carets(block: &Block, after: bool, view: &View) -> Vec<(Range<usize>, String)> {
    let text = view.text;
    let rows = block.rows.iter();
    if !after {
        // 左の端に届かない行には入れない。
        return rows
            .filter(|row| {
                row.range.start < row.line.end
                    || view.widths.width(&text[row.line.clone()]) >= block.left
            })
            .map(|row| (row.range.start..row.range.start, String::new()))
            .collect();
    }
    rows.map(|row| {
        if block.to_end {
            return (row.line.end..row.line.end, String::new());
        }
        let at = row.range.end;
        let width = view.widths.width(&text[row.line.start..at]);
        let missing = if at == row.line.end {
            block.right.saturating_sub(width).div_ceil(CELL)
        } else {
            0
        };
        (at..at, " ".repeat(missing))
    })
    .collect()
}

/// 左の端の桁から、字下げを足すか取り除く。
fn shift_rows(block: &Block, outwards: bool, levels: usize, view: &View) -> Outcome {
    let text = view.text;
    let width = if view.unit == "\t" {
        view.widths.tab
    } else {
        view.unit.len()
    } * levels;
    let rows = block
        .rows
        .iter()
        .filter(|row| row.range.start < row.line.end);
    let edits = rows
        .filter_map(|row| {
            let at = row.range.start;
            if !outwards {
                return Some(Edit {
                    range: at..at,
                    text: view.unit.repeat(levels),
                });
            }
            let removed = blanks_within(&text[at..row.line.end], width, view.widths.tab);
            (removed > 0).then(|| Edit {
                range: at..at + removed,
                text: String::new(),
            })
        })
        .collect();
    edit(text, edits, block.first())
}

/// `at` の行（`below` なら、その次の行）から 1 行ずつ、桁 `x` に `rows` を入れる編集。短い行は空白で埋める。
fn put_rows(
    view: &View,
    at: usize,
    below: bool,
    rows: &[&str],
    x: usize,
    count: usize,
) -> Vec<Edit> {
    let text = view.text;
    let widest = rows.iter().map(|row| view.widths.width(row)).max();
    let widest = widest.unwrap_or(0);
    let mut edits: Vec<Edit> = Vec::with_capacity(rows.len());
    let mut line = Some(line_start(text, at));
    // 改行で終わる本文の最後の、空の行は使わない。
    let next = |line: usize| {
        let end = line_end(text, line);
        let next = line_break_end(text, end);
        (next > end && next < text.len()).then_some(next)
    };
    if below {
        line = line.and_then(next);
    }
    let blanks = |cells: usize| " ".repeat(cells.div_ceil(CELL));
    for row in rows {
        let padding = blanks(widest.saturating_sub(view.widths.width(row)));
        let repeated = |last_padding: &str| {
            let mut new = format!("{row}{padding}").repeat(count.saturating_sub(1));
            new.push_str(row);
            new.push_str(last_padding);
            new
        };
        let Some(start) = line else {
            // 足りない行は、本文の終わりに足す。
            let end = text.strip_suffix('\n').map_or(text.len(), str::len);
            let new = format!("\n{}{}", blanks(x), repeated(""));
            match edits.last_mut().filter(|edit| edit.range == (end..end)) {
                Some(edit) => edit.text.push_str(&new),
                None => edits.push(Edit {
                    range: end..end,
                    text: new,
                }),
            }
            continue;
        };
        let end = line_end(text, start);
        let content = &text[start..end];
        let put = start + view.widths.at(content, x);
        let width = view.widths.width(&text[start..put]);
        let before = blanks(x.saturating_sub(width));
        let new = if put < end {
            repeated(&padding)
        } else {
            format!("{before}{}", repeated(""))
        };
        edits.push(Edit {
            range: put..put,
            text: new,
        });
        line = next(start);
    }
    edits
}

fn edit(text: &str, edits: Vec<Edit>, cursor: usize) -> Outcome {
    if edits.is_empty() {
        return put_cursor(cursor, text);
    }
    if let [only] = &*edits {
        let after = super::edited(text, &only.range, &only.text);
        return change(only.range.clone(), &only.text, on_char(&after, cursor));
    }
    // 最初の行の編集だけが、カーソルの行の長さを変える。
    let line = line_end(text, cursor);
    let first = edits.iter().take_while(|edit| edit.range.start <= line);
    let mut start = line_start(text, cursor);
    let mut after = String::new();
    for edit in first {
        if edit.text.contains('\n') {
            break;
        }
        after.push_str(&text[start..edit.range.start]);
        after.push_str(&edit.text);
        start = edit.range.end;
    }
    after.push_str(&text[start.min(line)..line]);
    let line_at = line_start(text, cursor);
    let cursor = line_at + on_char(&after, cursor - line_at);
    Outcome::Change(TextChange {
        edits: compact(text, edits),
        selections: std::iter::once(cursor..cursor).collect(),
    })
}

//! マーク（`m`・`'`・`` ` ``）。本文の編集に合わせてずらす。

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use super::registers::Kind;
use super::text::{floor_boundary, line_end, line_start};

/// 1 つのファイルのマーク。大文字のものも、開いている間の位置はここに持つ。
#[derive(Clone, Default)]
pub struct Marks {
    named: HashMap<char, usize>,
    /// 最後に離れた位置（`''`）。
    previous: Option<usize>,
    /// 最後に変えた位置（`'.`）と、変えたか写した範囲（`'[`・`']`）。
    changed: Option<usize>,
    area: Option<Range<usize>>,
    /// 最後にビジュアルモードで選んだもの（`gv`・`'<`・`'>`）。
    pub visual: Option<Chosen>,
}

/// ビジュアルモードで選んだもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub anchor: usize,
    pub head: usize,
    pub kind: Kind,
    /// `$` で、行の終わりまで選んでいる。
    pub to_end: bool,
}

/// 大文字のマークのあるファイルと、付けたときの行と列（文字）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMark {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
}

impl Marks {
    pub fn is_name(name: char) -> bool {
        name.is_ascii_alphabetic() || matches!(name, '\'' | '`')
    }

    pub fn set(&mut self, name: char, at: usize) {
        if matches!(name, '\'' | '`') {
            self.previous = Some(at);
        } else {
            self.named.insert(name, at);
        }
    }

    pub fn get(&self, name: char, text: &str) -> Option<usize> {
        let at = match name {
            '\'' | '`' => self.previous,
            '.' => self.changed,
            '[' => self.area.as_ref().map(|area| area.start),
            ']' => self
                .area
                .as_ref()
                .map(|area| area.end.max(area.start + 1) - 1),
            '<' | '>' => self.visual.map(|chosen| {
                let (first, last) = (
                    chosen.anchor.min(chosen.head),
                    chosen.anchor.max(chosen.head),
                );
                match (name, chosen.kind) {
                    ('<', Kind::Line) => line_start(text, floor_boundary(text, first)),
                    ('<', _) => first,
                    (_, Kind::Line) => line_end(text, floor_boundary(text, last)),
                    _ => last,
                }
            }),
            name => self.named.get(&name).copied(),
        }?;
        Some(floor_boundary(text, at))
    }

    pub fn left(&mut self, at: usize) {
        self.previous = Some(at);
    }

    pub fn yanked(&mut self, area: Range<usize>) {
        self.area = Some(area);
    }

    /// 本文の `old` が `new_len` バイトの文字に置き換わった。`extends` なら、前の変更の続き。
    pub fn edited(&mut self, old: &Range<usize>, new_len: usize, extends: bool) {
        let moved = |at: usize| {
            if at < old.start {
                at
            } else if at >= old.end {
                at - old.len() + new_len
            } else {
                old.start
            }
        };
        for at in self.named.values_mut() {
            *at = moved(*at);
        }
        self.previous = self.previous.map(moved);
        if let Some(chosen) = &mut self.visual {
            chosen.anchor = moved(chosen.anchor);
            chosen.head = moved(chosen.head);
        }
        let new = old.start..old.start + new_len;
        self.area = Some(match self.area.take().filter(|_| extends) {
            Some(area) => area.start.min(new.start)..moved(area.end).max(new.end),
            None => new,
        });
        self.changed = Some(old.start);
    }
}

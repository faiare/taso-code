//! 本文の編集に、行に付けた印（ブレークポイントなど）を付いていかせる計算。

use std::ops::RangeInclusive;

use gpui_kit::component::input::{InputEditsEvent, Rope};

/// 1 か所の編集。行は 0 から、桁はバイトで数える。
#[derive(Clone, Copy, Debug)]
pub struct LineEdit {
    start: (u32, usize),
    old_end: (u32, usize),
    new_end: (u32, usize),
}

impl LineEdit {
    /// 部品の知らせる編集と、それぞれの直後の本文。
    pub fn each(event: &InputEditsEvent) -> impl Iterator<Item = (Self, &Rope)> {
        event.edits().iter().map(|(edit, text)| {
            let point = |row, column| (u32::try_from(row).unwrap_or(u32::MAX), column);
            let edit = Self {
                start: point(edit.start_position.row, edit.start_position.column),
                old_end: point(edit.old_end_position.row, edit.old_end_position.column),
                new_end: point(edit.new_end_position.row, edit.new_end_position.column),
            };
            (edit, text)
        })
    }

    /// 部品の知らせる編集のうち、行がずれうるもの。
    pub fn of(event: &InputEditsEvent) -> Vec<Self> {
        Self::each(event)
            .map(|(edit, _)| edit)
            .filter(Self::changes_lines)
            .collect()
    }

    /// 編集した後の本文で、書き換わった行（0 から数える）。
    pub fn changed_rows(&self) -> RangeInclusive<usize> {
        let row = |row| usize::try_from(row).unwrap_or(usize::MAX);
        row(self.start.0)..=row(self.new_end.0)
    }

    /// 行の数か、行の頭からの編集で、行がずれうるか。1 行の中で打つだけなら `false`。
    pub fn changes_lines(&self) -> bool {
        self.start.0 != self.old_end.0 || self.start.0 != self.new_end.0
    }

    /// `line`（1 から数える）の、編集した後の行。消えたら `None`。
    pub fn moved(&self, line: u32) -> Option<u32> {
        let row = line - 1;
        let (start, old_end, new_end) = (self.start, self.old_end, self.new_end);
        // 行の頭より前か、その行の途中から後ろだけの編集なら、行の中身は残る。
        let keeps_head = row < start.0 || row == start.0 && start.1 > 0;
        // 編集の終わりが行の頭か途中なら、残りは編集の終わった行に続く。
        let keeps_tail = row >= old_end.0;
        let moved = if keeps_head {
            row
        } else if keeps_tail {
            row - old_end.0 + new_end.0
        } else if new_end == start {
            // 行ごと消した。
            return None;
        } else {
            // 書き換えた。同じ順の行に残す。
            row.min(new_end.0)
        };
        Some(moved + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::LineEdit;

    #[test]
    fn lines_follow_edits() {
        for (start, old_end, new_end, line, moved) in [
            // 前の行に、1 行足す。
            ((0, 3), (0, 3), (1, 0), 3, Some(4)),
            // 行の頭で改行すると、下に押される。
            ((2, 0), (2, 0), (3, 0), 3, Some(4)),
            // 行の途中で改行しても、残る。
            ((2, 5), (2, 5), (3, 2), 3, Some(3)),
            // 後の行の編集では、動かない。
            ((4, 0), (5, 0), (4, 0), 3, Some(3)),
            // その行ごと消す。
            ((2, 0), (3, 0), (2, 0), 3, None),
            // 消した行のすぐ後ろは、詰まる。
            ((1, 0), (2, 0), (1, 0), 3, Some(2)),
            // 前の行の終わりから消すと、前の行につながる。
            ((1, 4), (2, 0), (1, 4), 3, Some(2)),
            // まとめて書き換えたら、同じ順の行に残す。
            ((0, 0), (9, 0), (9, 0), 3, Some(3)),
            ((0, 0), (9, 0), (1, 0), 3, Some(2)),
        ] {
            let edit = LineEdit {
                start,
                old_end,
                new_end,
            };
            assert_eq!(edit.moved(line), moved, "{edit:?}");
        }
    }
}

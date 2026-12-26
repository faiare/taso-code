//! 見た目の桁。タブと全角の文字の幅を数える。

use unicode_segmentation::UnicodeSegmentation as _;
use unicode_width::UnicodeWidthStr as _;

/// 半角 1 文字の幅。全角の幅がちょうど 2 倍でないフォントでも位置が合うよう、細かく数える。
pub const CELL: usize = 100;

/// 文字の幅。
#[derive(Clone, Copy, Debug)]
pub struct Widths {
    /// タブの間隔（半角の文字の数）。
    pub tab: usize,
    /// 全角 1 文字の幅（[`CELL`] を半角 1 文字とする）。
    pub wide: usize,
}

impl Widths {
    /// `x` から始まる `grapheme` の終わり。
    fn end(self, x: usize, grapheme: &str) -> usize {
        if grapheme == "\t" {
            let stop = self.tab.max(1) * CELL;
            return (x / stop + 1) * stop;
        }
        x + match grapheme.width() {
            0 => 0,
            1 => CELL,
            _ => self.wide,
        }
    }

    /// `line` の文字の、位置と、始まりと終わりの桁。
    pub fn cells(self, line: &str) -> impl Iterator<Item = (usize, usize, usize)> {
        let mut x = 0;
        line.grapheme_indices(true).map(move |(ix, grapheme)| {
            let start = x;
            x = self.end(x, grapheme);
            (ix, start, x)
        })
    }

    /// `text` の終わりの桁。
    pub fn width(self, text: &str) -> usize {
        self.cells(text).last().map_or(0, |(_, _, end)| end)
    }

    /// `line` の、`x` の桁にある文字の位置。足りなければ終わり。
    pub fn at(self, line: &str, x: usize) -> usize {
        // 幅の端数で、隣の文字に寄らないようにする。
        let x = x + CELL / 4;
        self.cells(line)
            .find(|(_, _, end)| x < *end)
            .map_or(line.len(), |(ix, _, _)| ix)
    }
}

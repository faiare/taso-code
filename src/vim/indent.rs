//! 行の字下げ（`>` と `<`）。

use std::ops::Range;

use super::text::{first_non_blank, line_break_end, line_end, line_start};
use crate::editing::{Edit, TextChange};

/// これより多い変更は、1 つの編集にまとめる。部品は、編集を 1 つずつ反映する。
const MAX_EDITS: usize = 1000;

/// 1 段の字下げと、タブの幅。
#[derive(Clone, Copy)]
pub struct Indent<'a> {
    pub unit: &'a str,
    pub tab: usize,
}

/// `range` の行を `levels` 段ずらす。カーソルは、最初の行の空白でない文字に置く。
pub fn shift(
    text: &str,
    range: Range<usize>,
    levels: usize,
    outwards: bool,
    indent: Indent,
) -> TextChange {
    let added = indent.unit.repeat(levels);
    let width = if indent.unit == "\t" {
        indent.tab
    } else {
        indent.unit.len()
    } * levels;
    let mut edits = Vec::new();
    let mut line = line_start(text, range.start);
    let mut cursor = first_non_blank(text, line);
    loop {
        let end = line_end(text, line);
        let removed = blanks_within(&text[line..end], width, indent.tab);
        if outwards && removed > 0 {
            if edits.is_empty() && line <= range.start {
                cursor -= removed;
            }
            edits.push(Edit {
                range: line..line + removed,
                text: String::new(),
            });
        } else if !outwards && end > line {
            if edits.is_empty() && line <= range.start {
                cursor += added.len();
            }
            edits.push(Edit {
                range: line..line,
                text: added.clone(),
            });
        }
        let next = line_break_end(text, end);
        if next == end || next > range.end {
            break;
        }
        line = next;
    }
    TextChange {
        edits: compact(text, edits),
        selections: std::iter::once(cursor..cursor).collect(),
    }
}

/// `line` の先頭の空白のうち、`width` の桁に収まる長さ。
pub fn blanks_within(line: &str, width: usize, tab: usize) -> usize {
    let mut x = 0;
    for (ix, char) in line.char_indices() {
        if x >= width {
            return ix;
        }
        match char {
            ' ' => x += 1,
            '\t' => x = (x / tab.max(1) + 1) * tab.max(1),
            _ => return ix,
        }
    }
    line.len()
}

/// 前から順の、重ならない `edits` が多すぎれば、間の文字も含む 1 つの編集にする。
pub fn compact(text: &str, edits: Vec<Edit>) -> Vec<Edit> {
    let (Some(first), Some(last)) = (edits.first(), edits.last()) else {
        return edits;
    };
    if edits.len() <= MAX_EDITS {
        return edits;
    }
    let range = first.range.start..last.range.end;
    let mut whole = String::with_capacity(range.len());
    let mut copied = range.start;
    for edit in &edits {
        whole.push_str(&text[copied..edit.range.start]);
        whole.push_str(&edit.text);
        copied = edit.range.end;
    }
    vec![Edit { range, text: whole }]
}

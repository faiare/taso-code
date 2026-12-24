//! 行の複製・削除・移動・連結と、新しい行、大文字と小文字の切り替え。
//!
//! どれもすべてのカーソルに効く。同じ行や隣り合う行に複数のカーソルがあっても、行ごとに 1 度だけ行う。

use std::ops::Range;

use super::{
    Edit, Piece, TextChange, char_offset, covered_lines, cursor_lines, indent_of, line_blocks,
    line_end, line_start, merge, overlaps,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// 選択範囲を、なければカーソルの行を、すぐ後ろに複製する。複製したほうを選ぶ。
pub fn duplicate(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    // 同じ位置に入るときは、選択範囲の複製が先。
    let mut pieces: Vec<Piece> = selections
        .iter()
        .enumerate()
        .filter(|(_, selection)| !selection.is_empty())
        .map(|(ix, selection)| Piece {
            edit: Edit {
                range: selection.end..selection.end,
                text: text[selection.clone()].to_owned(),
            },
            selections: vec![(ix, selection.end..selection.end + selection.len())],
        })
        .collect();
    let lines = selections
        .iter()
        .map(|selection| covered_lines(text, selection))
        .enumerate()
        .filter(|(ix, _)| selections[*ix].is_empty());
    for line in merge(lines, |last, next| last.range == next.range) {
        let copy = format!("\n{}", &text[line.range.clone()]);
        let selections = line.members.into_iter().map(|ix| {
            let cursor = selections[ix].start + copy.len();
            (ix, cursor..cursor)
        });
        pieces.push(Piece {
            selections: selections.collect(),
            edit: Edit {
                range: line.range.end..line.range.end,
                text: copy,
            },
        });
    }
    TextChange::from_pieces(selections, pieces)
}

/// 選択のかかる行を削除する。カーソルは、次の行（最後の行を消したら前の行）の同じ列に置く。
pub fn delete(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    let pieces = line_blocks(text, selections)
        .into_iter()
        .map(|block| {
            let lines = block.range;
            // 最後の行には後ろの改行がないので、前の改行と一緒に消す。
            let (range, start, next) = if lines.end < text.len() {
                let next = lines.end + 1;
                (lines.start..next, lines.start, next..line_end(text, next))
            } else {
                let end = lines.start.saturating_sub(1);
                let start = line_start(text, end);
                (end..lines.end, start, start..end)
            };
            let next = &text[next];
            let selections = block.members.into_iter().map(|ix| {
                let selection = &selections[ix];
                // 選択が次の行の行頭で終わっていれば、カーソルは行頭のまま。
                let column = if selection.end > covered_lines(text, selection).end {
                    0
                } else {
                    text[line_start(text, selection.end)..selection.end]
                        .chars()
                        .count()
                };
                let cursor = start + char_offset(next, column);
                (ix, cursor..cursor)
            });
            Piece {
                selections: selections.collect(),
                edit: Edit {
                    range,
                    text: String::new(),
                },
            }
        })
        .collect();
    TextChange::from_pieces(selections, pieces)
}

/// 選択のかかる行を 1 行上か下へ移す。隣り合う行はまとめて移し、端の行は動かさない。
/// 動く行がなければ `None`。
pub fn shift(text: &str, selections: &[Range<usize>], direction: Direction) -> Option<TextChange> {
    let pieces = line_blocks(text, selections)
        .into_iter()
        .filter_map(|block| {
            let lines = block.range;
            let moved = &text[lines.clone()];
            let shifted = |shifted: &dyn Fn(&Range<usize>) -> Range<usize>| {
                let members = block.members.iter();
                members.map(|ix| (*ix, shifted(&selections[*ix]))).collect()
            };
            Some(match direction {
                Direction::Up => {
                    let above_end = lines.start.checked_sub(1)?;
                    let above = line_start(text, above_end)..above_end;
                    let by = above.len() + 1;
                    let end = above.start + moved.len() + 1;
                    Piece {
                        selections: shifted(&|old| old.start - by..(old.end - by).min(end)),
                        edit: Edit {
                            text: format!("{moved}\n{}", &text[above.clone()]),
                            range: above.start..lines.end,
                        },
                    }
                }
                Direction::Down => {
                    if lines.end == text.len() {
                        return None;
                    }
                    let below = lines.end + 1..line_end(text, lines.end + 1);
                    let by = below.len() + 1;
                    Piece {
                        // 行の先頭で終わる選択の、最後の改行の先がなくなることがある。
                        selections: shifted(&|old| old.start + by..(old.end + by).min(text.len())),
                        edit: Edit {
                            text: format!("{}\n{moved}", &text[below.clone()]),
                            range: lines.start..below.end,
                        },
                    }
                }
            })
        })
        .collect();
    TextChange::from_pieces(selections, pieces)
}

/// 選択のかかる行（1 行だけなら次の行も）を、間を空白 1 つにしてつなぐ。つなぐ行がなければ `None`。
pub fn join(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    let targets: Vec<Range<usize>> = selections
        .iter()
        .map(|selection| {
            let mut range = covered_lines(text, selection);
            if !text[range.clone()].contains('\n') && range.end < text.len() {
                range.end = line_end(text, range.end + 1);
            }
            range
        })
        .collect();
    // 続く行をつなぐカーソルどうしは、同じ行を含むので 1 つになる。
    let blocks = merge(targets.iter().cloned().enumerate(), |last, next| {
        next.range.start <= last.range.end
    });
    let pieces = blocks
        .into_iter()
        .filter(|block| text[block.range.clone()].contains('\n'))
        .map(|block| {
            let mut joined = String::new();
            // 行ごとの、前の行とつないだ位置。
            let mut seams = Vec::new();
            for (ix, line) in text[block.range.clone()].split('\n').enumerate() {
                if ix == 0 {
                    joined.push_str(line.trim_end());
                    seams.push(joined.len());
                    continue;
                }
                let line = line.trim();
                seams.push(joined.len());
                if !line.is_empty() && !joined.trim().is_empty() {
                    joined.push(' ');
                }
                joined.push_str(line);
            }
            let selections = block.members.iter().map(|ix| {
                let last_line = text[block.range.start..targets[*ix].end]
                    .matches('\n')
                    .count();
                let cursor = block.range.start + seams[last_line];
                (*ix, cursor..cursor)
            });
            Piece {
                selections: selections.collect(),
                edit: Edit {
                    range: block.range,
                    text: joined,
                },
            }
        })
        .collect();
    TextChange::from_pieces(selections, pieces)
}

/// カーソルが行のどこにあっても、下に新しい行を作る。括弧の始まりの後なら 1 段（`unit`）下げる。
pub fn open_below(text: &str, cursors: &[usize], unit: &str) -> Option<TextChange> {
    open(text, cursors, |line| {
        let content = &text[line.clone()];
        let deeper = content.trim_end().ends_with(['{', '(', '[']);
        let new = format!("\n{}{}", indent_of(content), if deeper { unit } else { "" });
        let cursor = line.end + new.len();
        (line.end, new, cursor)
    })
}

/// カーソルの行の上に、新しい行を作る。
pub fn open_above(text: &str, cursors: &[usize]) -> Option<TextChange> {
    open(text, cursors, |line| {
        let indent = indent_of(&text[line.clone()]);
        (line.start, format!("{indent}\n"), line.start + indent.len())
    })
}

/// カーソルのある行ごとに 1 度だけ行を作る。`new_line` は、行から、入れる位置・入れるもの・
/// その後のカーソルの位置を決める。
fn open(
    text: &str,
    cursors: &[usize],
    new_line: impl Fn(&Range<usize>) -> (usize, String, usize),
) -> Option<TextChange> {
    let pieces = cursor_lines(text, cursors)
        .into_iter()
        .map(|line| {
            let (at, new, cursor) = new_line(&line.range);
            let selections = line.members.into_iter().map(|ix| (ix, cursor..cursor));
            Piece {
                edit: Edit {
                    range: at..at,
                    text: new,
                },
                selections: selections.collect(),
            }
        })
        .collect();
    let cursors: Vec<Range<usize>> = cursors.iter().map(|cursor| *cursor..*cursor).collect();
    TextChange::from_pieces(&cursors, pieces)
}

/// 選択範囲か、カーソルの位置の語を大文字にする。すべての対象が大文字なら小文字にする。
/// 変えるものがなければ `None`。
pub fn toggle_case(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
    let targets = selections.iter().map(|selection| {
        if !selection.is_empty() {
            return selection.clone();
        }
        let (before, after) = text.split_at(selection.start);
        let start = before.trim_end_matches(is_word).len();
        let end = text.len() - after.trim_start_matches(is_word).len();
        start..end
    });
    let blocks = merge(
        targets.enumerate().filter(|(_, range)| !range.is_empty()),
        overlaps,
    );
    let upper = blocks
        .iter()
        .any(|block| text[block.range.clone()].chars().any(char::is_lowercase));
    let pieces = blocks
        .into_iter()
        .filter_map(|block| {
            let range = block.range;
            let old = &text[range.clone()];
            let new = if upper {
                old.to_uppercase()
            } else {
                old.to_lowercase()
            };
            if new == old {
                return None;
            }
            // 大文字にすると長さの変わる字があるので、文字の数で数える。
            let at = |offset: usize| {
                range.start + char_offset(&new, text[range.start..offset].chars().count())
            };
            let selections = block.members.into_iter().map(|ix| {
                let selection = &selections[ix];
                let end = if !selection.is_empty() && selection.end == range.end {
                    range.start + new.len()
                } else {
                    at(selection.end)
                };
                (ix, at(selection.start)..end)
            });
            Some(Piece {
                selections: selections.collect(),
                edit: Edit { range, text: new },
            })
        })
        .collect();
    TextChange::from_pieces(selections, pieces)
}

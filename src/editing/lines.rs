//! 行の複製・削除・移動・連結と、新しい行、大文字と小文字の切り替え。

use std::ops::Range;

use super::{TextChange, covered_lines, indent_of, line_end, line_start};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// 選択範囲を、なければカーソルの行を、すぐ後ろに複製する。複製したほうを選ぶ。
pub fn duplicate(text: &str, selection: &Range<usize>) -> TextChange {
    if selection.is_empty() {
        let line = line_start(text, selection.start)..line_end(text, selection.start);
        let copy = format!("\n{}", &text[line.clone()]);
        let cursor = selection.start + copy.len();
        return TextChange {
            range: line.end..line.end,
            text: copy,
            selection: cursor..cursor,
        };
    }
    TextChange {
        range: selection.end..selection.end,
        text: text[selection.clone()].to_owned(),
        selection: selection.end..selection.end + selection.len(),
    }
}

/// 選択のかかる行を削除する。カーソルは、次の行（最後の行を消したら前の行）の同じ列に置く。
pub fn delete(text: &str, selection: &Range<usize>) -> TextChange {
    let lines = covered_lines(text, selection);
    // 選択が次の行の行頭で終わっていれば、カーソルは行頭のまま。
    let column = if selection.end > lines.end {
        0
    } else {
        let start = line_start(text, selection.end);
        text[start..selection.end].chars().count()
    };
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
    let column = next
        .char_indices()
        .nth(column)
        .map_or(next.len(), |(ix, _)| ix);
    TextChange {
        range,
        text: String::new(),
        selection: start + column..start + column,
    }
}

/// 選択のかかる行を 1 行上か下へ移す。端の行なら `None`。
pub fn shift(text: &str, selection: &Range<usize>, direction: Direction) -> Option<TextChange> {
    let lines = covered_lines(text, selection);
    let moved = &text[lines.clone()];
    match direction {
        Direction::Up => {
            let above_end = lines.start.checked_sub(1)?;
            let above = line_start(text, above_end)..above_end;
            let by = above.len() + 1;
            Some(TextChange {
                text: format!("{moved}\n{}", &text[above.clone()]),
                range: above.start..lines.end,
                selection: selection.start - by
                    ..(selection.end - by).min(above.start + moved.len() + 1),
            })
        }
        Direction::Down => {
            if lines.end == text.len() {
                return None;
            }
            let below = lines.end + 1..line_end(text, lines.end + 1);
            let by = below.len() + 1;
            Some(TextChange {
                text: format!("{}\n{moved}", &text[below.clone()]),
                range: lines.start..below.end,
                // 行の先頭で終わる選択の、最後の改行の先がなくなることがある。
                selection: selection.start + by..(selection.end + by).min(text.len()),
            })
        }
    }
}

/// 選択のかかる行（1 行だけなら次の行も）を、間を空白 1 つにしてつなぐ。つなぐ行がなければ `None`。
pub fn join(text: &str, selection: &Range<usize>) -> Option<TextChange> {
    let mut range = covered_lines(text, selection);
    if !text[range.clone()].contains('\n') {
        if range.end == text.len() {
            return None;
        }
        range.end = line_end(text, range.end + 1);
    }
    let mut lines = text[range.clone()].split('\n');
    let mut joined = lines.next()?.trim_end().to_owned();
    let mut cursor = joined.len();
    for line in lines {
        let line = line.trim();
        cursor = joined.len();
        if !line.is_empty() && !joined.trim().is_empty() {
            joined.push(' ');
        }
        joined.push_str(line);
    }
    let cursor = range.start + cursor;
    Some(TextChange {
        range,
        text: joined,
        selection: cursor..cursor,
    })
}

/// カーソルが行のどこにあっても、下に新しい行を作る。括弧の始まりの後なら 1 段（`unit`）下げる。
pub fn open_below(text: &str, cursor: usize, unit: &str) -> TextChange {
    let end = line_end(text, cursor);
    let line = &text[line_start(text, cursor)..end];
    let deeper = line.trim_end().ends_with(['{', '(', '[']);
    let new = format!("\n{}{}", indent_of(line), if deeper { unit } else { "" });
    let cursor = end + new.len();
    TextChange {
        range: end..end,
        text: new,
        selection: cursor..cursor,
    }
}

/// カーソルの行の上に、新しい行を作る。
pub fn open_above(text: &str, cursor: usize) -> TextChange {
    let start = line_start(text, cursor);
    let indent = indent_of(&text[start..line_end(text, cursor)]);
    let cursor = start + indent.len();
    TextChange {
        range: start..start,
        text: format!("{indent}\n"),
        selection: cursor..cursor,
    }
}

/// 選択範囲か、カーソルの位置の語を大文字にする。すべて大文字なら小文字にする。
/// 変えるものがなければ `None`。
pub fn toggle_case(text: &str, selection: &Range<usize>) -> Option<TextChange> {
    let range = if selection.is_empty() {
        let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
        let (before, after) = text.split_at(selection.start);
        let start = before.trim_end_matches(is_word).len();
        let end = text.len() - after.trim_start_matches(is_word).len();
        start..end
    } else {
        selection.clone()
    };
    let old = &text[range.clone()];
    let new = if old.chars().any(char::is_lowercase) {
        old.to_uppercase()
    } else {
        old.to_lowercase()
    };
    if new == old {
        return None;
    }
    let selection = if selection.is_empty() {
        // 大文字にすると長さの変わる字があるので、文字の数で数える。
        let chars = text[range.start..selection.start].chars().count();
        let ix = new
            .char_indices()
            .nth(chars)
            .map_or(new.len(), |(ix, _)| ix);
        range.start + ix..range.start + ix
    } else {
        range.start..range.start + new.len()
    };
    Some(TextChange {
        range,
        text: new,
        selection,
    })
}

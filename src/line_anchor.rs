//! 覚えておいた行を、本文が変わった後でも、その行の文から探し直す。

use gpui_kit::component::input::{Rope, RopeExt as _};

/// 覚えて比べる文の長さの上限（文字）。
const MAX_TEXT: usize = 200;

/// 行を見分けるのに使う文。字下げと行末の空白を除き、長い行は先頭だけにする。
pub fn text_of(line: impl IntoIterator<Item = char>) -> String {
    let mut text: String = line
        .into_iter()
        .skip_while(|ch| ch.is_whitespace())
        .take(MAX_TEXT)
        .collect();
    text.truncate(text.trim_end().len());
    text
}

/// `row`（0 から数える）の行の、[`text_of`] の文。行がなければ空。
pub fn text_at(text: &Rope, row: usize) -> String {
    text_of(text.slice_line(row).chars())
}

/// 文が `expected` の行のうち、`near` にいちばん近いもの。空の行は見分けられないので `None`。
pub fn find(text: &Rope, near: usize, expected: &str) -> Option<usize> {
    find_between(text, 0, text.lines_len(), near, expected)
}

/// `start` から `end`（含まない）までの行だけを、[`find`] と同じように探す。
pub fn find_between(
    text: &Rope,
    start: usize,
    end: usize,
    near: usize,
    expected: &str,
) -> Option<usize> {
    let end = end.min(text.lines_len());
    if expected.is_empty() || start >= end {
        return None;
    }
    let matches = |row: &usize| text_at(text, *row) == expected;
    // 変わっていないことが多いので、近い所から順に見る。
    let near = near.clamp(start, end - 1);
    (0..end - start).find_map(|distance| {
        let above = near.checked_sub(distance).filter(|row| *row >= start);
        let below = Some(near + distance).filter(|row| *row < end);
        above.filter(matches).or_else(|| below.filter(matches))
    })
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;

    use super::{find, find_between, text_at};

    #[test]
    fn a_line_is_found_at_the_nearest_place_ignoring_its_indent() {
        let text = Rope::from("same\r\nother\n\tsame  \nx\ny\n  same");
        assert_eq!(text_at(&text, 2), "same");
        assert_eq!(text_at(&text, 99), "");
        assert_eq!(find(&text, 0, "same"), Some(0));
        assert_eq!(find(&text, 3, "same"), Some(2));
        assert_eq!(find(&text, 99, "same"), Some(5));
        assert_eq!(find(&text, 0, "y"), Some(4));
        assert_eq!(find(&text, 0, "gone"), None);
        assert_eq!(find(&text, 0, ""), None);
        assert_eq!(find_between(&text, 3, 9, 0, "same"), Some(5));
        assert_eq!(find_between(&text, 3, 5, 3, "same"), None);
    }

    #[test]
    fn long_lines_are_compared_by_their_start() {
        let long = "あ".repeat(500);
        let text = Rope::from(format!("x\n{long}"));
        assert_eq!(find(&text, 0, &text_at(&text, 1)), Some(1));
    }
}

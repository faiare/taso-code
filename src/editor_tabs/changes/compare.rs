//! 編集中の本文を、HEAD の本文と行ごとに比べる計算。

use std::borrow::Cow;
use std::ops::Range;
use std::time::Duration;

use crate::line_hunks::{Lines, hunks_within};

/// 比べる手間の上限。過ぎたら、残りは大まかな塊にまとめる。
const TIME_LIMIT: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Added,
    Modified,
    Deleted,
}

/// 続いて変わった行のまとまり。行は 0 から数える。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineChange {
    /// 今の本文での行。削除なら空で、消えた所のすぐ下の行を指す。
    pub rows: Range<usize>,
    /// 今の本文でのバイト。
    pub bytes: Range<usize>,
    /// HEAD の本文での行数。追加なら 0。
    pub old_rows: usize,
    /// HEAD の本文（[`Base::text`]）でのバイト。
    pub old_bytes: Range<usize>,
}

impl LineChange {
    pub fn kind(&self) -> Kind {
        if self.old_rows == 0 {
            Kind::Added
        } else if self.rows.is_empty() {
            Kind::Deleted
        } else {
            Kind::Modified
        }
    }
}

/// HEAD の本文。改行は LF に揃えて持つ。
#[derive(Debug)]
pub struct Base {
    text: String,
    is_crlf: bool,
}

impl Base {
    pub fn new(text: String) -> Self {
        Self {
            is_crlf: is_crlf(&text).unwrap_or(false),
            text: match with_lf(&text) {
                Cow::Owned(text) => text,
                Cow::Borrowed(_) => text,
            },
        }
    }

    /// `text` にするまでに変わった所を、前から順に並べる。改行の種類の違いは数えない。
    pub fn changes(&self, text: &str) -> Vec<LineChange> {
        let same_newlines = with_lf(text);
        if self.text == *same_newlines {
            return Vec::new();
        }
        let old = Lines::of(&self.text);
        let new = Lines::of(&same_newlines);
        // 改行を揃えても、行の番号は変わらない。
        let actual = Lines::of(text);
        hunks_within(&old, &new, TIME_LIMIT)
            .into_iter()
            .map(|hunk| LineChange {
                bytes: actual.bytes(&hunk.new),
                rows: hunk.new,
                old_rows: hunk.old.len(),
                old_bytes: old.bytes(&hunk.old),
            })
            .collect()
    }

    /// `change` の、変更前の行。
    pub fn old_text(&self, change: &LineChange) -> &str {
        &self.text[change.old_bytes.clone()]
    }

    /// `text` の `change` の所に戻す、変更前の行。改行は `text` に揃える。
    pub fn restored(&self, change: &LineChange, text: &str) -> String {
        let old = self.old_text(change);
        if is_crlf(text).unwrap_or(self.is_crlf) {
            old.replace('\n', "\r\n")
        } else {
            old.to_owned()
        }
    }
}

fn with_lf(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        text.replace("\r\n", "\n").into()
    } else {
        text.into()
    }
}

/// 改行の多くが CRLF か。改行がなければ `None`。
fn is_crlf(text: &str) -> Option<bool> {
    let all = text.matches('\n').count();
    (all > 0).then(|| text.matches("\r\n").count() * 2 > all)
}

/// `row` 行目を押したときの変更。`rows` は、折りたたまれて見えない続きの行も含む。境目にある削除は、
/// 行の下半分（`lower`）なら下の境目を、上半分なら上の境目を先に選ぶ。
pub fn at_rows<'a>(
    changes: &'a [LineChange],
    rows: &Range<usize>,
    lower: bool,
) -> Option<&'a LineChange> {
    let deleted_at = |row| {
        changes
            .iter()
            .find(move |change| change.rows.is_empty() && change.rows.start == row)
    };
    let (near, far) = if lower {
        (rows.end, rows.start)
    } else {
        (rows.start, rows.end)
    };
    changes
        .iter()
        .filter(|change| !change.rows.is_empty())
        .find(|change| change.rows.start < rows.end && rows.start < change.rows.end)
        .or_else(|| deleted_at(near))
        .or_else(|| deleted_at(far))
        // 折りたたみの中で消えた行。
        .or_else(|| {
            changes
                .iter()
                .find(|change| rows.contains(&change.rows.start))
        })
}

/// `row` 行目から見た、次か前の変更。端まで来たら、反対の端に戻る。
pub fn neighbour(changes: &[LineChange], row: usize, forward: bool) -> Option<&LineChange> {
    if forward {
        changes
            .iter()
            .find(|change| change.rows.start > row)
            .or_else(|| changes.first())
    } else {
        changes
            .iter()
            .rev()
            .find(|change| change.rows.end.max(change.rows.start + 1) <= row)
            .or_else(|| changes.last())
    }
}

/// `change` を `inserted` バイトに置き換えた後の、`offset` の位置。中にあれば、先頭に置く。
pub fn moved(offset: usize, change: &LineChange, inserted: usize) -> usize {
    if offset < change.bytes.end {
        offset.min(change.bytes.start)
    } else if change.bytes.is_empty() && offset == change.bytes.start {
        offset
    } else {
        offset - change.bytes.len() + inserted
    }
}

#[cfg(test)]
mod tests {
    use super::{Base, Kind, LineChange, at_rows, moved, neighbour};

    fn changes(base: &str, text: &str) -> Vec<LineChange> {
        Base::new(base.to_owned()).changes(text)
    }

    #[test]
    fn additions_changes_and_deletions_are_told_apart() {
        let found = changes("a\nb\nc\nd\n", "new\na\nB\nc\n");
        let found: Vec<_> = found
            .iter()
            .map(|change| (change.kind(), change.rows.clone(), change.bytes.clone()))
            .collect();
        assert_eq!(
            found,
            [
                (Kind::Added, 0..1, 0..4),
                (Kind::Modified, 2..3, 6..8),
                (Kind::Deleted, 4..4, 10..10),
            ]
        );
    }

    #[test]
    fn newline_styles_are_not_changes() {
        assert_eq!(changes("a\nb\n", "a\r\nb\r\n"), []);
        assert_eq!(changes("a\r\nb\r\n", "a\nb\n"), []);
        assert_eq!(changes("a\r\nb\n", "a\nb\r\n"), []);
        // 位置は、揃える前の本文で数える。
        let found = changes("a\nb\nc\n", "a\r\nB\r\nc\r\n");
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].rows.clone(), found[0].bytes.clone()),
            (1..2, 3..6)
        );
    }

    #[test]
    fn restoring_every_change_gives_the_base_in_the_newlines_of_the_text() {
        for (base, text) in [
            ("a\nb\nc\n", "x\nb\n"),
            ("a\nb", "a\nb\nc"),
            ("a\nb\n", "a"),
            ("a\nb\n", ""),
            ("", "a\n"),
            ("a\r\nb\r\n", ""),
            ("a\nb\nc\nd\n", "a\r\nc\r\nD\r\ne\r\n"),
            ("あ\nい\n", "い\nう\n"),
        ] {
            let source = Base::new(base.to_owned());
            let mut restored = text.to_owned();
            for change in source.changes(text).iter().rev() {
                restored.replace_range(change.bytes.clone(), &source.restored(change, text));
            }
            let expected = if text.contains("\r\n") {
                base.replace('\n', "\r\n")
            } else {
                base.to_owned()
            };
            assert_eq!(restored, expected, "{base:?} → {text:?}");
        }
    }

    #[test]
    fn a_click_finds_the_change_of_the_row_or_the_nearest_deletion() {
        // 0 行目の上・1 行目と 2 行目の間で消え、3 行目が変わった。
        let found = changes("x\na\nb\ny\nc\nd\n", "a\nb\nc\nD\n");
        let kinds: Vec<_> = found.iter().map(|it| (it.kind(), it.rows.start)).collect();
        assert_eq!(
            kinds,
            [(Kind::Deleted, 0), (Kind::Deleted, 2), (Kind::Modified, 3)]
        );
        let at = |row: usize, lower| {
            let change = at_rows(&found, &(row..row + 1), lower)?;
            Some(change.rows.start)
        };
        assert_eq!(at(0, false), Some(0));
        assert_eq!(at(1, false), Some(2));
        assert_eq!(at(2, false), Some(2));
        assert_eq!(at(3, true), Some(3));
        assert_eq!(at(4, false), None);
        // 折りたたみの中の削除。
        assert_eq!(at_rows(&found, &(1..4), false).unwrap().rows.start, 3);
        assert_eq!(at_rows(&found[..2], &(1..4), false).unwrap().rows.start, 2);
    }

    #[test]
    fn moving_between_changes_goes_around() {
        let found = changes("a\nb\nc\nd\ne\n", "a\nB\nB\nc\ne\n");
        let starts: Vec<_> = found.iter().map(|it| it.rows.clone()).collect();
        assert_eq!(starts, [1..3, 4..4]);
        let next = |row| neighbour(&found, row, true).unwrap().rows.start;
        let previous = |row| neighbour(&found, row, false).unwrap().rows.start;
        assert_eq!([next(0), next(1), next(2), next(4)], [1, 4, 4, 1]);
        assert_eq!(
            [previous(0), previous(2), previous(3), previous(5)],
            [4, 4, 1, 4]
        );
        assert_eq!(neighbour(&[], 0, true), None);
    }

    #[test]
    fn cursors_outside_a_restored_change_stay_on_their_text() {
        let found = changes("a\nbbb\nc\n", "a\nB\nc\n");
        let moved = |offset| moved(offset, &found[0], 4);
        assert_eq!([moved(0), moved(2), moved(3), moved(4)], [0, 2, 2, 6]);
    }
}

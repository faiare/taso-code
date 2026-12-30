//! 新旧の本文を行ごとに比べた、変更の塊。
//!
//! 行は改行まで含めて比べるので、改行の種類の違いや、末尾の改行の有無も変更になる。

use std::ops::Range;

use similar::{Algorithm, DiffOp, capture_diff_slices};

/// 行に分けた本文。
pub struct Lines<'a> {
    text: &'a str,
    /// 改行を含む、行ごとの本文。
    contents: Vec<&'a str>,
    /// 行の始まりのバイト。最後に本文の終わりを加える。
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    pub fn of(text: &'a str) -> Self {
        let contents: Vec<_> = text.split_inclusive('\n').collect();
        let mut starts = vec![0];
        let mut at = 0;
        starts.extend(contents.iter().map(|line| {
            at += line.len();
            at
        }));
        Self {
            text,
            contents,
            starts,
        }
    }

    /// `lines` の行（0 から数える）の、本文でのバイトの範囲。
    pub fn bytes(&self, lines: &Range<usize>) -> Range<usize> {
        self.starts[lines.start]..self.starts[lines.end]
    }

    /// `lines` の行（0 から数える）の本文。
    pub fn text(&self, lines: &Range<usize>) -> &'a str {
        &self.text[self.bytes(lines)]
    }
}

/// 続いて変わった行のまとまり。行は 0 から数え、追加なら `old` が、削除なら `new` が空になる。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
}

/// `old` を `new` にする変更の塊を、前から順に並べる。
pub fn hunks(old: &Lines, new: &Lines) -> Vec<Hunk> {
    capture_diff_slices(Algorithm::Myers, &old.contents, &new.contents)
        .into_iter()
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| Hunk {
            old: op.old_range(),
            new: op.new_range(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Hunk, Lines, hunks};

    fn compare(old: &str, new: &str) -> Vec<Hunk> {
        hunks(&Lines::of(old), &Lines::of(new))
    }

    #[test]
    fn hunks_tell_additions_changes_and_deletions_apart() {
        for (old, new, expected) in [
            ("a\nb\n", "a\nb\n", vec![]),
            ("a\nb\n", "a\nx\nb\n", vec![(1..1, 1..2)]),
            ("a\nb\nc\n", "a\nx\nc\n", vec![(1..2, 1..2)]),
            ("a\nb\nc\n", "a\nc\n", vec![(1..2, 1..1)]),
            ("", "a\n", vec![(0..0, 0..1)]),
            ("a\n", "", vec![(0..1, 0..0)]),
            ("a\nb\nc\n", "x\nb\n", vec![(0..1, 0..1), (2..3, 2..2)]),
        ] {
            let expected: Vec<_> = expected
                .into_iter()
                .map(|(old, new)| Hunk { old, new })
                .collect();
            assert_eq!(compare(old, new), expected, "{old:?} → {new:?}");
        }
    }

    #[test]
    fn line_endings_and_the_last_newline_are_part_of_the_line() {
        assert_eq!(compare("a\r\n", "a\n").len(), 1);
        assert_eq!(
            compare("a\nb", "a\nb\n"),
            [Hunk {
                old: 1..2,
                new: 1..2
            }]
        );
    }

    #[test]
    fn lines_map_to_bytes_up_to_the_end_of_the_text() {
        let lines = Lines::of("あ\r\nb");
        assert_eq!(lines.bytes(&(0..1)), 0..5);
        assert_eq!(lines.text(&(1..2)), "b");
        assert_eq!(lines.bytes(&(2..2)), 6..6);
    }
}

//! ファイルの一部の書き換え。
//!
//! 中身が作ったときのままのファイルだけを書き換える（外での変更を上書きしない）。取り消しに
//! 使えるよう、逆向きの書き換えを作れる。ファイル全体は持たず、変わる部分だけを持つ。

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::document::{self, LoadError, SaveOverError, fingerprint};
use crate::localization::tr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewrite {
    path: PathBuf,
    /// 書き換える前と後の、ファイル全体の指紋。
    before: u64,
    after: u64,
    /// 位置の順に並べた、重ならない置き換え。
    parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Part {
    /// 書き換える前の中身での位置（バイト）。
    at: usize,
    old: String,
    new: String,
}

/// 置き換える範囲が重なっているか、中身に合わない。
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidRanges;

impl std::fmt::Display for InvalidRanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr!(
            "書き換える範囲が重なっているか、ファイルの中身に合いません",
            "The ranges to edit overlap or do not match the file’s contents",
            "수정할 범위가 겹치거나 파일 내용과 맞지 않습니다"
        ))
    }
}

impl std::error::Error for InvalidRanges {}

impl Rewrite {
    /// 中身が `text` の `path` の、`replacements` の範囲（バイト）をそれぞれの文字列に置き換える。
    /// 同じ位置への挿入は、渡した順に並べる。何も変わらなければ `None`。
    pub fn new(
        path: PathBuf,
        text: &str,
        mut replacements: Vec<(Range<usize>, String)>,
    ) -> Result<Option<Self>, InvalidRanges> {
        replacements.sort_by_key(|(range, _)| (range.start, range.end));
        let mut parts = Vec::with_capacity(replacements.len());
        let mut end = 0;
        for (range, new) in replacements {
            let old = text.get(range.clone()).ok_or(InvalidRanges)?;
            if range.start < end {
                return Err(InvalidRanges);
            }
            end = range.end;
            if old != new {
                parts.push(Part {
                    at: range.start,
                    old: old.to_owned(),
                    new,
                });
            }
        }
        if parts.is_empty() {
            return Ok(None);
        }
        let mut rewrite = Self {
            path,
            before: fingerprint(text),
            after: 0,
            parts,
        };
        rewrite.after = fingerprint(&rewrite.apply(text).ok_or(InvalidRanges)?);
        Ok(Some(rewrite))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 元に戻す書き換え。
    pub fn reversed(&self) -> Self {
        // それより前の置き換えで、後ろの位置がずれた分。
        let (mut added, mut removed) = (0, 0);
        let parts = self
            .parts
            .iter()
            .map(|part| {
                let at = part.at + added - removed;
                added += part.new.len();
                removed += part.old.len();
                Part {
                    at,
                    old: part.new.clone(),
                    new: part.old.clone(),
                }
            })
            .collect();
        Self {
            path: self.path.clone(),
            before: self.after,
            after: self.before,
            parts,
        }
    }

    /// ディスクのファイルを書き換える。
    pub fn run(&self) -> io::Result<()> {
        let changed = || {
            io::Error::other(tr!(
                "ファイルの中身が変わっているため、書き換えませんでした",
                "The file was not edited because its contents have changed",
                "파일 내용이 변경되어 수정하지 않았습니다"
            ))
        };
        let text = document::load(&self.path).map_err(into_io)?;
        if fingerprint(&text) != self.before {
            return Err(changed());
        }
        let text = self.apply(&text).ok_or_else(changed)?;
        document::save_over(&self.path, &text, |current| {
            fingerprint(current) == self.before
        })
        .map_err(|error| match error {
            SaveOverError::Changed(_) => changed(),
            SaveOverError::Failed(error) => into_io(error),
        })
    }

    /// `text` を書き換えたもの。範囲の中身が合わなければ `None`。
    pub fn apply(&self, text: &str) -> Option<String> {
        let mut result = String::with_capacity(text.len());
        let mut copied = 0;
        for part in &self.parts {
            let end = part.at + part.old.len();
            if text.get(part.at..end)? != part.old {
                return None;
            }
            result.push_str(text.get(copied..part.at)?);
            result.push_str(&part.new);
            copied = end;
        }
        result.push_str(text.get(copied..)?);
        Some(result)
    }
}

fn into_io(error: LoadError) -> io::Error {
    match error {
        LoadError::Io(error) => error,
        error => io::Error::other(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::ops::Range;
    use std::path::PathBuf;

    use super::{InvalidRanges, Rewrite};

    fn replace(range: Range<usize>, new: &str) -> (Range<usize>, String) {
        (range, new.to_owned())
    }

    /// 中身が `text` のファイル。
    fn file(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, text).unwrap();
        (dir, path)
    }

    /// `text` を `replacements` で書き換えたファイルの中身。
    fn rewritten(text: &str, replacements: Vec<(Range<usize>, String)>) -> String {
        let (_dir, path) = file(text);
        let rewrite = Rewrite::new(path.clone(), text, replacements)
            .unwrap()
            .unwrap();
        rewrite.run().unwrap();
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn replacements_given_in_any_order_are_applied_by_position() {
        assert_eq!(
            rewritten(
                "aaa bbb ccc",
                vec![replace(8..11, "3"), replace(0..3, "1"), replace(4..7, "22")]
            ),
            "1 22 3"
        );
    }

    #[test]
    fn insertions_at_the_same_position_keep_the_given_order() {
        assert_eq!(
            rewritten("ab", vec![replace(1..1, "x"), replace(1..1, "y")]),
            "axyb"
        );
        // 同じ位置から始まる置き換えより、挿入が先になる。
        assert_eq!(
            rewritten("abc", vec![replace(1..2, "B"), replace(1..1, "x")]),
            "axBc"
        );
    }

    #[test]
    fn overlapping_split_or_outside_ranges_are_rejected() {
        let new = |text: &str, replacements| Rewrite::new("/a".into(), text, replacements);
        for (text, replacements) in [
            ("abcdef", vec![replace(0..3, "x"), replace(2..4, "y")]),
            ("abcdef", vec![replace(1..4, "x"), replace(2..2, "y")]),
            ("abcdef", vec![replace(1..3, "x"), replace(1..3, "x")]),
            // 「日」は 3 バイト。
            ("日本", vec![replace(1..3, "x")]),
            ("日本", vec![replace(0..2, "x")]),
            ("abc", vec![replace(2..4, "x")]),
            ("abc", vec![replace(4..4, "x")]),
        ] {
            assert_eq!(
                new(text, replacements.clone()),
                Err(InvalidRanges),
                "{text:?} {replacements:?}"
            );
        }
    }

    #[test]
    fn nothing_to_change_makes_no_rewrite() {
        let new = |replacements| Rewrite::new("/a".into(), "abc", replacements);

        assert_eq!(new(Vec::new()), Ok(None));
        assert_eq!(new(vec![replace(0..1, "a"), replace(2..2, "")]), Ok(None));
    }

    #[test]
    fn a_file_changed_since_the_rewrite_was_made_is_not_written() {
        let (_dir, path) = file("abc");
        let rewrite = Rewrite::new(path.clone(), "abc", vec![replace(0..1, "x")])
            .unwrap()
            .unwrap();
        // 置き換える範囲の外だけが変わっても、書かない。
        fs::write(&path, "abc!").unwrap();

        assert!(rewrite.run().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "abc!");
    }

    #[test]
    fn a_missing_file_is_not_created() {
        let (_dir, path) = file("abc");
        let rewrite = Rewrite::new(path.clone(), "abc", vec![replace(0..1, "x")])
            .unwrap()
            .unwrap();
        fs::remove_file(&path).unwrap();

        assert!(rewrite.run().is_err());
        assert!(!path.exists());
    }

    #[test]
    fn reversing_restores_the_text_and_reversing_again_redoes_it() {
        let text = "一二三 abc 四五 def\n末尾";
        let at = |part: &str| {
            let start = text.find(part).unwrap();
            start..start + part.len()
        };
        let (_dir, path) = file(text);
        let rewrite = Rewrite::new(
            path.clone(),
            text,
            vec![
                // 長くなる置き換え、削除、挿入、短くなる置き換え。後ろの位置がずれる。
                replace(at("一二三"), "ひとつふたつみっつ"),
                replace(at("abc"), ""),
                replace(at("四五").start..at("四五").start, "挿入"),
                replace(at("def"), "g"),
                replace(at("末尾"), "おわり"),
            ],
        )
        .unwrap()
        .unwrap();
        let expected = "ひとつふたつみっつ  挿入四五 g\nおわり";
        let read = || fs::read_to_string(&path).unwrap();

        rewrite.run().unwrap();
        assert_eq!(read(), expected);
        let undo = rewrite.reversed();
        undo.run().unwrap();
        assert_eq!(read(), text);
        assert_eq!(undo.reversed(), rewrite);
        undo.reversed().run().unwrap();
        assert_eq!(read(), expected);
    }

    #[test]
    fn adjacent_ranges_can_be_reversed() {
        let (_dir, path) = file("abcdef");
        let rewrite = Rewrite::new(
            path.clone(),
            "abcdef",
            vec![replace(0..3, ""), replace(3..3, "x"), replace(3..6, "y")],
        )
        .unwrap()
        .unwrap();

        rewrite.run().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "xy");
        rewrite.reversed().run().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "abcdef");
    }
}

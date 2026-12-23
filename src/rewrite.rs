//! ファイルの一部の書き換え。
//!
//! 中身が作ったときのままのファイルだけを書き換える（外での変更を上書きしない）。取り消しに
//! 使えるよう、逆向きの書き換えを作れる。ファイル全体は持たず、変わる部分だけを持つ。

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::document::{self, LoadError, SaveOverError, fingerprint};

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
        f.write_str("書き換える範囲が重なっているか、ファイルの中身に合いません")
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
        let changed = || io::Error::other("ファイルの中身が変わっているため、書き換えませんでした");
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
    fn apply(&self, text: &str) -> Option<String> {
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

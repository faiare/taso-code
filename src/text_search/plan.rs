//! 検索の結果から、ファイルの書き換えを作る。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::replacement::{Change, Replacer};
use crate::document;
use crate::file_ops::FileOperation;
use crate::git::{GrepFile, GrepLine, GrepResult};
use crate::localization::{plural, tr, tr_format};
use crate::rewrite::Rewrite;

fn changed() -> String {
    tr!(
        "検索した後に中身が変わっています",
        "The contents have changed since the search",
        "검색한 뒤에 내용이 변경되었습니다"
    )
    .to_owned()
}

/// 置き換える所。値は `GrepResult` の中の番号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    All,
    File(usize),
    /// 1 行の中の、すべての一致。
    Line {
        file: usize,
        line: usize,
    },
}

/// 利用者が決めた置換。
#[derive(Clone)]
pub struct Replacement {
    pub(super) result: Arc<GrepResult>,
    pub(super) replacer: Arc<Replacer>,
    pub(super) target: Target,
}

/// 置き換える所の数。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub places: usize,
    pub files: usize,
    /// 置き換えられない所。
    pub refused: usize,
}

/// 書き換えと、置き換えずに残すもの。
#[derive(Debug, Default)]
pub struct Plan {
    /// 書き換えと、その中の置き換える所の数。
    pub rewrites: Vec<(FileOperation, usize)>,
    /// 置き換えないファイル（またはその一部）と、その理由。
    pub left: Vec<(PathBuf, String)>,
}

impl Replacement {
    pub fn target(&self) -> Target {
        self.target
    }

    /// 対象のファイルと、その中の対象の行。
    fn targets(&self) -> impl Iterator<Item = (&GrepFile, &[GrepLine])> {
        let files = match self.target {
            Target::All => &self.result.files[..],
            Target::File(file) | Target::Line { file, .. } => self
                .result
                .files
                .get(file)
                .map_or(&[][..], std::slice::from_ref),
        };
        files.iter().map(|file| {
            let lines = match self.target {
                Target::Line { line, .. } => {
                    file.lines.get(line).map_or(&[][..], std::slice::from_ref)
                }
                Target::All | Target::File(_) => &file.lines,
            };
            (file, lines)
        })
    }

    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.targets().map(|(file, _)| file.path.as_path())
    }

    pub fn totals(&self) -> Totals {
        let mut totals = Totals::default();
        for (_, lines) in self.targets() {
            let before = totals.places;
            for change in lines.iter().flat_map(|line| self.replacer.changes(line)) {
                match change {
                    Change::Replace { .. } => totals.places += 1,
                    Change::Unchanged => {}
                    Change::Refused(_) => totals.refused += 1,
                }
            }
            totals.files += usize::from(totals.places > before);
        }
        totals
    }

    /// ファイルを読み、書き換えを作る。`unsaved` のファイルは書き換えない。
    /// ディスクを読むので、バックグラウンドで呼ぶ。
    pub fn plan(&self, unsaved: &BTreeSet<PathBuf>) -> Plan {
        let mut plan = Plan::default();
        for (file, lines) in self.targets() {
            let path = &file.path;
            let changes: Vec<Vec<Change>> = lines
                .iter()
                .map(|line| self.replacer.changes(line))
                .collect();
            let count = |wanted: fn(&Change) -> bool| {
                changes
                    .iter()
                    .flatten()
                    .filter(|change| wanted(change))
                    .count()
            };
            let places = count(|change| matches!(change, Change::Replace { .. }));
            if places > 0 {
                let rewrite = if unsaved.contains(path) {
                    Err(tr!(
                        "保存できていない変更があります",
                        "There are changes that could not be saved",
                        "저장하지 못한 변경 사항이 있습니다"
                    )
                    .to_owned())
                } else {
                    rewrite(path, lines, changes.iter())
                };
                match rewrite {
                    Ok(rewrite) => plan
                        .rewrites
                        .extend(rewrite.map(|rewrite| (FileOperation::Rewrite(rewrite), places))),
                    Err(reason) => {
                        plan.left.push((path.clone(), reason));
                        continue;
                    }
                }
            }
            let mut refused = changes.iter().flatten().filter_map(|change| match change {
                Change::Refused(reason) => Some(*reason),
                _ => None,
            });
            if let Some(reason) = refused.next() {
                let count = 1 + refused.count();
                let matches = plural(count, "match", "matches");
                let text = tr_format!(
                    "{count} か所は、{reason}",
                    "{count} {matches} skipped ({reason})",
                    "{count}곳을 건너뛰었습니다({reason})"
                );
                plan.left.push((path.clone(), text));
            }
        }
        plan
    }
}

/// `path` の `lines` に `changes` を行う書き換え。検索したときの行と違えば、理由を返す。
fn rewrite<'a>(
    path: &Path,
    lines: &[GrepLine],
    changes: impl Iterator<Item = &'a Vec<Change>>,
) -> Result<Option<Rewrite>, String> {
    let text = document::load(path).map_err(|error| error.to_string())?;
    let mut at = 0;
    let mut in_file = (0u32..).zip(text.split('\n').map(|line| {
        let start = at;
        at += line.len() + 1;
        (start, line)
    }));
    let mut replacements = Vec::new();
    for (line, changes) in lines.iter().zip(changes) {
        let (start, found) = in_file
            .find(|(number, _)| *number == line.line)
            .map(|(_, found)| found)
            .ok_or_else(changed)?;
        // 切った行は比べられない。そこは置き換えない。
        let Some(source) = &line.source else {
            continue;
        };
        if found != source.text {
            return Err(changed());
        }
        replacements.extend(changes.iter().filter_map(|change| match change {
            Change::Replace { range, new } => {
                Some((start + range.start..start + range.end, new.clone()))
            }
            Change::Unchanged | Change::Refused(_) => None,
        }));
    }
    Rewrite::new(path.to_path_buf(), &text, replacements).map_err(|error| error.to_string())
}

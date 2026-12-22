//! ファイルツリーの行に出す、パスごとの Git の状態。
//!
//! `git status` の一覧（ステージ済み・未ステージ・無視）を、パスから引ける形にまとめる。
//! ディレクトリには、中にある変更をまとめた状態を付ける。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use icu_normalizer::ComposingNormalizerBorrowed;

use super::log::{ChangeKind, ChangedFile};
use super::status::WorkingChanges;

/// どこまでステージしたか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// 変更はすべてステージ済み。
    Staged,
    /// ステージした変更と、していない変更の両方がある。
    Partial,
    /// 追跡しているファイルに、ステージしていない変更がある。
    Unstaged,
    /// 追跡していない。
    Untracked,
    /// 競合している。
    Conflicted,
    /// 無視している。
    Ignored,
}

impl Stage {
    /// 同じファイル、または同じディレクトリの中の、2 つの状態をまとめる。
    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (a, b) if a == b => a,
            (Self::Conflicted, _) | (_, Self::Conflicted) => Self::Conflicted,
            (Self::Staged | Self::Partial, _) | (_, Self::Staged | Self::Partial) => Self::Partial,
            _ => Self::Unstaged,
        }
    }

    /// 色に頼らずに見分けるための記号。
    pub fn mark(self) -> &'static str {
        match self {
            Self::Staged => "●",
            Self::Partial => "◐",
            Self::Unstaged => "○",
            Self::Untracked => "?",
            Self::Conflicted => "!",
            Self::Ignored => "",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Staged => "ステージ済み",
            Self::Partial => "一部だけステージ済み",
            Self::Unstaged => "未ステージ",
            Self::Untracked => "追跡していません",
            Self::Conflicted => "競合しています",
            Self::Ignored => "無視しています",
        }
    }
}

/// 1 つのパスの状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathStatus {
    stage: Stage,
    /// 変更の種類。中の変更をまとめたディレクトリと、無視しているパスにはない。
    kind: Option<ChangeKind>,
}

impl PathStatus {
    pub fn stage(self) -> Stage {
        self.stage
    }

    /// 行の右端に出す短い印。例: `M ●`。無視しているパスなら空。
    pub fn badge(self) -> String {
        let mark = self.stage.mark();
        match self.kind {
            // 追跡していない・競合は、記号だけで種類まで分かる。
            Some(kind) if !matches!(self.stage, Stage::Untracked | Stage::Conflicted) => {
                format!("{} {mark}", kind.letter())
            }
            _ => mark.to_owned(),
        }
    }

    /// 印の意味を言葉で表したもの。例: `変更・ステージ済み`。
    pub fn description(self) -> String {
        let stage = self.stage.label();
        let kind = match self.kind {
            Some(ChangeKind::Added) => "追加",
            Some(ChangeKind::Modified) => "変更",
            Some(ChangeKind::Deleted) => "削除",
            Some(ChangeKind::Renamed) => "名前の変更",
            Some(ChangeKind::Copied) => "コピー",
            Some(ChangeKind::Other) => "種類の変更",
            Some(ChangeKind::Untracked | ChangeKind::Unmerged) | None => return stage.to_owned(),
        };
        format!("{kind}・{stage}")
    }
}

/// リポジトリの最上位からの相対パスで引く、状態の表。
#[derive(Clone, Debug, Default)]
pub struct TreeStatus {
    paths: HashMap<String, PathStatus>,
    /// `git` が中まで見ないディレクトリ（追跡していない入れ子のリポジトリ）。
    nested: HashSet<String>,
    ignored: HashSet<String>,
}

impl TreeStatus {
    pub(super) fn new(changes: &WorkingChanges) -> Self {
        let mut status = Self::default();
        for file in changes.staged() {
            status.add(file, Stage::Staged);
        }
        for file in changes.unstaged() {
            let stage = match file.kind() {
                ChangeKind::Untracked => Stage::Untracked,
                ChangeKind::Unmerged => Stage::Conflicted,
                _ => Stage::Unstaged,
            };
            status.add(file, stage);
        }
        status.ignored = changes
            .ignored()
            .iter()
            .map(|path| compose(path.trim_end_matches('/')).into_owned())
            .collect();
        status
    }

    fn add(&mut self, file: &ChangedFile, stage: Stage) {
        let path = compose(file.path());
        let trimmed = path.trim_end_matches('/');
        if trimmed.len() < path.len() {
            self.nested.insert(trimmed.to_owned());
        }
        self.merge(trimmed, stage, Some(file.kind()));
        for dir in ancestors(trimmed) {
            self.merge(dir, stage, None);
        }
    }

    fn merge(&mut self, path: &str, stage: Stage, kind: Option<ChangeKind>) {
        if let Some(status) = self.paths.get_mut(path) {
            // 種類は先に足した、ステージ済みの方を残す（追加してから変えたファイルは「追加」）。
            status.stage = status.stage.merge(stage);
        } else {
            self.paths
                .insert(path.to_owned(), PathStatus { stage, kind });
        }
    }

    /// `path` の状態。変更も無視もしていなければ `None`。
    pub fn get(&self, path: &str) -> Option<PathStatus> {
        let path = compose(path);
        if let Some(status) = self.paths.get(path.as_ref()) {
            return Some(*status);
        }
        let mut around = std::iter::once(path.as_ref()).chain(ancestors(&path));
        around.find_map(|path| {
            if self.ignored.contains(path) {
                Some(PathStatus {
                    stage: Stage::Ignored,
                    kind: None,
                })
            } else if self.nested.contains(path) {
                self.paths.get(path).copied()
            } else {
                None
            }
        })
    }

    pub fn is_ignored(&self, path: &str) -> bool {
        self.get(path)
            .is_some_and(|status| status.stage == Stage::Ignored)
    }
}

/// 濁点などを合成した形（NFC）に揃える。macOS では、`git` は合成した形で、ディレクトリの
/// 一覧はファイルを作ったときの形で名前を返すので、そのままでは日本語の名前が一致しない。
pub(super) fn compose(path: &str) -> Cow<'_, str> {
    if path.is_ascii() {
        return Cow::Borrowed(path);
    }
    ComposingNormalizerBorrowed::new_nfc().normalize(path)
}

/// `path` の親のディレクトリを、近い方から。最上位（空文字列）は含まない。
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(parent(path), |dir| parent(dir))
}

fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(dir, _)| dir)
}

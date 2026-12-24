//! ファイルツリーの行に出す、パスごとの Git の状態。
//!
//! `git status` の一覧（ステージ済み・未ステージ・無視）を、パスから引ける形にまとめる。
//! ディレクトリには、中にある変更をまとめた状態を付ける。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use icu_normalizer::ComposingNormalizerBorrowed;

use super::log::{ChangeKind, ChangedFile};
use super::status::WorkingChanges;
use crate::localization::{tr, tr_format};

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
            Self::Staged => tr!("ステージ済み", "Staged", "스테이지됨"),
            Self::Partial => tr!(
                "一部だけステージ済み",
                "Partially staged",
                "일부만 스테이지됨"
            ),
            Self::Unstaged => tr!("未ステージ", "Unstaged", "스테이지되지 않음"),
            Self::Untracked => tr!("追跡していません", "Untracked", "추적되지 않음"),
            Self::Conflicted => tr!("競合しています", "Conflicted", "충돌함"),
            Self::Ignored => tr!("無視しています", "Ignored", "무시됨"),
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
            Some(ChangeKind::Added) => tr!("追加", "Added", "추가됨"),
            Some(ChangeKind::Modified) => tr!("変更", "Modified", "수정됨"),
            Some(ChangeKind::Deleted) => tr!("削除", "Deleted", "삭제됨"),
            Some(ChangeKind::Renamed) => tr!("名前の変更", "Renamed", "이름 변경됨"),
            Some(ChangeKind::Copied) => tr!("コピー", "Copied", "복사됨"),
            Some(ChangeKind::Other) => tr!("種類の変更", "Type changed", "유형 변경됨"),
            Some(ChangeKind::Untracked | ChangeKind::Unmerged) | None => return stage.to_owned(),
        };
        tr_format!("{kind}・{stage}", "{kind} · {stage}", "{kind} · {stage}")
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
pub fn compose(path: &str) -> Cow<'_, str> {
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

#[cfg(test)]
mod tests {
    use super::{Stage, TreeStatus};
    use crate::git::status::parse_status;

    /// `status --porcelain=v1 -z` の記録を並べたものから作る。
    fn tree(records: &[&str]) -> TreeStatus {
        let output = records.join("\0") + "\0";
        TreeStatus::new(&parse_status(&output))
    }

    fn stage(tree: &TreeStatus, path: &str) -> Option<Stage> {
        tree.get(path).map(super::PathStatus::stage)
    }

    #[test]
    fn each_record_becomes_the_stage_of_its_file() {
        let tree = tree(&[
            "M  staged",
            "MM partial",
            " M unstaged",
            "?? untracked",
            "UU conflict",
            "!! ignored",
        ]);

        for (path, expected) in [
            ("staged", Stage::Staged),
            ("partial", Stage::Partial),
            ("unstaged", Stage::Unstaged),
            ("untracked", Stage::Untracked),
            ("conflict", Stage::Conflicted),
            ("ignored", Stage::Ignored),
        ] {
            assert_eq!(stage(&tree, path), Some(expected), "{path}");
        }
        assert_eq!(stage(&tree, "clean"), None);
    }

    #[test]
    fn a_file_added_and_then_edited_stays_an_addition() {
        let status = tree(&["AM a.rs"]).get("a.rs").unwrap();

        assert_eq!(status.stage(), Stage::Partial);
        assert_eq!(status.badge(), "A ◐");
        assert_eq!(status.description(), "追加・一部だけステージ済み");
    }

    #[test]
    fn badges_and_descriptions_name_the_kind_only_where_it_adds_information() {
        for (record, badge, description) in [
            ("M  f", "M ●", "変更・ステージ済み"),
            (" D f", "D ○", "削除・未ステージ"),
            ("R  f\0old", "R ●", "名前の変更・ステージ済み"),
            ("?? f", "?", "追跡していません"),
            ("UU f", "!", "競合しています"),
            ("!! f", "", "無視しています"),
        ] {
            let status = tree(&[record]).get("f").unwrap();

            assert_eq!(status.badge(), badge, "{record:?}");
            assert_eq!(status.description(), description, "{record:?}");
        }
    }

    #[test]
    fn a_directory_combines_the_stages_inside_it() {
        for (records, expected) in [
            (&["M  d/a", "A  d/b"][..], Stage::Staged),
            (&[" M d/a", " D d/b"][..], Stage::Unstaged),
            (&["?? d/a", "?? d/b"][..], Stage::Untracked),
            (&["?? d/a", " M d/b"][..], Stage::Unstaged),
            (&["M  d/a", " M d/b"][..], Stage::Partial),
            (&["M  d/a", "?? d/b"][..], Stage::Partial),
            (&["UU d/a", "M  d/b", "?? d/c"][..], Stage::Conflicted),
        ] {
            let status = tree(records).get("d").unwrap();

            assert_eq!(status.stage(), expected, "{records:?}");
            // ディレクトリには変更の種類がない。
            assert_eq!(status.badge(), expected.mark(), "{records:?}");
            assert_eq!(status.description(), expected.label(), "{records:?}");
        }
    }

    #[test]
    fn every_ancestor_carries_the_status_but_not_siblings() {
        let tree = tree(&[" M a/b/c.rs"]);

        assert_eq!(stage(&tree, "a"), Some(Stage::Unstaged));
        assert_eq!(stage(&tree, "a/b"), Some(Stage::Unstaged));
        assert_eq!(stage(&tree, "a/other"), None);
        assert_eq!(stage(&tree, "a/b/c"), None);
    }

    #[test]
    fn everything_inside_an_ignored_directory_is_ignored() {
        let tree = tree(&["!! target/"]);

        for path in ["target", "target/debug", "target/debug/app"] {
            assert!(tree.is_ignored(path), "{path}");
        }
        assert!(!tree.is_ignored("targets"));
        assert!(!tree.is_ignored("src/target"));
    }

    #[test]
    fn everything_inside_a_nested_repository_is_untracked() {
        let tree = tree(&["?? vendor/lib/"]);

        for path in ["vendor", "vendor/lib", "vendor/lib/src/a.rs"] {
            assert_eq!(stage(&tree, path), Some(Stage::Untracked), "{path}");
        }
        assert_eq!(stage(&tree, "vendor/other"), None);
    }

    #[test]
    fn japanese_names_match_in_composed_and_decomposed_forms() {
        // 「が」の合成した形と、分解した形。
        let (composed, decomposed) = ("\u{304c}", "\u{304b}\u{3099}");
        for (listed, asked) in [(composed, decomposed), (decomposed, composed)] {
            let tree = tree(&[
                &format!(" M {listed}/{listed}.txt"),
                &format!("!! {listed}.log"),
            ]);

            assert_eq!(stage(&tree, asked), Some(Stage::Unstaged));
            assert_eq!(
                stage(&tree, &format!("{asked}/{asked}.txt")),
                Some(Stage::Unstaged)
            );
            assert!(tree.is_ignored(&format!("{asked}.log")));
        }
    }
}

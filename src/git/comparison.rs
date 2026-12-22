//! 1 つのファイルの新旧の比較。何と何を比べるかと、そのパッチを出す `git` の引数。

use super::WorkingChanges;
use super::log::{ChangeKind, ChangedFile};

/// パッチに含める、変更の前後の行数。ファイル全体を入れて、ビューで畳んだ行を開けるようにする。
const WHOLE_FILE: &str = "--unified=10000000";

/// 比べる 2 つの版。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Revisions {
    /// コミットと、その最初の親。`parent` がなければ最初のコミット。
    Commit { oid: String, parent: Option<String> },
    /// HEAD とインデックス。
    Staged,
    /// インデックスと作業ツリー。
    Unstaged,
}

/// 1 つのファイルの、2 つの版の比較。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    revisions: Revisions,
    file: ChangedFile,
}

impl Comparison {
    pub fn new(revisions: Revisions, file: ChangedFile) -> Self {
        Self { revisions, file }
    }

    pub fn revisions(&self) -> &Revisions {
        &self.revisions
    }

    pub fn file(&self) -> &ChangedFile {
        &self.file
    }

    /// 同じファイルの同じ版どうしの比較か。変更の種類の違いは問わない。
    pub fn is_same_target(&self, other: &Self) -> bool {
        self.revisions == other.revisions && self.file.path() == other.file.path()
    }

    /// 読み直した変更 `changes` に合わせた比較。変更がなくなっていれば `None`。
    /// コミットの比較は変わらない。
    pub fn updated(&self, changes: &WorkingChanges) -> Option<Self> {
        let files = match self.revisions {
            Revisions::Commit { .. } => return Some(self.clone()),
            Revisions::Staged => changes.staged(),
            Revisions::Unstaged => changes.unstaged(),
        };
        files
            .iter()
            .find(|file| file.path() == self.file.path())
            .map(|file| Self::new(self.revisions.clone(), file.clone()))
    }

    /// パッチを出す `git` の引数。
    pub(super) fn args(&self) -> Vec<&str> {
        // パスに含まれる `*` などを、パターンとして読ませない。
        let mut args = vec!["--literal-pathspecs"];
        let untracked = self.file.kind() == ChangeKind::Untracked;
        match &self.revisions {
            Revisions::Commit { .. } => args.extend(["diff-tree", "-r", "--no-commit-id"]),
            Revisions::Staged => args.extend(["diff", "--cached"]),
            Revisions::Unstaged if untracked => args.extend(["diff", "--no-index"]),
            // 競合しているファイルは、2 つの版の比較になるように自分の側と比べる。
            Revisions::Unstaged if self.file.kind() == ChangeKind::Unmerged => {
                args.extend(["diff", "--ours"]);
            }
            Revisions::Unstaged => args.push("diff"),
        }
        // 利用者の差分の設定（外部の差分ツール・色・接頭辞など）に、書式を左右させない。
        args.extend([
            "--patch",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--submodule=short",
            "-M",
            WHOLE_FILE,
        ]);
        if let Revisions::Commit { oid, parent } = &self.revisions {
            match parent {
                Some(parent) => args.extend([parent.as_str(), oid]),
                None => args.extend(["--root", oid]),
            }
        }
        args.push("--");
        if untracked {
            args.push("/dev/null");
        }
        // 元のパスも渡さないと、名前の変更ではなく追加に見える。
        args.extend(self.file.old_path());
        args.push(self.file.path());
        args
    }
}

#[cfg(test)]
mod tests {
    use super::super::status::parse_status;
    use super::{ChangeKind, ChangedFile, Comparison, Revisions};

    fn file(kind: ChangeKind, path: &str) -> ChangedFile {
        ChangedFile::new(kind, path, None)
    }

    fn commit(oid: &str) -> Revisions {
        Revisions::Commit {
            oid: oid.into(),
            parent: None,
        }
    }

    #[test]
    fn same_target_ignores_the_kind_of_change() {
        let modified = Comparison::new(Revisions::Staged, file(ChangeKind::Modified, "a"));
        let deleted = Comparison::new(Revisions::Staged, file(ChangeKind::Deleted, "a"));

        assert!(modified.is_same_target(&deleted));
    }

    #[test]
    fn a_different_revision_or_path_is_another_target() {
        let base = Comparison::new(Revisions::Staged, file(ChangeKind::Modified, "a"));

        for other in [
            Comparison::new(Revisions::Unstaged, file(ChangeKind::Modified, "a")),
            Comparison::new(Revisions::Staged, file(ChangeKind::Modified, "b")),
            Comparison::new(commit("1"), file(ChangeKind::Modified, "a")),
        ] {
            assert!(!base.is_same_target(&other), "{other:?}");
        }
        let first = Comparison::new(commit("1"), file(ChangeKind::Modified, "a"));
        let second = Comparison::new(commit("2"), file(ChangeKind::Modified, "a"));
        assert!(!first.is_same_target(&second));
    }

    #[test]
    fn updated_takes_the_change_from_its_own_list() {
        let changes = parse_status("AD a\0");
        let staged = Comparison::new(Revisions::Staged, file(ChangeKind::Modified, "a"));
        let unstaged = Comparison::new(Revisions::Unstaged, file(ChangeKind::Modified, "a"));

        let staged = staged.updated(&changes).unwrap();
        let unstaged = unstaged.updated(&changes).unwrap();

        assert_eq!(staged.revisions(), &Revisions::Staged);
        assert_eq!(staged.file().kind(), ChangeKind::Added);
        assert_eq!(unstaged.revisions(), &Revisions::Unstaged);
        assert_eq!(unstaged.file().kind(), ChangeKind::Deleted);
    }

    #[test]
    fn updated_is_none_when_the_change_is_gone_from_its_side() {
        let changes = parse_status("M  a\0");

        let unstaged = Comparison::new(Revisions::Unstaged, file(ChangeKind::Modified, "a"));
        let other = Comparison::new(Revisions::Staged, file(ChangeKind::Modified, "b"));

        assert_eq!(unstaged.updated(&changes), None);
        assert_eq!(other.updated(&changes), None);
    }

    #[test]
    fn a_commit_comparison_never_changes() {
        let comparison = Comparison::new(commit("1"), file(ChangeKind::Modified, "a"));

        for output in ["", " D a\0"] {
            assert_eq!(
                comparison.updated(&parse_status(output)),
                Some(comparison.clone())
            );
        }
    }
}

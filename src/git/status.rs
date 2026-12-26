//! コミットしていない変更。`git status` の出力から読む。

use super::log::{ChangeKind, ChangedFile};
use super::tree_status::compose;

/// コミットしていない変更。同じファイルが両方に入ることもある。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkingChanges {
    staged: Vec<ChangedFile>,
    unstaged: Vec<ChangedFile>,
    ignored: Vec<String>,
    in_progress: Option<InProgress>,
}

/// コミットすると終わる、途中の操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InProgress {
    /// マージの途中か。違いがなくてもコミットできる。
    pub merging: bool,
    /// `git` が用意したメッセージ。
    pub message: String,
}

impl WorkingChanges {
    /// マージやチェリーピックなどの途中なら、その様子。
    pub fn in_progress(&self) -> Option<&InProgress> {
        self.in_progress.as_ref()
    }

    pub(super) fn set_in_progress(&mut self, in_progress: Option<InProgress>) {
        self.in_progress = in_progress;
    }

    /// 競合しているファイルがあるか。
    pub fn has_conflicts(&self) -> bool {
        self.unstaged
            .iter()
            .any(|file| file.kind() == ChangeKind::Unmerged)
    }

    /// ステージ済みの変更（HEAD とインデックスの違い）。
    pub fn staged(&self) -> &[ChangedFile] {
        &self.staged
    }

    /// ステージしていない変更（インデックスと作業ツリーの違い）。追跡していないファイルと、
    /// 競合しているファイルも入る。
    pub fn unstaged(&self) -> &[ChangedFile] {
        &self.unstaged
    }

    /// `path` のステージ済みの変更。
    pub fn staged_file(&self, path: &str) -> Option<&ChangedFile> {
        find(&self.staged, path)
    }

    /// `path` のステージしていない変更。
    pub fn unstaged_file(&self, path: &str) -> Option<&ChangedFile> {
        find(&self.unstaged, path)
    }

    /// 無視しているパス。リポジトリの最上位からの相対パスで、ディレクトリなら `/` で終わる。
    /// 無視しているディレクトリの中身は出ない。
    pub fn ignored(&self) -> &[String] {
        &self.ignored
    }
}

fn find<'a>(files: &'a [ChangedFile], path: &str) -> Option<&'a ChangedFile> {
    let path = compose(path);
    files.iter().find(|file| compose(file.path()) == path)
}

/// `status --porcelain=v1 -z` の出力を読む。
pub(super) fn parse_status(output: &str) -> WorkingChanges {
    let mut changes = WorkingChanges::default();
    let mut records = output.split('\0');
    while let Some(record) = records.next() {
        // 「XY パス」。X はインデックス、Y は作業ツリーの状態。
        let (Some(codes), Some(path)) = (record.get(..2), record.get(3..)) else {
            continue;
        };
        let (index, worktree) = (codes.as_bytes()[0], codes.as_bytes()[1]);
        // 名前の変更・コピーなら、次に元のパスが続く。
        let old_path = [index, worktree]
            .iter()
            .any(|code| matches!(code, b'R' | b'C'))
            .then(|| records.next().unwrap_or_default().to_owned());
        match codes {
            "!!" => changes.ignored.push(path.to_owned()),
            "??" => changes
                .unstaged
                .push(ChangedFile::new(ChangeKind::Untracked, path, None)),
            "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" => changes
                .unstaged
                .push(ChangedFile::new(ChangeKind::Unmerged, path, None)),
            _ => {
                for (code, section) in [
                    (index, &mut changes.staged),
                    (worktree, &mut changes.unstaged),
                ] {
                    if code == b' ' {
                        continue;
                    }
                    let kind = ChangeKind::from_code(code);
                    let old_path = old_path.clone().filter(|_| kind.has_old_path());
                    section.push(ChangedFile::new(kind, path, old_path));
                }
            }
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::{ChangeKind, ChangedFile, parse_status};

    /// 種類・パス・元のパスの組にして比べやすくする。
    fn entries(files: &[ChangedFile]) -> Vec<(ChangeKind, &str, Option<&str>)> {
        files
            .iter()
            .map(|file| (file.kind(), file.path(), file.old_path()))
            .collect()
    }

    #[test]
    fn splits_index_and_work_tree_changes() {
        let changes = parse_status("M  staged.rs\0 M unstaged.rs\0A  added.rs\0 D gone.rs\0");

        assert_eq!(
            entries(changes.staged()),
            [
                (ChangeKind::Modified, "staged.rs", None),
                (ChangeKind::Added, "added.rs", None),
            ]
        );
        assert_eq!(
            entries(changes.unstaged()),
            [
                (ChangeKind::Modified, "unstaged.rs", None),
                (ChangeKind::Deleted, "gone.rs", None),
            ]
        );
    }

    #[test]
    fn a_file_changed_on_both_sides_is_in_both_lists() {
        let changes = parse_status("MM a.rs\0");

        let expected = [(ChangeKind::Modified, "a.rs", None)];
        assert_eq!(entries(changes.staged()), expected);
        assert_eq!(entries(changes.unstaged()), expected);
    }

    #[test]
    fn untracked_files_are_only_unstaged() {
        let changes = parse_status("?? 新しい ファイル.txt\0");

        assert_eq!(entries(changes.staged()), []);
        assert_eq!(
            entries(changes.unstaged()),
            [(ChangeKind::Untracked, "新しい ファイル.txt", None)]
        );
    }

    #[test]
    fn every_conflict_code_is_unmerged_and_only_unstaged() {
        for code in ["DD", "AU", "UD", "UA", "DU", "AA", "UU"] {
            let changes = parse_status(&format!("{code} c.rs\0"));

            assert_eq!(entries(changes.staged()), [], "{code}");
            assert_eq!(
                entries(changes.unstaged()),
                [(ChangeKind::Unmerged, "c.rs", None)],
                "{code}"
            );
        }
    }

    #[test]
    fn a_rename_keeps_the_old_path_only_on_the_renamed_side() {
        // 元のパスは次の区切りに続く。その後の記録がずれないことも確かめる。
        let changes = parse_status("RM new.rs\0old.rs\0 M next.rs\0");

        assert_eq!(
            entries(changes.staged()),
            [(ChangeKind::Renamed, "new.rs", Some("old.rs"))]
        );
        assert_eq!(
            entries(changes.unstaged()),
            [
                (ChangeKind::Modified, "new.rs", None),
                (ChangeKind::Modified, "next.rs", None),
            ]
        );
    }

    #[test]
    fn a_rename_in_the_work_tree_has_its_old_path_on_the_unstaged_side() {
        let changes = parse_status(" R new.rs\0old.rs\0");

        assert_eq!(entries(changes.staged()), []);
        assert_eq!(
            entries(changes.unstaged()),
            [(ChangeKind::Renamed, "new.rs", Some("old.rs"))]
        );
    }

    #[test]
    fn a_copy_has_its_old_path() {
        let changes = parse_status("C  copy.rs\0origin.rs\0");

        assert_eq!(
            entries(changes.staged()),
            [(ChangeKind::Copied, "copy.rs", Some("origin.rs"))]
        );
    }

    #[test]
    fn empty_output_and_ignored_files_give_no_changes() {
        for output in ["", "!! target/\0"] {
            let changes = parse_status(output);
            assert_eq!(entries(changes.staged()), [], "{output:?}");
            assert_eq!(entries(changes.unstaged()), [], "{output:?}");
        }
    }

    #[test]
    fn ignored_paths_are_listed_as_git_wrote_them() {
        let changes = parse_status("!! target/\0!! a.log\0 M b.rs\0");

        assert_eq!(changes.ignored(), ["target/", "a.log"]);
    }

    #[test]
    fn a_path_finds_its_staged_and_unstaged_changes_in_either_unicode_form() {
        // 「が」は合成した形で出力され、分解した形で尋ねられる（macOS のディレクトリの一覧）。
        let changes = parse_status("MD \u{304c}.txt\0?? new\0");
        let path = "\u{304b}\u{3099}.txt";
        let kind = |file: Option<&ChangedFile>| file.map(ChangedFile::kind);

        assert_eq!(kind(changes.staged_file(path)), Some(ChangeKind::Modified));
        assert_eq!(kind(changes.unstaged_file(path)), Some(ChangeKind::Deleted));
        assert_eq!(kind(changes.staged_file("new")), None);
        assert_eq!(
            kind(changes.unstaged_file("new")),
            Some(ChangeKind::Untracked)
        );
        assert_eq!(kind(changes.unstaged_file("missing")), None);
    }
}

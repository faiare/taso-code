//! 比較で選んだ行だけを、ステージする（ステージを取り消す）。
//!
//! インデックスだけを変え、作業ツリーには触らない。

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use super::line_patch::{self, Direction, PickedLines};
use super::log::ChangeKind;
use super::{Comparison, GitError, Repository, Result, Revisions};
use crate::localization::tr;

/// 選んだ行だけのステージか、その取り消し。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialStage {
    comparison: Comparison,
    direction: Direction,
    /// 行を選んだときに見ていたパッチの [`patch_fingerprint`]。
    seen: u64,
    lines: PickedLines,
}

impl PartialStage {
    /// `comparison` の、ハッシュが `seen` のパッチで選んだ `lines`。行を選べない比較なら `None`。
    pub fn new(comparison: Comparison, seen: u64, lines: PickedLines) -> Option<Self> {
        Some(Self {
            direction: direction(&comparison)?,
            comparison,
            seen,
            lines,
        })
    }

    pub fn path(&self) -> &str {
        self.comparison.file().path()
    }

    pub fn is_unstaging(&self) -> bool {
        self.direction == Direction::Unstage
    }
}

/// 選んだ行をインデックスに当てる向き。コミットの比較・競合しているファイル・ステージしていない
/// 名前の変更（新しい名前がインデックスにない）では、行を選べない。
fn direction(comparison: &Comparison) -> Option<Direction> {
    match (comparison.revisions(), comparison.file().kind()) {
        (Revisions::Commit { .. }, _)
        | (_, ChangeKind::Unmerged | ChangeKind::Other)
        | (Revisions::Unstaged, ChangeKind::Renamed | ChangeKind::Copied) => None,
        (Revisions::Unstaged, _) => Some(Direction::Stage),
        (Revisions::Staged, _) => Some(Direction::Unstage),
    }
}

/// パッチが同じかを比べる値。
pub fn patch_fingerprint(patch: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    patch.hash(&mut hasher);
    hasher.finish()
}

/// `comparison` の `patch` の、続いて変わった行のまとまり。行を選んでステージできなければ `None`。
pub fn stageable_blocks(comparison: &Comparison, patch: &str) -> Option<Vec<PickedLines>> {
    direction(comparison)?;
    line_patch::blocks(patch.as_bytes())
}

impl Repository {
    /// `part` を当てるパッチを、いまの中身から作る。見ていた比較から変わっていたら、選んだ行が
    /// ずれているかもしれないので失敗する。
    pub(super) fn partial_patch(&self, part: &PartialStage) -> Result<Vec<u8>> {
        let outdated = || {
            GitError::new(tr!(
                "表示した後にファイルかステージの内容が変わったため、何も変えていません。比較を読み直したので、もう一度選んでください。",
                "The file or its staged contents changed after the diff was shown, so nothing was changed. The diff has been reloaded; select the lines again.",
                "차이를 표시한 뒤 파일이나 스테이지된 내용이 바뀌어 아무것도 변경하지 않았습니다. 차이를 다시 불러왔으니 다시 선택하세요."
            ))
        };
        if part.comparison.updated(&self.changes()?).as_ref() != Some(&part.comparison) {
            return Err(outdated());
        }
        let patch = self.patch_bytes(&part.comparison)?;
        if patch_fingerprint(&String::from_utf8_lossy(&patch)) != part.seen {
            return Err(outdated());
        }
        line_patch::picked_patch(&patch, part.path(), &part.lines, part.direction)
            .ok_or_else(|| GitError::new(no_picked_change()))
    }
}

/// 選んだ行に変更がないときの知らせ。
pub fn no_picked_change() -> &'static str {
    tr!(
        "選んだ行に変更がありません。",
        "The selected lines have no changes.",
        "선택한 줄에 변경 사항이 없습니다."
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::test_repo::{git, init};
    use super::super::{Comparison, Operation, Repository, Revisions};
    use super::{PartialStage, PickedLines, patch_fingerprint, stageable_blocks};

    const NAME: &str = "日本 \"a\".txt";

    /// `old` をコミットし、作業ツリーを `new` にしたリポジトリ。`None` ならファイルがない。
    fn changed(old: Option<&[u8]>, new: Option<&[u8]>) -> tempfile::TempDir {
        let dir = init();
        // 利用者の設定に、改行を変えさせない。
        git(dir.path(), &["config", "core.autocrlf", "false"]);
        let path = dir.path().join(NAME);
        if let Some(old) = old {
            std::fs::write(&path, old).unwrap();
            git(dir.path(), &["add", "."]);
            git(dir.path(), &["commit", "-qm", "old"]);
        }
        match new {
            Some(new) => std::fs::write(&path, new).unwrap(),
            None => std::fs::remove_file(&path).unwrap(),
        }
        dir
    }

    fn comparison(dir: &Path, revisions: Revisions) -> Comparison {
        let changes = Repository::discover(dir).unwrap().changes().unwrap();
        let file = match revisions {
            Revisions::Staged => changes.staged_file(NAME),
            _ => changes.unstaged_file(NAME),
        };
        Comparison::new(revisions, file.expect("a change").clone())
    }

    /// いまの比較で `lines` を選んだ操作。
    fn pick(dir: &Path, revisions: Revisions, lines: PickedLines) -> Operation {
        let comparison = comparison(dir, revisions);
        let patch = Repository::discover(dir)
            .unwrap()
            .patch(&comparison)
            .unwrap();
        let seen = patch_fingerprint(&patch);
        Operation::StageLines(PartialStage::new(comparison, seen, lines).expect("stageable"))
    }

    /// 選んだ行だけを当て、作業ツリーが変わらないことも確かめる。
    fn apply(dir: &Path, revisions: Revisions, lines: PickedLines) {
        let work = || std::fs::read(dir.join(NAME)).ok();
        let before = work();
        let operation = pick(dir, revisions, lines);
        Repository::discover(dir)
            .unwrap()
            .run_operation(&operation)
            .unwrap();
        assert_eq!(work(), before);
    }

    fn old(lines: std::ops::Range<usize>) -> PickedLines {
        PickedLines {
            old: lines,
            new: 0..0,
        }
    }

    fn new(lines: std::ops::Range<usize>) -> PickedLines {
        PickedLines {
            old: 0..0,
            new: lines,
        }
    }

    /// インデックスの中身。なければ `None`。
    fn index(dir: &Path) -> Option<Vec<u8>> {
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["show", &format!(":{NAME}")])
            .output()
            .unwrap();
        output.status.success().then_some(output.stdout)
    }

    #[track_caller]
    fn assert_index(dir: &Path, expected: &[u8]) {
        let index = index(dir).expect("in the index");
        assert_eq!(
            String::from_utf8_lossy(&index),
            String::from_utf8_lossy(expected)
        );
        assert_eq!(index, expected);
    }

    #[test]
    fn additions_changes_and_removals_are_staged_and_unstaged_separately() {
        let dir = changed(Some(b"a\nb\nc\nd\n"), Some(b"A\nb\nnew\nc\n"));
        let dir = dir.path();

        apply(dir, Revisions::Unstaged, new(1..2));
        assert_index(dir, b"A\nb\nc\nd\n");
        apply(dir, Revisions::Unstaged, new(3..4));
        assert_index(dir, b"A\nb\nnew\nc\nd\n");
        apply(dir, Revisions::Unstaged, old(5..6));
        assert_index(dir, b"A\nb\nnew\nc\n");

        apply(dir, Revisions::Staged, new(3..4));
        assert_index(dir, b"A\nb\nc\n");
        apply(dir, Revisions::Staged, old(4..5));
        assert_index(dir, b"A\nb\nc\nd\n");
        apply(dir, Revisions::Staged, new(1..2));
        assert_index(dir, b"a\nb\nc\nd\n");
    }

    #[test]
    fn every_block_can_be_staged_alone() {
        let dir = changed(Some(b"a\nb\nc\nd\ne\n"), Some(b"A\nb\nc\nD\nx\ne\n"));
        let dir = dir.path();
        let comparison = comparison(dir, Revisions::Unstaged);
        let patch = Repository::discover(dir)
            .unwrap()
            .patch(&comparison)
            .unwrap();
        let blocks = stageable_blocks(&comparison, &patch).unwrap();
        assert_eq!(blocks.len(), 2);

        apply(dir, Revisions::Unstaged, blocks[1].clone());

        assert_index(dir, b"a\nb\nc\nD\nx\ne\n");
    }

    #[test]
    fn files_without_a_final_line_break_stay_well_formed() {
        let dir = changed(Some(b"a\nb"), Some(b"a\nb\nc\nd"));
        apply(dir.path(), Revisions::Unstaged, new(3..4));
        assert_index(dir.path(), b"a\nb\nc\n");
        apply(dir.path(), Revisions::Unstaged, new(4..5));
        assert_index(dir.path(), b"a\nb\nc\nd");
        apply(dir.path(), Revisions::Staged, new(4..5));
        assert_index(dir.path(), b"a\nb\nc\n");

        let dir = changed(Some(b"a\nb\n"), Some(b"a\nb"));
        apply(dir.path(), Revisions::Unstaged, new(2..3));
        assert_index(dir.path(), b"a\nb");
        apply(dir.path(), Revisions::Staged, old(2..3));
        assert_index(dir.path(), b"a\nb\n");
    }

    #[test]
    fn line_endings_and_other_encodings_are_kept() {
        let dir = changed(Some(b"a\r\nb\r\n"), Some(b"A\r\nb\r\nc\r\n"));
        // 空白を直したり読み飛ばしたりする利用者の設定に、左右されない。
        git(dir.path(), &["config", "apply.whitespace", "fix"]);
        git(dir.path(), &["config", "apply.ignoreWhitespace", "change"]);
        apply(dir.path(), Revisions::Unstaged, new(3..4));
        assert_index(dir.path(), b"a\r\nb\r\nc\r\n");
        apply(dir.path(), Revisions::Staged, new(3..4));
        assert_index(dir.path(), b"a\r\nb\r\n");

        // 改行の種類だけの変更。
        let dir = changed(Some(b"a\nb\n"), Some(b"a\r\nb\r\n"));
        apply(dir.path(), Revisions::Unstaged, new(2..3));
        assert_index(dir.path(), b"a\nb\r\n");

        // Shift_JIS と Latin-1。
        let dir = changed(Some(b"\x93\xfa\nb\n"), Some(b"\x93\xfa\nb\n\xe9  \nz\n"));
        apply(dir.path(), Revisions::Unstaged, new(3..4));
        assert_index(dir.path(), b"\x93\xfa\nb\n\xe9  \n");
    }

    #[test]
    fn line_endings_converted_by_git_are_staged_as_git_add_would() {
        let dir = changed(Some(b"a\nb\n"), Some(b"a\r\nb\r\nc\r\nd\r\n"));
        git(dir.path(), &["config", "core.autocrlf", "true"]);

        apply(dir.path(), Revisions::Unstaged, new(3..4));

        assert_index(dir.path(), b"a\nb\nc\n");
    }

    #[test]
    fn lines_of_a_new_file_are_staged_and_all_of_them_unstaged() {
        let dir = changed(None, Some(b"a\nb\nc"));
        let dir = dir.path();
        apply(dir, Revisions::Unstaged, new(2..3));
        assert_index(dir, b"b\n");
        apply(dir, Revisions::Unstaged, new(1..4));
        assert_index(dir, b"a\nb\nc");

        apply(dir, Revisions::Staged, new(1..2));
        assert_index(dir, b"b\nc");
        apply(dir, Revisions::Staged, new(1..3));
        assert_eq!(index(dir), None);

        // `git add -N` したもの。
        git(dir, &["add", "-N", "."]);
        apply(dir, Revisions::Unstaged, new(1..2));
        assert_index(dir, b"a\n");
    }

    #[test]
    fn lines_of_a_deleted_file_are_staged_and_restored() {
        let dir = changed(Some(b"a\nb\nc\n"), None);
        let dir = dir.path();
        apply(dir, Revisions::Unstaged, old(2..3));
        assert_index(dir, b"a\nc\n");
        apply(dir, Revisions::Unstaged, old(1..3));
        assert_eq!(index(dir), None);

        apply(dir, Revisions::Staged, old(1..2));
        assert_index(dir, b"a\n");
    }

    #[test]
    fn a_file_emptied_without_deleting_it_stays_in_the_index() {
        let dir = changed(Some(b"a\nb\n"), Some(b""));

        apply(dir.path(), Revisions::Unstaged, old(1..3));
        assert_index(dir.path(), b"");
        apply(dir.path(), Revisions::Staged, old(1..2));
        assert_index(dir.path(), b"a\n");
    }

    #[test]
    fn unstaging_a_line_of_a_renamed_file_keeps_the_rename() {
        let dir = init();
        let dir = dir.path();
        std::fs::write(dir.join("before.txt"), "a\nb\nc\nd\ne\nf\n").unwrap();
        git(dir, &["add", "."]);
        git(dir, &["commit", "-qm", "before"]);
        git(dir, &["mv", "before.txt", NAME]);
        std::fs::write(dir.join(NAME), "A\nb\nc\nd\ne\nF\n").unwrap();
        git(dir, &["add", "."]);

        apply(dir, Revisions::Staged, new(1..2));

        assert_index(dir, b"a\nb\nc\nd\ne\nF\n");
        assert!(git(dir, &["status", "--porcelain"]).starts_with("RM before.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn a_change_of_the_mode_is_left_unstaged() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = changed(Some(b"a\n"), Some(b"a\nb\n"));
        let executable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(dir.path().join(NAME), executable).unwrap();

        apply(dir.path(), Revisions::Unstaged, new(2..3));

        assert_index(dir.path(), b"a\nb\n");
        assert!(git(dir.path(), &["ls-files", "-s", NAME]).starts_with("100644"));
    }

    #[test]
    fn only_the_index_is_given_to_git_apply() {
        let dir = changed(Some(b"a\n"), Some(b"b\n"));
        let args = pick(dir.path(), Revisions::Unstaged, new(1..2)).args();
        assert_eq!(args[..2], ["apply", "--cached"]);
        assert!(!args.contains(&"--reverse".to_owned()));

        git(dir.path(), &["add", "."]);
        let args = pick(dir.path(), Revisions::Staged, new(1..2)).args();
        assert!(args.contains(&"--reverse".to_owned()));
    }

    #[test]
    fn an_outdated_comparison_changes_nothing() {
        let dir = changed(Some(b"a\nb\n"), Some(b"A\nB\n"));
        let repo = Repository::discover(dir.path()).unwrap();

        // 作業ツリーが変わった。
        let edited = pick(dir.path(), Revisions::Unstaged, new(1..2));
        std::fs::write(dir.path().join(NAME), "x\nA\nB\n").unwrap();
        let error = repo.run_operation(&edited).unwrap_err().to_string();
        assert!(error.contains("もう一度選んでください"), "{error}");
        assert_index(dir.path(), b"a\nb\n");

        // ほかの所でステージした。
        let staged = pick(dir.path(), Revisions::Unstaged, new(1..2));
        git(dir.path(), &["add", "."]);
        assert!(repo.run_operation(&staged).is_err());
        assert_index(dir.path(), b"x\nA\nB\n");
    }

    #[test]
    fn a_commit_takes_only_the_staged_lines() {
        let dir = changed(Some(b"a\nb\n"), Some(b"A\nB\n"));
        let repo = Repository::discover(dir.path()).unwrap();
        apply(dir.path(), Revisions::Unstaged, new(1..2));

        repo.run_operation(&Operation::Commit {
            message: "Only the first line".into(),
            amend: None,
        })
        .unwrap();

        assert_eq!(
            git(dir.path(), &["show", &format!("HEAD:{NAME}")]),
            "A\nb\n"
        );
        assert_eq!(std::fs::read(dir.path().join(NAME)).unwrap(), b"A\nB\n");
    }
}

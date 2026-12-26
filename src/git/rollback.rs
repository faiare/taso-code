//! ファイルを、最後にコミットした中身に戻す手順。

use super::log::{ChangeKind, ChangedFile};
use super::{Operation, WorkingChanges};

/// 変更を HEAD に戻す手順。ステージを取り消してから、作業ツリーを戻す。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rollback {
    /// 戻すファイル。
    pub files: Vec<String>,
    pub first: Operation,
    pub next: Option<Operation>,
}

/// `targets`（ファイルかディレクトリ）の中の変更を戻す手順。戻すものがなければ `None`。
///
/// HEAD にないファイル（追加したものと、名前を変えた先）は、ステージを取り消すだけで残す。競合して
/// いるファイルと追跡していないファイルには触らない。
pub fn rollback(changes: &WorkingChanges, targets: &[String]) -> Option<Rollback> {
    let is_target = |file: &&ChangedFile| {
        targets.iter().any(|target| {
            file.path()
                .strip_prefix(target.as_str())
                .is_some_and(|rest| target.is_empty() || rest.is_empty() || rest.starts_with('/'))
        })
    };
    let is_conflicted = |path: &str| {
        changes
            .unstaged_file(path)
            .is_some_and(|file| file.kind() == ChangeKind::Unmerged)
    };
    let mut files = Vec::new();
    let mut unstage = Vec::new();
    let mut restore = Vec::new();
    let push = |paths: &mut Vec<String>, path: &str| {
        if !paths.iter().any(|known| known == path) {
            paths.push(path.to_owned());
        }
    };
    let staged = changes.staged().iter().map(|file| (file, true));
    let unstaged = changes.unstaged().iter().map(|file| (file, false));
    for (file, is_staged) in staged.chain(unstaged) {
        let path = file.path();
        if !is_target(&file) || file.kind() == ChangeKind::Untracked || is_conflicted(path) {
            continue;
        }
        push(&mut files, path);
        let is_new = |file: &ChangedFile| {
            matches!(
                file.kind(),
                ChangeKind::Added | ChangeKind::Renamed | ChangeKind::Copied
            )
        };
        // `git add -N` したものは、ステージしていない「追加」になる。
        if is_staged || is_new(file) {
            push(&mut unstage, path);
        }
        if file.kind() == ChangeKind::Renamed
            && let Some(old) = file.old_path()
        {
            push(&mut unstage, old);
            push(&mut restore, old);
        }
        if !is_new(file) && !changes.staged_file(path).is_some_and(is_new) {
            push(&mut restore, path);
        }
    }
    let unstage = (!unstage.is_empty()).then_some(Operation::Unstage { paths: unstage });
    let restore = (!restore.is_empty()).then_some(Operation::Discard { paths: restore });
    let (first, next) = match (unstage, restore) {
        (Some(unstage), restore) => (unstage, restore),
        (None, Some(restore)) => (restore, None),
        (None, None) => return None,
    };
    Some(Rollback { files, first, next })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Rollback, rollback};
    use crate::git::Repository;
    use crate::git::test_repo::{commit, git, init};

    fn plan(dir: &Path, targets: &[&str]) -> Option<Rollback> {
        let changes = Repository::discover(dir).unwrap().changes().unwrap();
        let targets: Vec<_> = targets.iter().map(|&target| target.to_owned()).collect();
        rollback(&changes, &targets)
    }

    fn roll_back(dir: &Path, targets: &[&str]) {
        let repository = Repository::discover(dir).unwrap();
        let plan = plan(dir, targets).expect("something to roll back");
        for operation in [Some(plan.first), plan.next].into_iter().flatten() {
            repository.run_operation(&operation).unwrap();
        }
    }

    fn status(dir: &Path) -> String {
        git(dir, &["status", "--porcelain"])
    }

    #[test]
    fn staged_and_unstaged_changes_return_to_the_last_commit() {
        let dir = init();
        let path = dir.path();
        for name in ["both.txt", "deleted.txt", "unstaged.txt", "other.txt"] {
            commit(path, name, "old");
        }
        fs::write(path.join("both.txt"), "staged\n").unwrap();
        git(path, &["add", "both.txt"]);
        fs::write(path.join("both.txt"), "unstaged\n").unwrap();
        git(path, &["rm", "-q", "deleted.txt"]);
        fs::write(path.join("unstaged.txt"), "changed\n").unwrap();
        fs::write(path.join("other.txt"), "kept\n").unwrap();

        roll_back(path, &["both.txt", "deleted.txt", "unstaged.txt"]);

        assert_eq!(status(path), " M other.txt\n");
        assert_eq!(fs::read_to_string(path.join("both.txt")).unwrap(), "old\n");
    }

    #[test]
    fn files_that_no_commit_has_are_kept() {
        let dir = init();
        let path = dir.path();
        fs::create_dir(path.join("d")).unwrap();
        commit(
            path,
            "d/old.txt",
            "a line long enough to be seen as a rename",
        );
        git(path, &["mv", "d/old.txt", "d/new.txt"]);
        fs::write(path.join("d/added.txt"), "staged\n").unwrap();
        git(path, &["add", "d/added.txt"]);
        fs::write(path.join("d/added.txt"), "edited\n").unwrap();
        fs::write(path.join("d/intended.txt"), "text\n").unwrap();
        git(path, &["add", "-N", "d/intended.txt"]);

        roll_back(path, &["d"]);

        assert_eq!(
            status(path),
            "?? d/added.txt\n?? d/intended.txt\n?? d/new.txt\n"
        );
        assert!(path.join("d/old.txt").exists());
        for (name, text) in [("added", "edited\n"), ("intended", "text\n")] {
            let file = path.join(format!("d/{name}.txt"));
            assert_eq!(fs::read_to_string(file).unwrap(), text);
        }
    }

    #[test]
    fn conflicts_untracked_and_unchanged_files_are_left_alone() {
        let dir = init();
        let path = dir.path();
        commit(path, "a.txt", "base");
        git(path, &["switch", "-qc", "topic"]);
        fs::write(path.join("a.txt"), "topic\n").unwrap();
        git(path, &["commit", "-qam", "Topic"]);
        git(path, &["switch", "-q", "main"]);
        fs::write(path.join("a.txt"), "main\n").unwrap();
        git(path, &["commit", "-qam", "Main"]);
        // 競合するので失敗で終わる。
        std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(["merge", "-q", "topic"])
            .output()
            .unwrap();
        fs::write(path.join("untracked.txt"), "").unwrap();
        assert!(status(path).contains("AA a.txt") || status(path).contains("UU a.txt"));

        assert_eq!(plan(path, &["a.txt", "untracked.txt", "README.md"]), None);
        // 名前の前だけが同じものは、対象ではない。
        fs::write(path.join("README.md"), "changed\n").unwrap();
        assert_eq!(plan(path, &["README"]), None);
    }
}

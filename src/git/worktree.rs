//! `git worktree` で作った作業ツリーの一覧。

use std::path::PathBuf;

/// 作業ツリー。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// チェックアウトしているブランチ。離れていれば `None`。
    pub branch: Option<String>,
}

/// `git worktree list --porcelain -z` の出力を読む。開けないもの（作業ツリーのないリポジトリと、
/// ディレクトリが消えたもの）は除く。
pub(super) fn parse(output: &str) -> Vec<Worktree> {
    output
        .split("\0\0")
        .filter_map(|record| {
            let mut worktree = None;
            for line in record.split('\0') {
                let (key, value) = line.split_once(' ').unwrap_or((line, ""));
                match key {
                    "worktree" => {
                        worktree = Some(Worktree {
                            path: value.into(),
                            branch: None,
                        });
                    }
                    "branch" => {
                        let name = value.strip_prefix("refs/heads/").unwrap_or(value);
                        worktree.as_mut()?.branch = Some(name.to_owned());
                    }
                    "bare" | "prunable" => return None,
                    _ => {}
                }
            }
            worktree
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Worktree;
    use crate::git::Repository;
    use crate::git::test_repo::{git, init};

    #[test]
    fn lists_the_worktrees_that_can_be_opened() {
        let dir = init();
        let others = tempfile::tempdir().unwrap();
        let others = others.path().canonicalize().unwrap();
        for (name, args) in [("topic dir", ["-b", "feat/x"]), ("gone", ["-b", "gone"])] {
            let path = others.join(name);
            git(
                dir.path(),
                &[
                    "worktree",
                    "add",
                    "-q",
                    args[0],
                    args[1],
                    path.to_str().unwrap(),
                ],
            );
        }
        let detached = others.join("detached");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                "-q",
                "--detach",
                detached.to_str().unwrap(),
            ],
        );
        std::fs::remove_dir_all(others.join("gone")).unwrap();

        let mut worktrees = Repository::discover(dir.path())
            .unwrap()
            .worktrees()
            .unwrap();
        worktrees.sort_by_key(|worktree| worktree.branch.clone());

        let worktree = |path, branch: Option<&str>| Worktree {
            path,
            branch: branch.map(str::to_owned),
        };
        assert_eq!(
            worktrees,
            [
                worktree(detached, None),
                worktree(others.join("topic dir"), Some("feat/x")),
                worktree(dir.path().canonicalize().unwrap(), Some("main")),
            ]
        );
    }
}

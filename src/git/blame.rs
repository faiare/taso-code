//! ファイルの各行を最後に変えたコミット（`git blame`）。

use std::collections::HashMap;

/// 行を最後に変えたコミット。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlamedCommit {
    pub author: String,
    /// 作成日時の UNIX 時刻（秒）。
    pub timestamp: i64,
}

/// ファイルの行ごとの、最後に変えたコミット。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blame {
    commits: Vec<BlamedCommit>,
    /// 行ごとの、`commits` での位置。まだコミットしていない行は `None`。
    lines: Vec<Option<usize>>,
}

impl Blame {
    /// `git blame --porcelain` の出力を読む。
    pub(super) fn parse(output: &str) -> Self {
        let mut blame = Self::default();
        let mut known: HashMap<&str, usize> = HashMap::new();
        let mut lines = output.split('\n');
        while let Some(header) = lines.next() {
            let Some(oid) = header.split(' ').next().filter(|oid| !oid.is_empty()) else {
                continue;
            };
            // コミットの情報は、そのコミットが初めて出たときだけ付く。
            let (mut author, mut timestamp) = ("", 0);
            for line in lines.by_ref() {
                if line.starts_with('\t') {
                    break;
                }
                if let Some(name) = line.strip_prefix("author ") {
                    author = name;
                } else if let Some(time) = line.strip_prefix("author-time ") {
                    timestamp = time.parse().unwrap_or_default();
                }
            }
            // コミットしていない行は、0 だけのハッシュになる。
            let commit = (!oid.bytes().all(|byte| byte == b'0')).then(|| {
                *known.entry(oid).or_insert_with(|| {
                    blame.commits.push(BlamedCommit {
                        author: author.to_owned(),
                        timestamp,
                    });
                    blame.commits.len() - 1
                })
            });
            blame.lines.push(commit);
        }
        blame
    }

    /// `line` 行目（0 始まり）を最後に変えたコミット。
    pub fn commit(&self, line: usize) -> Option<&BlamedCommit> {
        self.commits.get((*self.lines.get(line)?)?)
    }
}

#[cfg(test)]
mod tests {
    use crate::git::Repository;
    use crate::git::test_repo::{commit, git, init};

    #[test]
    fn each_line_has_its_commit_and_uncommitted_lines_have_none() {
        let dir = init();
        commit(dir.path(), "a.txt", "author someone");
        git(dir.path(), &["config", "user.name", "x"]);
        std::fs::write(dir.path().join("a.txt"), "author someone\nsecond\n").unwrap();
        git(
            dir.path(),
            &[
                "commit",
                "-qam",
                "Second",
                "--author=Someone Else <else@example.com>",
                "--date=2026-01-02T03:04:05Z",
            ],
        );
        std::fs::write(
            dir.path().join("a.txt"),
            "author someone\nnew\nsecond\nlast\n",
        )
        .unwrap();

        let blame = Repository::discover(dir.path())
            .unwrap()
            .blame("a.txt")
            .unwrap();

        let author = |line| blame.commit(line).map(|commit| commit.author.as_str());
        assert_eq!(author(0), Some("Tester"));
        assert_eq!(author(1), None);
        assert_eq!(author(2), Some("Someone Else"));
        assert_eq!(blame.commit(2).unwrap().timestamp, 1_767_323_045);
        assert_eq!(author(3), None);
        assert_eq!(author(4), None);
    }

    #[test]
    fn names_with_pattern_characters_and_unknown_files_are_told_apart() {
        let dir = init();
        commit(dir.path(), "[a].txt", "one");
        let repository = Repository::discover(dir.path()).unwrap();

        assert!(repository.blame("[a].txt").unwrap().commit(0).is_some());
        assert!(repository.blame("missing.txt").is_err());
    }
}

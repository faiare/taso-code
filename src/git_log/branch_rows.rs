//! ブランチとタグの一覧に並べる行。

use std::cmp::Reverse;

use crate::git::{Ref, RefKind, Snapshot};

/// 一覧の 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchRow {
    /// ブランチを離れているときの、今いるコミット。
    Detached { oid: String },
    /// `snapshot.refs()` の `ix` 番目。
    Ref { ix: usize, current: bool },
}

/// `kind` の行を並べる。今いるところを先頭に、ほかは新しくコミットした順に置く。
///
/// `filter` は空白で区切った語で、すべてを名前に含む（大文字・小文字を区別しない）ものだけを残す。
pub fn rows(snapshot: &Snapshot, kind: RefKind, filter: &str) -> Vec<BranchRow> {
    let current = snapshot.head().branch();
    let terms = terms(filter);
    let mut refs: Vec<(usize, &Ref, bool)> = snapshot
        .refs()
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind() == kind && matches(r, &terms))
        .map(|(ix, r)| {
            let is_current = kind == RefKind::LocalBranch && current == Some(r.name());
            (ix, r, is_current)
        })
        .collect();
    refs.sort_by_key(|(_, r, current)| (!current, Reverse(r.timestamp()), r.name()));

    let detached = snapshot
        .head()
        .oid()
        .filter(|_| kind == RefKind::LocalBranch && current.is_none() && terms.is_empty())
        .map(|oid| BranchRow::Detached {
            oid: oid.to_owned(),
        });
    detached
        .into_iter()
        .chain(
            refs.into_iter()
                .map(|(ix, _, current)| BranchRow::Ref { ix, current }),
        )
        .collect()
}

/// `filter` に合う `kind` のブランチかタグの数。
pub fn count(snapshot: &Snapshot, kind: RefKind, filter: &str) -> usize {
    let terms = terms(filter);
    snapshot
        .refs()
        .iter()
        .filter(|r| r.kind() == kind && matches(r, &terms))
        .count()
}

fn terms(filter: &str) -> Vec<String> {
    filter.split_whitespace().map(str::to_lowercase).collect()
}

fn matches(r: &Ref, terms: &[String]) -> bool {
    let name = r.name().to_lowercase();
    terms.iter().all(|term| name.contains(term))
}

/// 名前を、最後の `/` までと残りに分ける（`feature/a` なら `feature/` と `a`）。
pub fn split_name(name: &str) -> (&str, &str) {
    name.split_at(name.rfind('/').map_or(0, |ix| ix + 1))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use super::{BranchRow, count, rows, split_name};
    use crate::git::test_repo::{git, init};
    use crate::git::{RefKind, Repository, Snapshot};

    /// 作者と日時を指定して、空のコミットを作る。
    fn commit_at(dir: &Path, author: &str, timestamp: i64, message: &str) {
        let date = format!("{timestamp} +0000");
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["commit", "-q", "--allow-empty", "-m", message])
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_DATE", &date)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("run git");
        assert!(status.success());
    }

    /// 現在の `main` より新しいブランチがあり、同じ時刻のブランチが 2 つあるリポジトリ。
    fn repo() -> tempfile::TempDir {
        let dir = init();
        let path = dir.path();
        // `init` の最初のコミットより後の日時にする。
        let base = 4_000_000_000;
        for (branch, offset) in [
            ("Feature/Login-Page", 30),
            ("zeta", 20),
            ("alpha", 20),
            ("old/login", 10),
        ] {
            git(path, &["switch", "-q", "-c", branch, "main"]);
            commit_at(path, "Tester", base + offset, branch);
        }
        git(path, &["switch", "-q", "main"]);
        git(path, &["tag", "v1"]);
        git(path, &["update-ref", "refs/remotes/origin/main", "main"]);
        dir
    }

    fn snapshot(dir: &Path) -> Snapshot {
        Repository::discover(dir).unwrap().snapshot(50).unwrap()
    }

    /// 行の名前。現在のブランチには `*` を付ける。
    fn names(snapshot: &Snapshot, kind: RefKind, filter: &str) -> Vec<String> {
        rows(snapshot, kind, filter)
            .into_iter()
            .map(|row| match row {
                BranchRow::Detached { .. } => "(detached)".to_owned(),
                BranchRow::Ref { ix, current } => {
                    let mark = if current { "*" } else { "" };
                    format!("{mark}{}", snapshot.refs()[ix].name())
                }
            })
            .collect()
    }

    #[test]
    fn rows_put_the_current_branch_first_then_the_newest_and_break_ties_by_name() {
        let snapshot = snapshot(repo().path());

        assert_eq!(
            names(&snapshot, RefKind::LocalBranch, ""),
            ["*main", "Feature/Login-Page", "alpha", "zeta", "old/login"]
        );
        assert_eq!(names(&snapshot, RefKind::RemoteBranch, ""), ["origin/main"]);
        assert_eq!(names(&snapshot, RefKind::Tag, ""), ["v1"]);
    }

    #[test]
    fn rows_keep_only_names_with_every_word_ignoring_case() {
        let snapshot = snapshot(repo().path());
        let filtered = |filter| names(&snapshot, RefKind::LocalBranch, filter);

        assert_eq!(filtered("LOGIN"), ["Feature/Login-Page", "old/login"]);
        assert_eq!(filtered("  page   feature "), ["Feature/Login-Page"]);
        assert_eq!(filtered("login missing"), [] as [String; 0]);
        assert_eq!(filtered("   ").len(), 5);
    }

    #[test]
    fn rows_put_the_detached_commit_first_unless_searching() {
        let dir = repo();
        git(dir.path(), &["switch", "-q", "--detach", "zeta"]);
        let oid = git(dir.path(), &["rev-parse", "HEAD"]).trim().to_owned();
        let snapshot = snapshot(dir.path());

        let all = rows(&snapshot, RefKind::LocalBranch, "");

        assert_eq!(all[0], BranchRow::Detached { oid });
        assert_eq!(all.len(), 6);
        assert!(!names(&snapshot, RefKind::LocalBranch, "").contains(&"*main".to_owned()));
        assert_eq!(names(&snapshot, RefKind::LocalBranch, "zeta"), ["zeta"]);
        assert_eq!(names(&snapshot, RefKind::Tag, ""), ["v1"]);
    }

    #[test]
    fn count_counts_the_matching_refs_of_one_kind() {
        let snapshot = snapshot(repo().path());

        assert_eq!(count(&snapshot, RefKind::LocalBranch, ""), 5);
        assert_eq!(count(&snapshot, RefKind::LocalBranch, "Login"), 2);
        assert_eq!(count(&snapshot, RefKind::RemoteBranch, "main origin"), 1);
        assert_eq!(count(&snapshot, RefKind::Tag, "main"), 0);
    }

    #[test]
    fn split_name_splits_after_the_last_slash() {
        assert_eq!(split_name("main"), ("", "main"));
        assert_eq!(split_name("feature/a"), ("feature/", "a"));
        assert_eq!(split_name("origin/feature/a"), ("origin/feature/", "a"));
    }
}

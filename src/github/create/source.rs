//! プルリクエストの元にするブランチが、GitHub のどこにあり、プッシュが要るか。

use crate::git::{GithubRemote, Operation, Ref, RefKind, Snapshot};
use crate::github::RepositoryId;

/// プルリクエストの元にするブランチ。
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// ブランチのある（プッシュすればできる）リポジトリ。先のリポジトリのフォークのこともある。
    pub repository: RepositoryId,
    /// GitHub でのブランチの名前。
    pub branch: String,
    /// 含めるコミットの先頭。
    pub oid: String,
    pub push: Push,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Push {
    /// GitHub にある。
    Done,
    /// プッシュが要る。`ahead` は、GitHub にあるブランチより進んでいる数。まだないなら `None`。
    Needed {
        operation: Operation,
        ahead: Option<usize>,
    },
    /// GitHub のブランチにも、手元にないコミットがある。そのままではプッシュできない。
    Diverged,
}

/// 元にできない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// 手元にブランチがない。
    NoBranch,
    /// GitHub のリモートがない。
    NoRemote,
    /// 先と同じブランチ。
    SameAsBase,
}

/// GitHub のブランチ。
#[derive(Clone, Copy)]
pub struct Place<'a> {
    pub repository: &'a RepositoryId,
    pub branch: &'a str,
}

/// 手元のブランチ `name` から `base` へのプルリクエストの元。
///
/// `git switch -c feature origin/main` で作ったブランチは `origin/main` を上流にするので、先のブランチを
/// 上流にしていても、そこにはプッシュしない。プッシュは、いつも手元と同じ名前のブランチに送る。
pub fn find(snapshot: &Snapshot, name: &str, base: Place) -> Result<Source, Problem> {
    let branch = snapshot.local_branch(name).ok_or(Problem::NoBranch)?;
    let is_base = |repository: &RepositoryId, branch: &str| {
        repository.is_same(base.repository) && branch == base.branch
    };
    let upstream = branch
        .upstream()
        .and_then(|upstream| on_github(snapshot, upstream));
    if let Some((remote, upstream)) = upstream
        && let Some(repository) = RepositoryId::parse(remote.repository())
        && !is_base(&repository, upstream)
        && let Some(published) = remote_branch(snapshot, remote.name(), upstream)
        && (upstream == name || published.oid() == branch.oid())
    {
        let push = match (branch.ahead(), branch.behind()) {
            (0, _) => Push::Done,
            (ahead, 0) => Push::Needed {
                operation: push(name, remote, false),
                ahead: Some(ahead),
            },
            _ => Push::Diverged,
        };
        let oid = if push == Push::Done {
            // 遅れているだけなら、GitHub にある方が含まれる。
            published.oid()
        } else {
            branch.oid()
        };
        return Ok(Source {
            repository,
            branch: upstream.to_owned(),
            oid: oid.to_owned(),
            push,
        });
    }
    let remote = upstream
        .filter(|(_, upstream)| *upstream == name)
        .map(|(remote, _)| remote)
        .or_else(|| default_remote(snapshot))
        .ok_or(Problem::NoRemote)?;
    let repository = RepositoryId::parse(remote.repository()).ok_or(Problem::NoRemote)?;
    if is_base(&repository, name) {
        return Err(Problem::SameAsBase);
    }
    let published = remote_branch(snapshot, remote.name(), name)
        .is_some_and(|published| published.oid() == branch.oid());
    Ok(Source {
        repository,
        branch: name.to_owned(),
        oid: branch.oid().to_owned(),
        push: if published {
            Push::Done
        } else {
            Push::Needed {
                operation: push(name, remote, true),
                ahead: None,
            }
        },
    })
}

fn push(branch: &str, remote: &GithubRemote, set_upstream: bool) -> Operation {
    Operation::Push {
        branch: branch.to_owned(),
        remote: remote.name().to_owned(),
        set_upstream,
    }
}

/// 手元で追っている、リモート `remote` のブランチ `name`。
pub fn remote_branch<'a>(snapshot: &'a Snapshot, remote: &str, name: &str) -> Option<&'a Ref> {
    remote_branches(snapshot, remote).find_map(|(found, r)| (found == name).then_some(r))
}

/// 手元で追っている、リモート `remote` のブランチと、そこでの名前。
pub fn remote_branches<'a>(
    snapshot: &'a Snapshot,
    remote: &str,
) -> impl Iterator<Item = (&'a str, &'a Ref)> {
    snapshot.refs().iter().filter_map(move |r| {
        let name = r.name().strip_prefix(remote)?.strip_prefix('/')?;
        (r.kind() == RefKind::RemoteBranch).then_some((name, r))
    })
}

/// リモートブランチ `name` の、GitHub のリモートとそこでの名前。
fn on_github<'a>(snapshot: &'a Snapshot, name: &'a str) -> Option<(&'a GithubRemote, &'a str)> {
    snapshot.github_remotes().iter().find_map(|remote| {
        let branch = name.strip_prefix(remote.name())?.strip_prefix('/')?;
        Some((remote, branch))
    })
}

/// 上流のないブランチをプッシュする、GitHub のリモート。
fn default_remote(snapshot: &Snapshot) -> Option<&GithubRemote> {
    let remotes = snapshot.github_remotes();
    remotes
        .iter()
        .find(|remote| Some(remote.name()) == snapshot.default_remote())
        .or_else(|| remotes.first())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Place, Problem, Push, Source, find};
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{Operation, Repository};
    use crate::github::RepositoryId;

    /// `origin`（自分のもの）を持ち、`main` をプッシュしてあることにしたリポジトリ。
    fn cloned() -> tempfile::TempDir {
        let dir = init();
        remote(dir.path(), "origin", "me/repo");
        published(dir.path(), "origin", "main");
        git(
            dir.path(),
            &["branch", "-q", "--set-upstream-to=origin/main"],
        );
        dir
    }

    fn remote(dir: &Path, name: &str, repository: &str) {
        let url = format!("https://github.com/{repository}.git");
        git(dir, &["remote", "add", name, &url]);
    }

    /// 今のコミットが、リモートのブランチ `branch` にあることにする。
    fn published(dir: &Path, remote: &str, branch: &str) {
        let name = format!("refs/remotes/{remote}/{branch}");
        git(dir, &["update-ref", &name, "HEAD"]);
    }

    fn source(dir: &Path, branch: &str, base: &str) -> Result<Source, Problem> {
        let snapshot = Repository::discover(dir).unwrap().snapshot(10).unwrap();
        let repository = RepositoryId::parse(base).unwrap();
        find(
            &snapshot,
            branch,
            Place {
                repository: &repository,
                branch: "main",
            },
        )
    }

    fn needed(remote: &str, set_upstream: bool, ahead: Option<usize>) -> Push {
        Push::Needed {
            operation: Operation::Push {
                branch: "feature".into(),
                remote: remote.into(),
                set_upstream,
            },
            ahead,
        }
    }

    #[test]
    fn a_branch_made_from_the_base_is_pushed_under_its_own_name() {
        let dir = cloned();
        git(
            dir.path(),
            &["switch", "-q", "-c", "feature", "--track", "origin/main"],
        );
        commit(dir.path(), "a.txt", "Add a");

        let source = source(dir.path(), "feature", "me/repo").unwrap();

        assert_eq!(source.branch, "feature");
        assert_eq!(source.push, needed("origin", true, None));
    }

    #[test]
    fn a_pushed_branch_needs_a_push_only_while_it_is_ahead() {
        let dir = cloned();
        git(dir.path(), &["switch", "-q", "-c", "feature"]);
        commit(dir.path(), "a.txt", "Add a");
        published(dir.path(), "origin", "feature");
        // `-u` を付けずにプッシュしたもの。
        let push = || source(dir.path(), "feature", "me/repo").unwrap().push;
        assert_eq!(push(), Push::Done);

        git(
            dir.path(),
            &["branch", "-q", "--set-upstream-to=origin/feature"],
        );
        assert_eq!(push(), Push::Done);

        commit(dir.path(), "a.txt", "Change a");
        assert_eq!(push(), needed("origin", false, Some(1)));

        git(dir.path(), &["reset", "-q", "--hard", "HEAD~2"]);
        commit(dir.path(), "b.txt", "Instead");
        assert_eq!(push(), Push::Diverged);

        // 遅れているだけなら、GitHub にあるものが含まれる。
        git(dir.path(), &["reset", "-q", "--hard", "main"]);
        let behind = source(dir.path(), "feature", "me/repo").unwrap();
        assert_eq!(behind.push, Push::Done);
        assert_eq!(
            behind.oid,
            git(dir.path(), &["rev-parse", "origin/feature"]).trim()
        );
    }

    #[test]
    fn an_upstream_with_another_name_is_used_only_when_nothing_is_left_to_push() {
        let dir = cloned();
        git(dir.path(), &["switch", "-q", "-c", "feature"]);
        commit(dir.path(), "a.txt", "Add a");
        published(dir.path(), "origin", "topic");
        git(
            dir.path(),
            &["branch", "-q", "--set-upstream-to=origin/topic"],
        );
        let same = source(dir.path(), "feature", "me/repo").unwrap();
        assert_eq!((same.branch.as_str(), same.push), ("topic", Push::Done));

        commit(dir.path(), "a.txt", "Change a");
        let ahead = source(dir.path(), "feature", "me/repo").unwrap();
        assert_eq!(ahead.branch, "feature");
        assert_eq!(ahead.push, needed("origin", true, None));
    }

    #[test]
    fn a_fork_is_pushed_to_even_when_the_branch_follows_the_original() {
        let dir = cloned();
        remote(dir.path(), "upstream", "them/repo");
        published(dir.path(), "upstream", "main");
        git(
            dir.path(),
            &["switch", "-q", "-c", "feature", "--track", "upstream/main"],
        );

        let source = source(dir.path(), "feature", "Them/Repo").unwrap();

        assert_eq!(source.repository, RepositoryId::parse("me/repo").unwrap());
        assert_eq!(source.push, needed("origin", true, None));
    }

    #[test]
    fn the_base_itself_and_repositories_outside_github_are_refused() {
        let dir = cloned();
        assert_eq!(
            source(dir.path(), "main", "me/repo"),
            Err(Problem::SameAsBase)
        );
        assert_eq!(
            source(dir.path(), "gone", "me/repo"),
            Err(Problem::NoBranch)
        );
        // フォークの `main` からは作れる。
        assert_eq!(
            source(dir.path(), "main", "them/repo").unwrap().push,
            Push::Done
        );

        let elsewhere = init();
        assert_eq!(
            source(elsewhere.path(), "main", "me/repo"),
            Err(Problem::NoRemote)
        );
    }
}

//! GitHub のリモートと、そのページの URL。

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use super::{Ref, RefKind, Snapshot};

/// ブランチの名前のうち、URL のパスにそのまま書けない文字。階層の `/` は残す。
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'/');

/// GitHub にあるリモート。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubRemote {
    name: String,
    /// `所有者/リポジトリ`。リモートの URL にある認証情報は持たない。
    repository: String,
}

impl GithubRemote {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `所有者/リポジトリ`。
    pub fn repository(&self) -> &str {
        &self.repository
    }
}

/// `git remote -v` の出力を、リモートの名前と、そのうち GitHub にあるものに分ける。
///
/// URL は、`insteadOf` で書き換えた後のもの。取り込む側の、最初の URL を使う。
pub(super) fn parse_remotes(output: &str) -> (Vec<String>, Vec<GithubRemote>) {
    let mut names: Vec<String> = Vec::new();
    let mut github = Vec::new();
    for line in output.lines() {
        // URL のないリモートは、名前だけが出る。
        let (name, url) = line.split_once('\t').unwrap_or((line, ""));
        // 続く行は、同じリモートの送る側の URL。
        if names.last().is_some_and(|last| last == name) {
            continue;
        }
        names.push(name.to_owned());
        // 部分クローンでは、`(fetch)` の後に絞り込みの条件も付く。
        let url = url.split_once(" (fetch)").map_or("", |(url, _)| url);
        if let Some(repository) = repository(url) {
            github.push(GithubRemote {
                name: name.to_owned(),
                repository,
            });
        }
    }
    (names, github)
}

/// `url` が github.com のリポジトリなら、その `所有者/リポジトリ`。
fn repository(url: &str) -> Option<String> {
    let (authority, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if !["https", "http", "ssh", "git"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known))
        {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let host_and_port = authority.rsplit('@').next()?;
        (host_and_port.split(':').next()?, path)
    } else {
        // `git@github.com:所有者/リポジトリ` の形。`:` の前に `/` があれば、ローカルのパス。
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') {
            return None;
        }
        (authority.rsplit('@').next()?, path)
    };
    // `ssh.github.com` は、443 番のポートで SSH を使うときの github.com。
    if !["github.com", "www.github.com", "ssh.github.com"]
        .iter()
        .any(|host| authority.eq_ignore_ascii_case(host))
    {
        return None;
    }
    let path = path.trim_matches('/');
    let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    // GitHub の名前に使える文字だけを通す。ほかの文字があれば、リポジトリの URL ではない。
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (valid(owner) && valid(name)).then(|| format!("{owner}/{name}"))
}

impl Snapshot {
    /// GitHub にあるリモート。
    pub fn github_remotes(&self) -> &[GithubRemote] {
        &self.github_remotes
    }

    /// GitHub のコミット `oid` のページ。GitHub のリモートがなければ `None`。
    ///
    /// リモートは、今のブランチの上流・`origin`・最初のものの順に選ぶ。
    pub fn github_commit_url(&self, oid: &str) -> Option<String> {
        let repository = self
            .head
            .branch()
            .and_then(|name| self.local_branch(name))
            .and_then(|branch| self.github_branch(branch.upstream()?))
            .map(|(repository, _)| repository)
            .or_else(|| self.default_github_repository())?;
        Some(format!("https://github.com/{repository}/commit/{oid}"))
    }

    /// GitHub のブランチ `branch` のページ。タグと、GitHub にないブランチは `None`。
    ///
    /// ローカルブランチは、上流が GitHub にあればそのブランチ、なければ `origin` か最初の
    /// GitHub のリモートにある、同じ名前のブランチとみなす。
    pub fn github_branch_url(&self, branch: &Ref) -> Option<String> {
        let (repository, name) = match branch.kind() {
            RefKind::LocalBranch => branch
                .upstream()
                .and_then(|upstream| self.github_branch(upstream))
                .or_else(|| Some((self.default_github_repository()?, branch.name())))?,
            RefKind::RemoteBranch => self.github_branch(branch.name())?,
            RefKind::Tag => return None,
        };
        let name = utf8_percent_encode(name, ESCAPED);
        Some(format!("https://github.com/{repository}/tree/{name}"))
    }

    /// リモートブランチ `name`（`origin/a/b` など）の、GitHub のリポジトリとそこでの名前。
    fn github_branch<'a>(&self, name: &'a str) -> Option<(&str, &'a str)> {
        self.github_remotes.iter().find_map(|remote| {
            let branch = name.strip_prefix(&remote.name)?.strip_prefix('/')?;
            Some((remote.repository.as_str(), branch))
        })
    }

    fn default_github_repository(&self) -> Option<&str> {
        self.github_remotes
            .iter()
            .find(|remote| remote.name == "origin")
            .or_else(|| self.github_remotes.first())
            .map(|remote| remote.repository.as_str())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{parse_remotes, repository};
    use crate::git::test_repo::{git, init};
    use crate::git::{RefKind, Repository, Snapshot};

    #[test]
    fn reads_the_repository_from_every_form_of_url() {
        for url in [
            "https://github.com/owner/repo.git",
            "https://github.com/owner/repo",
            "https://github.com/owner/repo/",
            "http://www.github.com/owner/repo",
            "https://GitHub.com/owner/repo.git",
            "https://token@github.com/owner/repo.git",
            "https://user:p%40ss@github.com:443/owner/repo.git",
            "git@github.com:owner/repo.git",
            "git@github.com:/owner/repo.git",
            "github.com:owner/repo",
            "ssh://git@github.com/owner/repo.git",
            "ssh://git@github.com:22/owner/repo.git",
            "ssh://git@ssh.github.com:443/owner/repo.git",
            "git://github.com/owner/repo.git",
        ] {
            assert_eq!(repository(url).as_deref(), Some("owner/repo"), "{url}");
        }
        assert_eq!(
            repository("git@github.com:my-org/site.github.io.git").as_deref(),
            Some("my-org/site.github.io")
        );
    }

    #[test]
    fn other_hosts_and_paths_are_not_github() {
        for url in [
            "",
            "https://gitlab.com/owner/repo.git",
            "https://github.com.example.com/owner/repo.git",
            "https://github.com@example.com/owner/repo.git",
            "https://github.example.com/owner/repo.git",
            "git@gitlab.com:github.com/repo.git",
            "/srv/github.com:owner/repo.git",
            "../github.com/owner/repo",
            "file:///github.com/owner/repo",
            "https://github.com/owner",
            "https://github.com/owner/.git",
            "https://github.com/owner/repo/extra",
            "https://github.com/../repo",
            "https://github.com/owner/repo?token=secret",
        ] {
            assert_eq!(repository(url), None, "{url}");
        }
    }

    #[test]
    fn remotes_are_listed_once_with_the_url_to_fetch_from() {
        let (names, github) = parse_remotes(
            "both\tgit@github.com:a/fetch.git (fetch) [blob:none]\n\
             both\tgit@github.com:a/push.git (push)\n\
             elsewhere\thttps://gitlab.com/a/b.git (fetch)\n\
             elsewhere\tgit@github.com:a/mirror.git (push)\n\
             nowhere\n",
        );
        assert_eq!(names, ["both", "elsewhere", "nowhere"]);
        assert_eq!(github.len(), 1);
        assert_eq!(github[0].name, "both");
        assert_eq!(github[0].repository, "a/fetch");
    }

    fn snapshot(dir: &Path) -> Snapshot {
        Repository::discover(dir).unwrap().snapshot(10).unwrap()
    }

    fn add_remote(dir: &Path, name: &str, url: &str) {
        git(dir, &["remote", "add", name, url]);
    }

    /// リモートブランチ `name` を作り、`local` の上流にする。
    fn track(dir: &Path, name: &str, local: &str) {
        git(
            dir,
            &["update-ref", &format!("refs/remotes/{name}"), "HEAD"],
        );
        let upstream = format!("--set-upstream-to={name}");
        git(dir, &["branch", "-q", &upstream, local]);
    }

    fn branch_url(snapshot: &Snapshot, kind: RefKind, name: &str) -> Option<String> {
        let branch = snapshot
            .refs()
            .iter()
            .find(|r| r.kind() == kind && r.name() == name)
            .unwrap();
        snapshot.github_branch_url(branch)
    }

    #[test]
    fn the_upstream_wins_then_origin_then_the_first() {
        let dir = init();
        let dir = dir.path();
        assert_eq!(snapshot(dir).github_commit_url("abc"), None);
        add_remote(dir, "backup", "https://gitlab.com/x/repo.git");
        assert_eq!(snapshot(dir).github_commit_url("abc"), None);

        let main = |repository: &str| {
            let snapshot = snapshot(dir);
            assert_eq!(
                snapshot.github_commit_url("abc"),
                Some(format!("https://github.com/{repository}/commit/abc"))
            );
            branch_url(&snapshot, RefKind::LocalBranch, "main").unwrap()
        };
        add_remote(dir, "fork", "git@github.com:me/repo.git");
        add_remote(dir, "zoo", "git@github.com:zoo/repo.git");
        assert_eq!(main("me/repo"), "https://github.com/me/repo/tree/main");
        add_remote(dir, "origin", "https://secret@github.com/team/repo.git");
        assert_eq!(main("team/repo"), "https://github.com/team/repo/tree/main");
        // 上流が GitHub になければ、選ぶ順は変わらない。
        track(dir, "backup/main", "main");
        assert_eq!(main("team/repo"), "https://github.com/team/repo/tree/main");
        // 上流では、名前が違うことがある。
        track(dir, "zoo/release/1", "main");
        assert_eq!(
            main("zoo/repo"),
            "https://github.com/zoo/repo/tree/release/1"
        );
    }

    #[test]
    fn a_remote_branch_opens_only_on_its_own_remote() {
        let dir = init();
        let dir = dir.path();
        add_remote(dir, "origin", "git@github.com:a/b.git");
        add_remote(dir, "other", "git@gitlab.com:a/b.git");
        for name in ["origin/feature/#1+50%", "other/main"] {
            git(
                dir,
                &["update-ref", &format!("refs/remotes/{name}"), "HEAD"],
            );
        }
        git(dir, &["tag", "v1"]);
        let snapshot = snapshot(dir);
        assert_eq!(
            branch_url(&snapshot, RefKind::RemoteBranch, "origin/feature/#1+50%").as_deref(),
            Some("https://github.com/a/b/tree/feature/%231%2B50%25")
        );
        assert_eq!(
            branch_url(&snapshot, RefKind::RemoteBranch, "other/main"),
            None
        );
        assert_eq!(branch_url(&snapshot, RefKind::Tag, "v1"), None);
    }

    #[test]
    fn the_url_rewritten_by_instead_of_is_used() {
        let dir = init();
        let dir = dir.path();
        git(dir, &["config", "url.git@github.com:.insteadOf", "gh:"]);
        add_remote(dir, "origin", "gh:owner/repo");
        assert_eq!(
            snapshot(dir).github_commit_url("abc").as_deref(),
            Some("https://github.com/owner/repo/commit/abc")
        );
    }
}

//! プロジェクトの GitHub の状態。どのリポジトリを見るかを決め、変わったことを各画面に伝える。

use std::path::PathBuf;

use gpui_kit::{App, Context, Entity, EventEmitter, Subscription};

use super::saved::{GithubStore, SavedGithub};
use super::{ItemId, ItemKind, RepositoryId};
use crate::git::GithubRemote;
use crate::git_log::change_list::ChangeListEvent;
use crate::git_state::GitState;
use crate::notifications::Notice;
use crate::trust::{Trust, TrustStore};

#[derive(Clone)]
pub enum GithubEvent {
    /// 対象のリポジトリが変わった。
    RepositoryChanged,
    /// 詳細を開く。
    Open(ItemId),
    /// プルリクエストの変更を開く。
    OpenChanges(ItemId),
    /// 作成の画面を開く。
    Create(ItemKind),
    /// 作成の画面から作った。その画面を閉じ、詳細を開く。
    Created(ItemId),
    /// 作成の画面の、手元の変更を開く。
    LocalChange(ChangeListEvent),
    /// アプリから変えたか、作った。見せている画面は読み直す。
    Changed(ItemId),
    /// 利用者への知らせ。
    Notice(Notice),
}

pub struct Github {
    root: PathBuf,
    git: Entity<GitState>,
    /// 作ったときのプロジェクトの信頼。
    trust: Trust,
    /// 利用者が選んだリモート。
    chosen: Option<String>,
    /// 最後に知らせた対象。
    repository: Option<RepositoryId>,
    _git_changes: Subscription,
}

impl EventEmitter<GithubEvent> for Github {}

impl Github {
    pub fn new(root: PathBuf, git: Entity<GitState>, cx: &mut Context<Self>) -> Self {
        let chosen = GithubStore::get(&root, cx).and_then(|saved| saved.remote.clone());
        let git_changes = cx.observe(&git, |this, _, cx| this.follow_remotes(cx));
        let mut this = Self {
            trust: TrustStore::current(&root, cx),
            root,
            git,
            chosen,
            repository: None,
            _git_changes: git_changes,
        };
        this.follow_remotes(cx);
        this
    }

    /// 対象のリポジトリ。GitHub のリモートがないか、まだ読んでいなければ `None`。
    pub fn repository(&self) -> Option<&RepositoryId> {
        self.repository.as_ref()
    }

    /// 通信に渡す、プロジェクトの信頼。
    pub fn trust(&self) -> &Trust {
        &self.trust
    }

    pub fn git(&self) -> &Entity<GitState> {
        &self.git
    }

    pub fn remotes<'a>(&self, cx: &'a App) -> &'a [GithubRemote] {
        self.git.read(cx).loaded().snapshot().github_remotes()
    }

    /// 対象のリモート。
    pub fn remote<'a>(&self, cx: &'a App) -> Option<&'a GithubRemote> {
        target(self.remotes(cx), self.chosen.as_deref())
    }

    /// 対象のリモートを選び、プロジェクトごとに覚える。
    pub fn choose_remote(&mut self, name: String, cx: &mut Context<Self>) {
        self.chosen = Some(name);
        let saved = SavedGithub {
            remote: self.chosen.clone(),
        };
        GithubStore::record(self.root.clone(), saved, cx);
        self.follow_remotes(cx);
        cx.notify();
    }

    fn follow_remotes(&mut self, cx: &mut Context<Self>) {
        let repository = self
            .remote(cx)
            .and_then(|remote| RepositoryId::parse(remote.repository()));
        if repository != self.repository {
            self.repository = repository;
            cx.emit(GithubEvent::RepositoryChanged);
            cx.notify();
        }
    }
}

/// 選んだリモート、`upstream`（フォークの元）、`origin`、最初のものの順に決める。
fn target<'a>(remotes: &'a [GithubRemote], chosen: Option<&str>) -> Option<&'a GithubRemote> {
    [chosen, Some("upstream"), Some("origin")]
        .into_iter()
        .flatten()
        .find_map(|name| remotes.iter().find(|remote| remote.name() == name))
        .or_else(|| remotes.first())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{Github, GithubStore};
    use crate::git::Repository;
    use crate::git::test_repo::{git, init};
    use crate::git_state::GitState;
    use crate::trust::TrustStore;

    fn open(cx: &mut TestAppContext, root: &Path) -> gpui_kit::Entity<Github> {
        let repository = Repository::discover(root).unwrap();
        let github = cx.update(|cx| {
            TrustStore::init_trusting(root, cx);
            let state = cx.new(|cx| GitState::new(repository, cx));
            cx.new(|cx| Github::new(root.to_path_buf(), state, cx))
        });
        cx.run_until_parked();
        github
    }

    fn target(cx: &mut TestAppContext, github: &gpui_kit::Entity<Github>) -> Option<String> {
        github.read_with(cx, |github, _| {
            let repository = github.repository()?;
            Some(format!("{}/{}", repository.owner, repository.name))
        })
    }

    #[gpui_kit::test]
    fn the_source_of_a_fork_is_shown_until_another_remote_is_chosen(cx: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        let project = init();
        let root = project.path().to_path_buf();
        git(
            &root,
            &["remote", "add", "origin", "git@github.com:me/repo.git"],
        );
        git(
            &root,
            &[
                "remote",
                "add",
                "upstream",
                "https://github.com/them/repo.git",
            ],
        );
        cx.update(|cx| GithubStore::init_with_file(Some(data.path().join("github")), cx));

        let github = open(cx, &root);
        assert_eq!(target(cx, &github).as_deref(), Some("them/repo"));

        github.update(cx, |github, cx| github.choose_remote("origin".into(), cx));
        assert_eq!(target(cx, &github).as_deref(), Some("me/repo"));

        // 開き直しても、選んだものを使う。
        let github = open(cx, &root);
        assert_eq!(target(cx, &github).as_deref(), Some("me/repo"));
    }

    #[gpui_kit::test]
    fn without_a_github_remote_there_is_no_repository(cx: &mut TestAppContext) {
        cx.update(|cx| GithubStore::init_with_file(None, cx));
        let dir = init();
        git(
            dir.path(),
            &["remote", "add", "origin", "https://gitlab.com/me/repo.git"],
        );

        let github = open(cx, dir.path());

        assert_eq!(target(cx, &github), None);
    }
}

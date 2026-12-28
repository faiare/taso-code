//! GitHub の issue とプルリクエストのツールウィンドウと、そこから開くタブ。

use std::path::PathBuf;

use gpui_kit::{AppContext as _, Context, Entity, Subscription, Window};

use super::tool_window::ToolWindow;
use super::{GitIntegration, Workbench};
use crate::git_state::GitState;
use crate::github::{Github, GithubEvent, ItemKind, ItemList, PageKey};

/// プロジェクトの GitHub の状態と、一覧。一覧は、初めて見せるときに作る。
pub(super) struct GithubTools {
    state: Entity<Github>,
    pulls: Option<Entity<ItemList>>,
    issues: Option<Entity<ItemList>>,
    _events: Subscription,
}

/// `tool` が一覧を出すツールウィンドウなら、出すもの。
pub(super) fn kind_of(tool: ToolWindow) -> Option<ItemKind> {
    match tool {
        ToolWindow::PullRequests => Some(ItemKind::PullRequest),
        ToolWindow::Issues => Some(ItemKind::Issue),
        _ => None,
    }
}

impl GithubTools {
    pub(super) fn new(
        root: PathBuf,
        git: &Entity<GitState>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let state = cx.new(|cx| Github::new(root, git.clone(), cx));
        let events = cx.subscribe_in(&state, window, Workbench::github_event);
        // 信頼を取り消して画面を片付けた後も、送っている途中だったものの結果を知らせる。
        cx.subscribe_in(
            &state,
            window,
            |this, _, event: &GithubEvent, window, cx| {
                if let GithubEvent::Notice(notice) = event {
                    this.show_notice(notice.clone(), window, cx);
                }
            },
        )
        .detach();
        Self {
            state,
            pulls: None,
            issues: None,
            _events: events,
        }
    }

    pub(super) fn list(&self, tool: ToolWindow) -> Option<&Entity<ItemList>> {
        match kind_of(tool)? {
            ItemKind::PullRequest => self.pulls.as_ref(),
            ItemKind::Issue => self.issues.as_ref(),
        }
    }
}

impl Workbench {
    /// プロジェクトの GitHub の状態。
    #[cfg(test)]
    pub fn github(&self) -> Option<&Entity<Github>> {
        match &self.git {
            GitIntegration::Repository { github, .. } => Some(&github.state),
            _ => None,
        }
    }

    /// 開いている一覧を作り、見えているかを伝える。描く前に呼ぶので、どう開いても（復元でも）届く。
    pub(super) fn prepare_github(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let GitIntegration::Repository { github, .. } = &mut self.git else {
            return;
        };
        for (tool, kind, list) in [
            (
                ToolWindow::PullRequests,
                ItemKind::PullRequest,
                &mut github.pulls,
            ),
            (ToolWindow::Issues, ItemKind::Issue, &mut github.issues),
        ] {
            let visible = self.layout.is_open(tool);
            if visible && list.is_none() {
                let state = github.state.clone();
                *list = Some(cx.new(|cx| ItemList::new(kind, state, window, cx)));
            }
            if let Some(list) = list
                && list.read(cx).is_visible() != visible
            {
                list.update(cx, |list, cx| list.set_visible(visible, cx));
            }
        }
    }

    fn github_event(
        &mut self,
        github: &Entity<Github>,
        event: &GithubEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = match event {
            GithubEvent::Open(id) => PageKey::Detail(id.clone()),
            GithubEvent::OpenChanges(id) => PageKey::Changes(id.clone()),
            GithubEvent::Create(kind) => {
                let Some(repository) = github.read(cx).repository().cloned() else {
                    return;
                };
                PageKey::Create(repository, *kind)
            }
            GithubEvent::Created(id) => {
                let form = PageKey::Create(id.repository.clone(), id.kind);
                self.editor.update(cx, |editor, cx| {
                    editor.close_github_page(&form, window, cx);
                });
                PageKey::Detail(id.clone())
            }
            GithubEvent::LocalChange(event) => {
                self.open_change(event, window, cx);
                return;
            }
            GithubEvent::RepositoryChanged | GithubEvent::Changed(_) | GithubEvent::Notice(_) => {
                return;
            }
        };
        self.editor.update(cx, |editor, cx| {
            editor.open_github(&key, github, window, cx);
        });
    }
}

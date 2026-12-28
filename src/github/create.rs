//! issue・プルリクエストを作るタブ。

use gpui_kit::component::v_flex;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, Render,
    SharedString, Styled as _, Window,
};

use super::{CONTEXT, Github, ItemKind, RepositoryId};

pub struct CreatePage {
    repository: RepositoryId,
    kind: ItemKind,
    github: Entity<Github>,
    focus_handle: FocusHandle,
}

impl CreatePage {
    pub fn new(
        repository: RepositoryId,
        kind: ItemKind,
        github: Entity<Github>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            repository,
            kind,
            github,
            focus_handle: cx.focus_handle(),
        }
    }

    /// タブに出す名前。
    pub fn title(&self) -> SharedString {
        match self.kind {
            ItemKind::Issue => crate::localization::tr!("issue の作成", "New issue", "이슈 만들기"),
            ItemKind::PullRequest => crate::localization::tr!(
                "プルリクエストの作成",
                "New pull request",
                "풀 리퀘스트 만들기"
            ),
        }
        .into()
    }
}

impl Focusable for CreatePage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CreatePage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
    }
}

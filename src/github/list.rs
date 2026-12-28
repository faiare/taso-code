//! issue・プルリクエストの一覧のツールウィンドウ。

use gpui_kit::component::v_flex;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window,
};

use super::{CONTEXT, Github, ItemKind, guidance};

pub struct ItemList {
    kind: ItemKind,
    github: Entity<Github>,
    /// 見えている間だけ読み込む。
    visible: bool,
    focus_handle: FocusHandle,
    _github_changes: Subscription,
}

impl ItemList {
    pub fn new(
        kind: ItemKind,
        github: Entity<Github>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let github_changes = cx.observe(&github, |_, _, cx| cx.notify());
        Self {
            kind,
            github,
            visible: false,
            focus_handle: cx.focus_handle(),
            _github_changes: github_changes,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// 見えるようになったら読み直す。
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        cx.notify();
    }
}

impl Focusable for ItemList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ItemList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .children(
                self.github
                    .read(cx)
                    .repository()
                    .is_none()
                    .then(|| guidance::no_repository(cx)),
            )
    }
}

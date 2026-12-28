//! issue・プルリクエストの詳細のタブ。

use gpui_kit::component::v_flex;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, Render,
    SharedString, Styled as _, Window,
};

use super::{CONTEXT, Github, ItemId};

pub struct DetailPage {
    id: ItemId,
    github: Entity<Github>,
    focus_handle: FocusHandle,
}

impl DetailPage {
    pub fn new(
        id: ItemId,
        github: Entity<Github>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            id,
            github,
            focus_handle: cx.focus_handle(),
        }
    }

    /// タブに出す名前。
    pub fn title(&self) -> SharedString {
        format!("#{}", self.id.number).into()
    }
}

impl Focusable for DetailPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DetailPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
    }
}

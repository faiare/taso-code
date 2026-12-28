//! プルリクエストの変更のタブ。

use gpui_kit::component::v_flex;
use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, Render,
    SharedString, Styled as _, Window,
};

use super::{CONTEXT, Github, ItemId};

pub struct ChangesPage {
    id: ItemId,
    github: Entity<Github>,
    focus_handle: FocusHandle,
}

impl ChangesPage {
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
        let number = self.id.number;
        crate::localization::tr_format!(
            "#{number} の変更",
            "Changes in #{number}",
            "#{number}의 변경 사항"
        )
        .into()
    }
}

impl Focusable for ChangesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ChangesPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
    }
}

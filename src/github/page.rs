//! エディタのタブに出す、GitHub の画面。

use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, Focusable as _, IntoElement as _, SharedString,
    Window,
};

use super::changes::ChangesPage;
use super::create::CreatePage;
use super::detail::DetailPage;
use super::{Github, ItemId, ItemKind, RepositoryId};

/// 画面を見分けるもの。同じものは 1 つのタブで開く。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageKey {
    Detail(ItemId),
    Changes(ItemId),
    Create(RepositoryId, ItemKind),
}

pub struct Page {
    key: PageKey,
    view: View,
}

enum View {
    Detail(Entity<DetailPage>),
    Changes(Entity<ChangesPage>),
    Create(Entity<CreatePage>),
}

impl Page {
    pub fn new(key: &PageKey, github: &Entity<Github>, window: &mut Window, cx: &mut App) -> Self {
        let github = github.clone();
        let view = match key.clone() {
            PageKey::Detail(id) => {
                View::Detail(cx.new(|cx| DetailPage::new(id, github, window, cx)))
            }
            PageKey::Changes(id) => {
                View::Changes(cx.new(|cx| ChangesPage::new(id, github, window, cx)))
            }
            PageKey::Create(repository, kind) => {
                View::Create(cx.new(|cx| CreatePage::new(repository, kind, github, window, cx)))
            }
        };
        Self {
            key: key.clone(),
            view,
        }
    }

    pub fn key(&self) -> &PageKey {
        &self.key
    }

    pub fn title(&self, cx: &App) -> SharedString {
        match &self.view {
            View::Detail(view) => view.read(cx).title(),
            View::Changes(view) => view.read(cx).title(),
            View::Create(view) => view.read(cx).title(),
        }
    }

    /// 閉じると失う、書きかけの文があるか。
    pub fn has_draft(&self, cx: &App) -> bool {
        match &self.view {
            View::Create(view) => view.read(cx).has_draft(cx),
            View::Detail(view) => view.read(cx).has_draft(cx),
            View::Changes(view) => view.read(cx).has_draft(cx),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        match &self.view {
            View::Detail(view) => view.focus_handle(cx),
            View::Changes(view) => view.focus_handle(cx),
            View::Create(view) => view.focus_handle(cx),
        }
        .focus(window, cx);
    }

    pub fn render(&self) -> AnyElement {
        match &self.view {
            View::Detail(view) => view.clone().into_any_element(),
            View::Changes(view) => view.clone().into_any_element(),
            View::Create(view) => view.clone().into_any_element(),
        }
    }
}

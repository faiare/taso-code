//! issue・プルリクエスト・コメントの本文。GitHub から届いた、信頼しないマークダウンを見せる。

use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::{AppContext as _, Context, Entity, ImageSource, IntoElement, Render, Window};

use super::RepositoryId;

pub struct Body {
    /// `#123` などの参照の起点。
    repository: RepositoryId,
    text: Entity<TextViewState>,
}

impl Body {
    pub fn new(markdown: &str, repository: RepositoryId, cx: &mut Context<Self>) -> Self {
        Self {
            repository,
            text: cx.new(|cx| TextViewState::markdown(markdown, cx)),
        }
    }
}

impl Render for Body {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        TextView::new(&self.text)
            .selectable(true)
            // 見ただけで相手に伝わらないよう、外の画像を取りに行かない。
            .image_source(|_| ImageSource::from(|_: &mut Window, _: &mut gpui_kit::App| None))
    }
}

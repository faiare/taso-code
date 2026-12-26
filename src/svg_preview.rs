//! SVG のプレビュー。エディタの本文（保存前のものも含む）を、画像にして見せる。

use std::path::Path;
use std::time::Duration;

use futures::FutureExt as _;
use gpui_kit::component::input::{EditorState, InputEvent};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, Window, div,
};

use crate::image_file::{ImageError, LoadedImage};
use crate::image_view::ImageView;
use crate::svg_file;

/// これより時間がかかったら、描いている途中だと知らせる。
const PATIENCE: Duration = Duration::from_secs(3);

/// `path` をプレビューできるか。
pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
}

pub struct SvgPreview {
    editor: Entity<EditorState>,
    shown: Shown,
    /// 本文が変わったが、まだ描いていない。見えていない間は描かない。
    stale: bool,
    /// 画像を描いたときの、画面の 1 ピクセルの画素数。
    scale: f32,
    /// 描いている途中。描くのは途中で止められないので、終わるまで次を始めない。
    drawing: Option<Task<()>>,
    focus_handle: FocusHandle,
    _changes: Subscription,
}

enum Shown {
    Nothing,
    /// まだ一度も描けていない理由。
    Problem(ImageError),
    Image(Entity<ImageView>),
}

impl SvgPreview {
    pub fn new(editor: Entity<EditorState>, cx: &mut Context<Self>) -> Self {
        let changes = cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.stale = true;
                cx.notify();
            }
        });
        Self {
            editor,
            shown: Shown::Nothing,
            stale: true,
            scale: 1.,
            drawing: None,
            focus_handle: cx.focus_handle(),
            _changes: changes,
        }
    }

    /// 今の本文を描き始める。描いている間に変わった分は、終わってからまとめて描く。
    fn draw(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        let text = self.editor.read(cx).text().clone();
        if text.len() > svg_file::MAX_BYTES {
            let limit = svg_file::MAX_BYTES;
            self.show(Err(ImageError::SvgTooLarge { limit }), cx);
            return;
        }
        let scale = self.scale;
        self.drawing = Some(cx.spawn(async move |this, cx| {
            let mut drawn = cx.background_spawn(svg_file::render(text, scale)).fuse();
            let mut patience = cx.background_executor().timer(PATIENCE).fuse();
            let result = futures::select_biased! {
                result = drawn => result,
                () = patience => {
                    this.update(cx, |this, cx| this.show(Err(ImageError::Slow), cx)).ok();
                    drawn.await
                }
            };
            this.update(cx, |this, cx| {
                this.drawing = None;
                this.show(result, cx);
            })
            .ok();
        }));
    }

    /// 描いた結果を出す。描けなければ、前の画像を残して理由を添える。
    fn show(&mut self, result: Result<LoadedImage, ImageError>, cx: &mut Context<Self>) {
        match (&self.shown, result) {
            (Shown::Image(view), Ok(loaded)) => view.update(cx, |view, cx| view.show(loaded, cx)),
            (Shown::Image(view), Err(error)) => view.update(cx, |view, cx| view.fail(error, cx)),
            (_, Ok(loaded)) => self.shown = Shown::Image(cx.new(|cx| ImageView::new(loaded, cx))),
            (_, Err(error)) => self.shown = Shown::Problem(error),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn image_view(&self) -> Option<&Entity<ImageView>> {
        match &self.shown {
            Shown::Image(view) => Some(view),
            Shown::Nothing | Shown::Problem(_) => None,
        }
    }
}

impl Focusable for SvgPreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SvgPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 密度の違うディスプレイに移ったら、ぼやけないよう描き直す。
        let scale = window.scale_factor();
        #[allow(clippy::float_cmp)] // 計算した値ではなく、OS の決めた値をそのまま比べる。
        if self.scale != scale {
            self.scale = scale;
            self.stale = true;
        }
        if self.stale && self.drawing.is_none() {
            self.draw(cx);
        }
        let content = v_flex()
            .id("svg-preview")
            .test_support()
            .track_focus(&self.focus_handle)
            .size_full();
        match &self.shown {
            Shown::Nothing => content,
            Shown::Image(view) => content.child(view.clone()),
            Shown::Problem(error) => {
                let message = error.to_string();
                content.items_center().justify_center().child(
                    div()
                        .id("svg-preview-problem")
                        .role(Role::Label)
                        .test_support()
                        .px_6()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .aria_label(message.clone())
                        .child(message),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests;

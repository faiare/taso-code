//! エディタの本文を、読む形で見せるプレビュー。種類（マークダウンと SVG）の違いをここで吸収する。

use std::path::{Path, PathBuf};

use gpui_kit::component::input::EditorState;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _,
    IntoElement as _, Window,
};

use super::EditorTabs;
use crate::markdown_preview::{self, MarkdownPreview, MarkdownPreviewEvent};
use crate::notifications::Notice;
use crate::svg_preview::{self, SvgPreview};

/// `path` をプレビューできるか。
pub(super) fn is_supported(path: &Path) -> bool {
    markdown_preview::is_supported(path) || svg_preview::is_supported(path)
}

pub(super) enum Preview {
    Markdown(Entity<MarkdownPreview>),
    Svg(Entity<SvgPreview>),
}

impl Preview {
    /// `path` を編集している `editor` のプレビュー。`root` は、参照してよいファイルのあるディレクトリ。
    pub(super) fn new(
        path: PathBuf,
        root: Option<PathBuf>,
        editor: Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<EditorTabs>,
    ) -> Self {
        if svg_preview::is_supported(&path) {
            return Self::Svg(cx.new(|cx| SvgPreview::new(editor, cx)));
        }
        let view = cx.new(|cx| MarkdownPreview::new(path, root, editor, cx));
        // 購読は、プレビューを捨てると一緒に消える。
        cx.subscribe_in(&view, window, |this, _, event, window, cx| {
            let MarkdownPreviewEvent::OpenFile(path) = event;
            this.open(path.clone(), window, cx);
        })
        .detach();
        cx.subscribe(&view, |_, _, notice: &Notice, cx| cx.emit(notice.clone()))
            .detach();
        Self::Markdown(view)
    }

    /// 文書が `path` に移った後も、同じプレビューで見せられるか。
    pub(super) fn supports(&self, path: &Path) -> bool {
        match self {
            Self::Markdown(_) => markdown_preview::is_supported(path),
            Self::Svg(_) => svg_preview::is_supported(path),
        }
    }

    pub(super) fn set_path(&self, path: PathBuf, cx: &mut App) {
        match self {
            Self::Markdown(view) => view.update(cx, |view, cx| view.set_path(path, cx)),
            // ほかのファイルを参照しない。
            Self::Svg(_) => {}
        }
    }

    pub(super) fn files_changed(&self, is_touched: impl Fn(&Path) -> bool, cx: &mut App) {
        match self {
            Self::Markdown(view) => view.update(cx, |view, cx| view.files_changed(is_touched, cx)),
            Self::Svg(_) => {}
        }
    }

    pub(super) fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Markdown(view) => view.focus_handle(cx),
            Self::Svg(view) => view.focus_handle(cx),
        }
    }

    pub(super) fn element(&self) -> AnyElement {
        match self {
            Self::Markdown(view) => view.clone().into_any_element(),
            Self::Svg(view) => view.clone().into_any_element(),
        }
    }
}

//! エディタの本文を、読む形で見せるプレビュー。種類（マークダウンと SVG）の違いをここで吸収する。
//!
//! エディタの代わりに出すか、エディタの右に並べる。

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, Context, DragMoveEvent, Empty, Entity, EntityId,
    FocusHandle, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, Styled as _, Window, div, px, relative,
};

use super::{
    Arrival, CONTEXT, EditorTabs, Layout, OpenFile, OpenTab, TabAt, Tenure, TogglePreview,
    ToggleSplitPreview,
};
use crate::localization::tr;
use crate::markdown_preview::{self, MarkdownPreview, MarkdownPreviewEvent};
use crate::notifications::Notice;
use crate::svg_preview::{self, SvgPreview};

/// `path` をプレビューできるか。
pub(super) fn is_supported(path: &Path) -> bool {
    markdown_preview::is_supported(path) || svg_preview::is_supported(path)
}

/// 並べたときに、エディタとプレビューのそれぞれに残す幅。
const MIN_PANE_WIDTH: Pixels = px(120.);

/// 出しているプレビュー。
pub(super) struct Shown {
    pub(super) view: Preview,
    /// 並べていれば、エディタの幅の割合。プレビューだけなら `None`。
    split: Option<f32>,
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
        cx.subscribe_in(&view, window, |this, view, event, window, cx| {
            let MarkdownPreviewEvent::OpenFile { path, anchor } = event;
            let arrival = Arrival::Linked {
                layout: this.layout_showing(view),
                anchor: anchor.clone(),
            };
            this.keep_active(cx);
            this.arrive(path.clone(), arrival, true, Tenure::Tentative, window, cx);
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

    /// 見出し `anchor` を上に出す。
    pub(super) fn show_heading(&self, anchor: String, cx: &mut App) {
        match self {
            Self::Markdown(view) => view.update(cx, |view, cx| view.show_heading(anchor, cx)),
            Self::Svg(_) => {}
        }
    }

    pub(super) fn files_changed(&self, is_touched: impl Fn(&Path) -> bool, cx: &mut App) {
        match self {
            Self::Markdown(view) => view.update(cx, |view, cx| view.files_changed(is_touched, cx)),
            Self::Svg(_) => {}
        }
    }

    fn set_beside_editor(&self, beside: bool, cx: &mut App) {
        match self {
            Self::Markdown(view) => {
                view.update(cx, |view, cx| view.set_beside_editor(beside, cx));
            }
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

impl OpenFile {
    pub(super) fn layout(&self) -> Layout {
        match &self.preview {
            None => Layout::Editor,
            Some(shown) => shown
                .split
                .map_or(Layout::Preview, |editor| Layout::Split { editor }),
        }
    }

    /// エディタが見えているか。プレビューだけを出していれば `false`。
    pub(super) fn shows_editor(&self) -> bool {
        self.layout() != Layout::Preview
    }

    /// エディタか、エディタが見えていなければプレビューの、フォーカスを受けるところ。
    pub(super) fn focus_target(&self, cx: &App) -> FocusHandle {
        match &self.preview {
            Some(shown) if shown.split.is_none() => shown.view.focus_handle(cx),
            _ => self.state.focus_handle(cx),
        }
    }
}

impl EditorTabs {
    /// `view` を出しているファイルの見せ方。
    fn layout_showing(&self, view: &Entity<MarkdownPreview>) -> Layout {
        self.tabs
            .iter()
            .filter_map(OpenTab::file)
            .find(|file| {
                file.preview.as_ref().is_some_and(
                    |shown| matches!(&shown.view, Preview::Markdown(shown) if shown == view),
                )
            })
            .map_or(Layout::Preview, OpenFile::layout)
    }

    /// `at` のファイルの見せ方を変える。続けて `show_active` を呼ぶこと。プレビューできなければ `false`。
    pub(super) fn set_layout_at(
        &mut self,
        at: TabAt,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let root = self.root.clone();
        let Some(file) = self
            .tabs
            .get_mut(at)
            .and_then(OpenTab::file_mut)
            .filter(|file| is_supported(&file.path))
        else {
            return false;
        };
        let split = match layout {
            Layout::Editor => {
                // 見えない間に解析もメモリも使わないよう、残しておかない。
                file.preview = None;
                return true;
            }
            Layout::Split { editor } => Some(editor),
            Layout::Preview => None,
        };
        let shown = file.preview.get_or_insert_with(|| {
            let (path, state) = (file.path.clone(), file.state.clone());
            // プロジェクトがなければ、文書のあるディレクトリの中だけを扱う。
            let root = root.or_else(|| path.parent().map(Path::to_path_buf));
            let view = Preview::new(path, root, state, window, cx);
            Box::new(Shown { view, split })
        });
        shown.split = split;
        shown.view.set_beside_editor(split.is_some(), cx);
        true
    }

    /// 前面のファイルの見せ方を変える。プレビューできなければ `false`。
    fn set_layout(&mut self, layout: Layout, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // 語に重ねたカードなどを、戻ったときに残さない。
        self.close_hover(cx);
        let changed = self
            .tabs
            .active()
            .is_some_and(|at| self.set_layout_at(at, layout, window, cx));
        if changed {
            self.show_active(true, window, cx);
        }
        changed
    }

    /// プレビューだけを出していればエディタに戻し、ほかはプレビューだけにする。
    pub(super) fn toggle_preview(
        &mut self,
        _: &TogglePreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layout = match self.active_file().map(OpenFile::layout) {
            Some(Layout::Preview) => Layout::Editor,
            _ => Layout::Preview,
        };
        if !self.set_layout(layout, window, cx) {
            cx.propagate();
        }
    }

    /// 並べていればエディタだけに戻し、ほかは並べる。
    pub(super) fn toggle_split(
        &mut self,
        _: &ToggleSplitPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layout = match self.active_file().map(OpenFile::layout) {
            Some(Layout::Split { .. }) => Layout::Editor,
            _ => self.split_layout(),
        };
        if !self.set_layout(layout, window, cx) {
            cx.propagate();
        }
    }

    /// 並べる見せ方。境界は、最後に動かしたところに置く。
    fn split_layout(&self) -> Layout {
        Layout::Split {
            editor: self.split_ratio,
        }
    }

    /// `state` のプレビューとの境界を、ポインタの位置に動かす。
    fn resize_split(
        &mut self,
        state: &Entity<EditorState>,
        event: &DragMoveEvent<ResizeSplit>,
        cx: &mut Context<Self>,
    ) {
        let width = event.bounds.size.width;
        if width <= px(0.) {
            return;
        }
        let min = (MIN_PANE_WIDTH / width).min(0.5);
        let ratio = (event.event.position.x - event.bounds.left()) / width;
        let ratio = ratio.clamp(min, 1. - min);
        let split = self
            .file_of(state)
            .and_then(|file| file.preview.as_mut())
            .and_then(|shown| shown.split.as_mut());
        if let Some(split) = split {
            *split = ratio;
            self.split_ratio = ratio;
            cx.notify();
        }
    }

    /// 前面のファイルの、エディタとプレビュー。
    pub(super) fn render_file(&self, file: &OpenFile, cx: &Context<Self>) -> AnyElement {
        let Some(shown) = &file.preview else {
            return self.render_editor(file, cx);
        };
        let Some(ratio) = shown.split else {
            return shown.view.element();
        };
        h_flex()
            .size_full()
            .items_stretch()
            .on_drag_move(cx.listener({
                let state = file.state.clone();
                move |this, event: &DragMoveEvent<ResizeSplit>, _, cx| {
                    // エディタを分割していると、ほかの分割のドラッグも届く。
                    if event.drag(cx).0 == state.entity_id() {
                        this.resize_split(&state, event, cx);
                    }
                }
            }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .h_full()
                    // 保存した値は、手で書き換えられていることがある。
                    .w(relative(ratio.clamp(0.1, 0.9)))
                    .overflow_hidden()
                    .child(self.render_editor(file, cx))
                    .child(
                        resize_handle("resize-split", Axis::Horizontal)
                            .inside(HandleEdge::Trailing)
                            .on_drag(ResizeSplit(file.state.entity_id()), |drag, _, _, cx| cx.new(|_| drag.clone())),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(shown.view.element()),
            )
            .into_any_element()
    }

    /// エディタとプレビューの見せ方を選ぶボタンの列。
    pub(super) fn render_layout_switch(
        &self,
        file: &OpenFile,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let current = file.layout();
        let button = |id: &'static str, label: &'static str, selected: bool, layout: Layout| {
            let button = Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .selected(selected)
                .toggled(selected)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_layout(layout, window, cx);
                }));
            if matches!(layout, Layout::Split { .. }) {
                button.tooltip_with_action(
                    tr!(
                        "エディタとプレビューを並べて表示",
                        "Show editor and preview side by side",
                        "편집기와 미리보기를 나란히 표시"
                    ),
                    &ToggleSplitPreview,
                    Some(CONTEXT),
                )
            } else {
                button.tooltip_with_action(
                    tr!(
                        "エディタとプレビューの切り替え",
                        "Switch between editor and preview",
                        "편집기와 미리보기 전환"
                    ),
                    &TogglePreview,
                    Some(CONTEXT),
                )
            }
        };
        let is_split = matches!(current, Layout::Split { .. });
        h_flex()
            .flex_none()
            .justify_end()
            .gap_1()
            .px_2()
            .py_0p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(button(
                "show-editor",
                tr!("エディタ", "Editor", "편집기"),
                current == Layout::Editor,
                Layout::Editor,
            ))
            .child(button(
                "show-split",
                tr!("並べて表示", "Split", "나란히"),
                is_split,
                if is_split {
                    current
                } else {
                    self.split_layout()
                },
            ))
            .child(button(
                "show-preview",
                tr!("プレビュー", "Preview", "미리보기"),
                current == Layout::Preview,
                Layout::Preview,
            ))
    }
}

/// 並べた境界のドラッグ。ドラッグ中に描くものはない。
#[derive(Clone)]
struct ResizeSplit(EntityId);

impl Render for ResizeSplit {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

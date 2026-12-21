//! プロジェクトのファイルツリー。
//!
//! ディレクトリは展開したときに直下だけをバックグラウンドで読み、折りたたむと子を捨てる。
//! 描くのは画面に入っている行だけなので、`node_modules` のような巨大なディレクトリを
//! 開いても、読み込み・描画・メモリが開いた分にしか比例しない。

mod file_icon;
mod listing;
mod rows;

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    App, AppContext as _, Context, ElementId, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyBinding, ParentElement as _, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled as _, UniformListScrollHandle, Window, actions, div, px,
    uniform_list,
};

use file_icon::{directory_icon, file_icon};
use listing::read_listing;
use rows::{DirState, Row, RowKind, VisibleRows};

actions!(
    file_tree,
    [
        SelectPrevious,
        SelectNext,
        ExpandOrDescend,
        CollapseOrAscend,
        ToggleSelected
    ]
);

const CONTEXT: &str = "FileTree";

/// 1 つのディレクトリの直下から読むエントリの上限。超えた分は件数だけを出す。
const ENTRY_LIMIT: usize = 5_000;

/// 1 段深くなるごとの字下げ。
const INDENT: f32 = 14.;

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("right", ExpandOrDescend, Some(CONTEXT)),
        KeyBinding::new("left", CollapseOrAscend, Some(CONTEXT)),
        KeyBinding::new("enter", ToggleSelected, Some(CONTEXT)),
    ]);
}

pub struct FileTree {
    rows: VisibleRows,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
}

impl FileTree {
    /// `root` を展開した状態で始める。
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut rows = VisibleRows::new(root);
        let root_dir = rows.expand(0);
        Self::load(root_dir, cx);
        Self {
            rows,
            focus_handle: cx.focus_handle(),
            scroll_handle: UniformListScrollHandle::default(),
        }
    }

    /// `dir` の直下をバックグラウンドで読み、読めたら行に差し込む。
    fn load(dir: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(dir) = dir else { return };
        cx.spawn(async move |this, cx| {
            let listing = cx
                .background_spawn({
                    let dir = dir.clone();
                    async move { read_listing(&dir, ENTRY_LIMIT) }
                })
                .await;
            // ビューが閉じていれば結果は要らない。
            this.update(cx, |this, cx| {
                this.rows.finish_loading(&dir, listing);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn click_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        self.rows.select(ix);
        let dir = self.rows.toggle(ix);
        Self::load(dir, cx);
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.rows.select_previous();
        self.reveal_selected(cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.rows.select_next();
        self.reveal_selected(cx);
    }

    fn expand_or_descend(&mut self, _: &ExpandOrDescend, _: &mut Window, cx: &mut Context<Self>) {
        let dir = self.rows.expand_or_descend();
        Self::load(dir, cx);
        self.reveal_selected(cx);
    }

    fn collapse_or_ascend(&mut self, _: &CollapseOrAscend, _: &mut Window, cx: &mut Context<Self>) {
        self.rows.collapse_or_ascend();
        self.reveal_selected(cx);
    }

    fn toggle_selected(&mut self, _: &ToggleSelected, _: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.rows.selected() else {
            return;
        };
        let dir = self.rows.toggle(ix);
        Self::load(dir, cx);
        cx.notify();
    }

    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.rows.selected() {
            self.scroll_handle
                .scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<ListItem> {
        range
            .filter_map(|ix| Some(self.render_row(ix, self.rows.row(ix)?, cx)))
            .collect()
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> ListItem {
        let muted = cx.theme().muted_foreground;
        // `expanded` はディレクトリだけが持つ。
        let (id, expanded, icon, label): (SharedString, _, _, SharedString) = match row.kind() {
            RowKind::Directory { path, name, state } => {
                let expanded = *state != DirState::Collapsed;
                (
                    path.to_string_lossy().into_owned().into(),
                    Some(expanded),
                    Some(directory_icon(expanded)),
                    name.clone(),
                )
            }
            RowKind::File { path, name } => (
                path.to_string_lossy().into_owned().into(),
                None,
                Some(file_icon(name)),
                name.clone(),
            ),
            RowKind::Omitted { dir, count } => (
                format!("{}#omitted", dir.to_string_lossy()).into(),
                None,
                None,
                format!("ほか {count} 件は表示していません").into(),
            ),
            RowKind::Unreadable { dir, message } => (
                format!("{}#unreadable", dir.to_string_lossy()).into(),
                None,
                None,
                format!("読み込めません: {message}").into(),
            ),
        };
        let selected = self.rows.selected() == Some(ix);
        let chevron = expanded.map(|expanded| {
            if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            }
        });
        // 余白は gpui-component の ListItem の既定（左右 px_3）を、字下げに置き換える。
        #[allow(clippy::cast_precision_loss)]
        let indent = px(8. + INDENT * row.depth() as f32);

        let item = ListItem::new(ElementId::Name(id))
            .w_full()
            .h_6()
            .py_0()
            .pl(indent)
            .pr_2()
            .rounded_sm()
            .text_sm()
            // 選べない行（お知らせ）は、クリックを受けず淡く描かれる。
            .disabled(!row.is_selectable())
            .selected(selected)
            .role(Role::TreeItem)
            .accessibility_label(label.clone())
            .aria_selected(selected)
            .child(
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .w_4()
                            .text_color(muted)
                            .children(chevron.map(|chevron| Icon::new(chevron).xsmall())),
                    )
                    .children(
                        icon.map(|icon| {
                            div()
                                .flex_none()
                                .child(Icon::new(icon).small().text_color(muted))
                        }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(label),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.click_row(ix, window, cx)));
        match expanded {
            Some(expanded) => item.aria_expanded(expanded),
            None => item,
        }
    }
}

impl Focusable for FileTree {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FileTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("file-tree")
            .role(Role::Tree)
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::expand_or_descend))
            .on_action(cx.listener(Self::collapse_or_ascend))
            .on_action(cx.listener(Self::toggle_selected))
            .child(
                uniform_list(
                    "file-tree-rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
                )
                .size_full()
                .px_1()
                .track_scroll(&self.scroll_handle),
            )
            .vertical_scrollbar(&self.scroll_handle)
    }
}

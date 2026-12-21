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
    App, AppContext as _, Context, ElementId, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled as _, UniformListScrollHandle,
    Window, actions, div, px, uniform_list,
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

/// ファイルの行をクリックするか、選んで Enter を押したときに出す。
pub enum FileTreeEvent {
    Open(PathBuf),
}

impl EventEmitter<FileTreeEvent> for FileTree {}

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
        self.toggle_or_open(ix, cx);
    }

    /// ディレクトリなら開閉し、ファイルなら開くよう知らせる。
    fn toggle_or_open(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(RowKind::File { path, .. }) = self.rows.row(ix).map(Row::kind) {
            cx.emit(FileTreeEvent::Open(path.clone()));
        } else {
            let dir = self.rows.toggle(ix);
            Self::load(dir, cx);
        }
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
        self.toggle_or_open(ix, cx);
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, TestAppContext, WindowBounds,
        WindowOptions, point, px, size,
    };

    use super::rows::{DirState, RowKind};
    use super::{FileTree, FileTreeEvent, init};

    /// ```text
    /// root
    ///   alpha/
    ///     inner.txt
    ///   beta.txt
    /// ```
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("alpha")).unwrap();
        fs::write(dir.path().join("alpha/inner.txt"), "").unwrap();
        fs::write(dir.path().join("beta.txt"), "").unwrap();
        dir
    }

    async fn open(cx: &mut TestAppContext, root: &Path) -> (AnyWindowHandle, Entity<FileTree>) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let root = root.to_path_buf();
        let (handle, tree) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(400.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|cx| FileTree::new(root, cx)),
                )
            })
            .await
            .expect("open test window");
        (handle, tree)
    }

    fn row_id(path: &Path) -> ElementId {
        ElementId::Name(path.to_string_lossy().into_owned().into())
    }

    /// 見えている行の名前を並べたもの。
    fn names(cx: &TestAppContext, tree: &Entity<FileTree>) -> Vec<String> {
        cx.read(|cx| {
            let rows = &tree.read(cx).rows;
            (0..rows.len())
                .map(|ix| match rows.row(ix).unwrap().kind() {
                    RowKind::Directory { name, .. } | RowKind::File { name, .. } => {
                        name.to_string()
                    }
                    RowKind::Omitted { .. } => "<omitted>".to_owned(),
                    RowKind::Unreadable { .. } => "<unreadable>".to_owned(),
                })
                .collect()
        })
    }

    fn selected(cx: &TestAppContext, tree: &Entity<FileTree>) -> Option<usize> {
        cx.read(|cx| tree.read(cx).rows.selected())
    }

    fn render(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: ElementId) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    #[gpui_kit::test]
    async fn the_root_listing_appears_once_loaded(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;

        cx.run_until_parked();
        render(cx, handle);

        let root_name = dir.path().file_name().unwrap().to_string_lossy();
        assert_eq!(names(cx, &tree), [root_name.as_ref(), "alpha", "beta.txt"]);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find(row_id(dir.path())).is_some());
            assert!(window.try_find(row_id(&dir.path().join("alpha"))).is_some());
            assert!(
                window
                    .try_find(row_id(&dir.path().join("beta.txt")))
                    .is_some()
            );
            // 開く前の子は描かれない。
            assert!(
                window
                    .try_find(row_id(&dir.path().join("alpha/inner.txt")))
                    .is_none()
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn clicking_a_directory_loads_children_and_clicking_again_removes_them(
        cx: &mut TestAppContext,
    ) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);
        let alpha = dir.path().join("alpha");
        let inner = alpha.join("inner.txt");

        click(cx, handle, row_id(&alpha));

        assert_eq!(selected(cx, &tree), Some(1));
        assert_eq!(names(cx, &tree).len(), 4);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find(row_id(&inner)).is_some());
        })
        .unwrap();

        click(cx, handle, row_id(&alpha));

        assert_eq!(names(cx, &tree).len(), 3);
        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find(row_id(&inner)).is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn clicking_a_file_selects_it_without_changing_the_rows(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);

        click(cx, handle, row_id(&dir.path().join("beta.txt")));

        assert_eq!(selected(cx, &tree), Some(2));
        assert_eq!(names(cx, &tree).len(), 3);
    }

    #[gpui_kit::test]
    async fn clicking_the_root_collapses_it(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);

        click(cx, handle, row_id(dir.path()));

        assert_eq!(names(cx, &tree).len(), 1);
        let state = cx.read(|cx| match tree.read(cx).rows.row(0).unwrap().kind() {
            RowKind::Directory { state, .. } => *state,
            _ => unreachable!(),
        });
        assert_eq!(state, DirState::Collapsed);
    }

    #[gpui_kit::test]
    async fn arrow_keys_move_the_selection_and_expand_and_collapse(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);
        // クリックでツリーにフォーカスを渡す。ルートは折りたたまれるので開き直す。
        click(cx, handle, row_id(dir.path()));
        click(cx, handle, row_id(dir.path()));
        assert_eq!(selected(cx, &tree), Some(0));

        press(cx, handle, "down");
        assert_eq!(selected(cx, &tree), Some(1)); // alpha

        press(cx, handle, "right"); // 展開
        assert_eq!(
            names(cx, &tree),
            [
                names(cx, &tree)[0].as_str(),
                "alpha",
                "inner.txt",
                "beta.txt"
            ]
        );
        assert_eq!(selected(cx, &tree), Some(1));

        press(cx, handle, "right"); // 最初の子へ
        assert_eq!(selected(cx, &tree), Some(2));

        press(cx, handle, "left"); // 親へ
        assert_eq!(selected(cx, &tree), Some(1));

        press(cx, handle, "left"); // 折りたたむ
        assert_eq!(names(cx, &tree).len(), 3);
        assert_eq!(selected(cx, &tree), Some(1));

        press(cx, handle, "up");
        assert_eq!(selected(cx, &tree), Some(0));
        press(cx, handle, "up");
        assert_eq!(selected(cx, &tree), Some(0));
    }

    #[gpui_kit::test]
    async fn enter_toggles_the_selected_directory(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        press(cx, handle, "up");
        assert_eq!(selected(cx, &tree), Some(1)); // alpha

        press(cx, handle, "enter");
        assert_eq!(names(cx, &tree).len(), 4);

        press(cx, handle, "enter");
        assert_eq!(names(cx, &tree).len(), 3);
    }

    /// ツリーが出す `Open` のパスを集める。
    fn record_opens(cx: &mut TestAppContext, tree: &Entity<FileTree>) -> Rc<RefCell<Vec<PathBuf>>> {
        let opened = Rc::new(RefCell::new(Vec::new()));
        let sink = opened.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(tree, move |_, event: &FileTreeEvent, _| {
                let FileTreeEvent::Open(path) = event;
                sink.borrow_mut().push(path.clone());
            })
        });
        // テストの間、購読を保つ。
        subscription.detach();
        opened
    }

    #[gpui_kit::test]
    async fn clicking_a_file_emits_open_with_its_path(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);
        let opened = record_opens(cx, &tree);
        let beta = dir.path().join("beta.txt");

        click(cx, handle, row_id(&beta));

        assert_eq!(*opened.borrow(), [beta]);
    }

    #[gpui_kit::test]
    async fn clicking_a_directory_does_not_emit_open(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);
        let opened = record_opens(cx, &tree);

        click(cx, handle, row_id(&dir.path().join("alpha")));

        assert!(opened.borrow().is_empty());
    }

    #[gpui_kit::test]
    async fn enter_on_a_selected_file_emits_open(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);
        let beta = dir.path().join("beta.txt");
        click(cx, handle, row_id(&beta));
        let opened = record_opens(cx, &tree);

        press(cx, handle, "enter");

        assert_eq!(*opened.borrow(), [beta]);
    }

    #[gpui_kit::test]
    async fn an_unreadable_root_shows_a_notice_row(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let missing: PathBuf = dir.path().join("missing");
        let (handle, tree) = open(cx, &missing).await;

        cx.run_until_parked();
        render(cx, handle);

        assert_eq!(names(cx, &tree), ["missing", "<unreadable>"]);
        cx.update_window(handle, |_, window, _| {
            let id = format!("{}#unreadable", missing.to_string_lossy());
            assert!(window.try_find(ElementId::Name(id.into())).is_some());
        })
        .unwrap();
    }
}

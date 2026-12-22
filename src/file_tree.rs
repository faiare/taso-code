//! プロジェクトのファイルツリー。
//!
//! ディレクトリは展開したときに直下だけをバックグラウンドで読み、折りたたむと子を捨てる。
//! 描くのは画面に入っている行だけなので、`node_modules` のような巨大なディレクトリを
//! 開いても、読み込み・描画・メモリが開いた分にしか比例しない。

mod file_icon;
mod listing;
mod rows;
mod status_color;

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement, Styled as _, Subscription,
    UniformListScrollHandle, Window, actions, div, prelude::FluentBuilder as _, px, uniform_list,
};

use crate::file_watcher::FileChanges;
use crate::git::PathStatus;
use crate::git_state::GitState;
use file_icon::{directory_icon, file_icon};
use listing::read_listing;
use rows::{DirState, Row, RowKind, VisibleRows};
use status_color::status_color;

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
    /// 読んでいるディレクトリ。値は、読んでいる間にもう一度読むよう頼まれたか。
    loading: HashMap<PathBuf, bool>,
    /// 信頼した Git のリポジトリでだけ持つ。行に状態を出す。
    git: Option<GitLink>,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
}

struct GitLink {
    state: Entity<GitState>,
    _redraw: Subscription,
}

impl FileTree {
    /// `root` を展開した状態で始める。
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut rows = VisibleRows::new(root);
        let root_dir = rows.expand(0);
        let mut this = Self {
            rows,
            loading: HashMap::new(),
            git: None,
            focus_handle: cx.focus_handle(),
            scroll_handle: UniformListScrollHandle::default(),
        };
        this.load(root_dir, cx);
        this
    }

    /// 行に出す Git の状態の元を決める。`None` なら Git を使わない。
    pub fn set_git(&mut self, state: Option<Entity<GitState>>, cx: &mut Context<Self>) {
        self.git = state.map(|state| GitLink {
            _redraw: cx.observe(&state, |_, _, cx| cx.notify()),
            state,
        });
        cx.notify();
    }

    fn git_status(&self, path: &Path, cx: &App) -> Option<PathStatus> {
        let state = self.git.as_ref()?.state.read(cx);
        let path = state.repository().repo_path(path)?;
        state.loaded().tree_status().get(&path)
    }

    /// `dir` の直下をバックグラウンドで読み、読めたら行に反映する。
    ///
    /// 同じディレクトリを並べて読まない。読んでいる間に頼まれたら、終わってからもう一度読む
    /// （先に始めた方が古い一覧で上書きしないように）。
    fn load(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(dir) = dir else { return };
        if let Some(again) = self.loading.get_mut(&dir) {
            *again = true;
            return;
        }
        self.loading.insert(dir.clone(), false);
        cx.spawn(async move |this, cx| {
            let listing = cx
                .background_spawn({
                    let dir = dir.clone();
                    async move { read_listing(&dir, ENTRY_LIMIT) }
                })
                .await;
            // ビューが閉じていれば結果は要らない。
            this.update(cx, |this, cx| {
                let again = this.loading.remove(&dir).unwrap_or(false);
                if this.rows.apply_listing(&dir, listing) {
                    cx.notify();
                }
                if again {
                    this.load(Some(dir), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 外で起きた変更を、開いているディレクトリに反映する。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        if changes.needs_rescan() {
            self.reload(cx);
            return;
        }
        // パスの追加・削除は親の一覧に現れる。ディレクトリ自身のパスで届くこともある。
        let touched: BTreeSet<&Path> = changes
            .paths()
            .iter()
            .flat_map(|path| [Some(path.as_path()), path.parent()])
            .flatten()
            .collect();
        let dirs = self.open_dirs(|dir| touched.contains(dir));
        for dir in dirs {
            self.load(Some(dir), cx);
        }
    }

    /// 開いているディレクトリをすべて読み直す。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        for dir in self.open_dirs(|_| true) {
            self.load(Some(dir), cx);
        }
    }

    /// 開いているディレクトリ。読んでいる途中のものも、読んだ後に変わったかもしれないので含める。
    fn open_dirs(&self, filter: impl Fn(&Path) -> bool) -> BTreeSet<PathBuf> {
        self.rows
            .expanded_dirs()
            .chain(self.loading.keys().map(PathBuf::as_path))
            .filter(|dir| filter(dir))
            .map(Path::to_path_buf)
            .collect()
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
            self.load(dir, cx);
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
        self.load(dir, cx);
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
        let (id, expanded, icon, label) = describe(row);
        let selected = self.rows.selected() == Some(ix);
        // プロジェクト全体の状態は、ルートの行に付けても情報にならない。
        let status = row
            .path()
            .filter(|_| row.depth() > 0)
            .and_then(|path| self.git_status(path, cx));
        let color = status.map(|status| status_color(status.stage(), cx.theme().is_dark()));
        let accessible_label = status.map_or_else(
            || label.clone(),
            |status| format!("{label}、{}", status.description()).into(),
        );
        let badge = status
            .filter(|status| !status.badge().is_empty())
            .map(|status| {
                div()
                    .id("git-status")
                    .flex_none()
                    .text_xs()
                    .child(status.badge())
                    .tooltip(move |window, cx| Tooltip::new(status.description()).build(window, cx))
            });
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
            .accessibility_label(accessible_label)
            .aria_selected(selected)
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .min_w_0()
                    .when_some(color, gpui_kit::Styled::text_color)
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
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(label),
                    )
                    .children(badge),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.click_row(ix, window, cx)));
        match expanded {
            Some(expanded) => item.aria_expanded(expanded),
            None => item,
        }
    }
}

/// 行の ID・開閉の状態（ディレクトリだけが持つ）・アイコン・表示する文。
fn describe(row: &Row) -> (SharedString, Option<bool>, Option<AssetIcon>, SharedString) {
    match row.kind() {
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
    use crate::file_watcher::FileChanges;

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

    // ---- 外で起きた変更の反映 ----

    /// ルートと `alpha` を開いたツリー。
    async fn open_with_alpha(
        cx: &mut TestAppContext,
        root: &Path,
    ) -> (AnyWindowHandle, Entity<FileTree>) {
        let (handle, tree) = open(cx, root).await;
        cx.run_until_parked();
        render(cx, handle);
        click(cx, handle, row_id(&root.join("alpha")));
        (handle, tree)
    }

    fn files_changed(cx: &mut TestAppContext, tree: &Entity<FileTree>, paths: &[PathBuf]) {
        let changes = FileChanges::of(paths.iter().cloned());
        cx.update(|cx| tree.update(cx, |tree, cx| tree.files_changed(&changes, cx)));
        cx.run_until_parked();
    }

    /// ルートの行を除いた、行の名前。
    fn entries(cx: &TestAppContext, tree: &Entity<FileTree>) -> Vec<String> {
        names(cx, tree).split_off(1)
    }

    #[gpui_kit::test]
    async fn a_change_in_an_open_directory_updates_its_rows(cx: &mut TestAppContext) {
        let dir = project();
        let (_handle, tree) = open_with_alpha(cx, dir.path()).await;
        let added = dir.path().join("alpha/added.txt");
        let removed = dir.path().join("alpha/inner.txt");
        fs::write(&added, "").unwrap();
        fs::remove_file(&removed).unwrap();

        files_changed(cx, &tree, &[added, removed]);

        assert_eq!(entries(cx, &tree), ["alpha", "added.txt", "beta.txt"]);
    }

    #[gpui_kit::test]
    async fn a_change_reported_as_the_directory_itself_rereads_it(cx: &mut TestAppContext) {
        let dir = project();
        let (_handle, tree) = open_with_alpha(cx, dir.path()).await;
        let alpha = dir.path().join("alpha");
        fs::write(alpha.join("added.txt"), "").unwrap();

        files_changed(cx, &tree, &[alpha]);

        assert_eq!(
            entries(cx, &tree),
            ["alpha", "added.txt", "inner.txt", "beta.txt"]
        );
    }

    #[gpui_kit::test]
    async fn a_change_in_a_closed_directory_reads_nothing(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open(cx, dir.path()).await;
        cx.run_until_parked();
        render(cx, handle);
        let added = dir.path().join("alpha/added.txt");
        fs::write(&added, "").unwrap();
        let changes = FileChanges::of([added]);

        let reading = cx.update(|cx| {
            tree.update(cx, |tree, cx| {
                tree.files_changed(&changes, cx);
                tree.loading.len()
            })
        });
        cx.run_until_parked();

        assert_eq!(reading, 0);
        assert_eq!(entries(cx, &tree), ["alpha", "beta.txt"]);
    }

    #[gpui_kit::test]
    async fn changes_that_need_a_rescan_reread_every_open_directory(cx: &mut TestAppContext) {
        let dir = project();
        let (_handle, tree) = open_with_alpha(cx, dir.path()).await;
        fs::write(dir.path().join("alpha/added.txt"), "").unwrap();
        fs::write(dir.path().join("gamma.txt"), "").unwrap();
        // 上限を超える数のパスは、どこが変わったかを捨てて「読み直す」になる。
        let many: Vec<PathBuf> = (0..5_000)
            .map(|n| PathBuf::from(format!("/elsewhere/{n}")))
            .collect();

        files_changed(cx, &tree, &many);

        assert_eq!(
            entries(cx, &tree),
            ["alpha", "added.txt", "inner.txt", "beta.txt", "gamma.txt"]
        );
    }

    #[gpui_kit::test]
    async fn reload_rereads_every_open_directory(cx: &mut TestAppContext) {
        let dir = project();
        let (_handle, tree) = open_with_alpha(cx, dir.path()).await;
        fs::remove_file(dir.path().join("alpha/inner.txt")).unwrap();
        fs::remove_file(dir.path().join("beta.txt")).unwrap();

        cx.update(|cx| tree.update(cx, FileTree::reload));
        cx.run_until_parked();

        assert_eq!(entries(cx, &tree), ["alpha"]);
    }
}

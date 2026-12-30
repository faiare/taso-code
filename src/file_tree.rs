//! プロジェクトのファイルツリー。
//!
//! ディレクトリは展開したときに直下だけをバックグラウンドで読み、折りたたむと子を捨てる。
//! 描くのは画面に入っている行だけなので、`node_modules` のような巨大なディレクトリを
//! 開いても、読み込み・描画・メモリが開いた分にしか比例しない。

pub mod actions;
pub mod file_icon;
mod listing;
pub mod menu;
mod nesting;
mod rows;
mod status_color;
mod undo;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as AssetIcon;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled as _, Subscription, UniformListScrollHandle, Window,
    actions, div, prelude::FluentBuilder as _, px, uniform_list,
};

use crate::exclusions::Exclusions;
use crate::file_ops::{FileOperation, describe_paths, display_name};
use crate::file_watcher::FileChanges;
use crate::git::{Comparison, HistoryTarget, PathStatus};
use crate::git_state::GitState;
use crate::local_history::LocalHistory;
use crate::localization::{plural, tr, tr_format};
use crate::notifications::Notice;
use crate::selected_row;
use file_icon::{directory_icon, file_icon};
pub use listing::is_hidden_name;
use listing::{Listing, read_listing};
pub use menu::{history_target, reveal_label};
pub use nesting::SplitDirsStore;
use nesting::{SIBLING_LIMIT, SplitDirs, deepest, nest};
use rows::{DirState, Row, RowKind, TouchedRow, VisibleRows};
use status_color::{excluded_color, status_color};
use undo::UndoHistory;

actions!(
    file_tree,
    [
        SelectPrevious,
        SelectNext,
        ExpandOrDescend,
        CollapseOrAscend,
        ToggleSelected,
        SelectFirst,
        SelectLast
    ]
);

pub const CONTEXT: &str = "FileTree";

/// 1 つのディレクトリの直下から読むエントリの上限。超えた分は件数だけを出す。
const ENTRY_LIMIT: usize = 5_000;

/// 一度に開けるファイルの数。
const MAX_OPEN: usize = 20;

/// 名前を続けて打っているとみなす間隔。
const TYPE_AHEAD: Duration = Duration::from_secs(1);

/// 1 段深くなるごとの字下げ。
const INDENT: f32 = 14.;

pub enum FileTreeEvent {
    /// ファイルを開く。`focus` なら（ダブルクリック・Enter・作ったファイル）、フォーカスもエディタに
    /// 移す。クリックでは、続けてツリーをキーで操作できるよう、移さない。
    Open { path: PathBuf, focus: bool },
    /// 名前を変えたか、移した。ディレクトリなら、中のファイルのパスも変わっている。
    Renamed { from: PathBuf, to: PathBuf },
    /// ゴミ箱に移した。
    Removed(PathBuf),
    /// 参照を書き換えながら移すよう頼む（`set_updates_references`）。
    Move(Vec<FileOperation>),
    /// ファイルの中身を書き換えた。
    Rewritten(Vec<PathBuf>),
    /// ディレクトリをターミナルで開く。
    OpenTerminal(PathBuf),
    /// ディレクトリの中のファイルの中身を検索する。
    FindIn(PathBuf),
    /// ファイルの新旧の比較を開く。
    Compare(Comparison),
    /// ファイルかディレクトリの、コミットの履歴を出す。
    ShowHistory(HistoryTarget),
}

impl EventEmitter<FileTreeEvent> for FileTree {}
impl EventEmitter<Notice> for FileTree {}

pub struct FileTree {
    root: PathBuf,
    rows: VisibleRows,
    /// 読んでいるディレクトリ。値は、読んでいる間にもう一度読むよう頼まれたか。
    loading: HashMap<PathBuf, bool>,
    /// 読み終わったら選んで見せるパス。途中のディレクトリは順に開く。
    revealing: Option<PathBuf>,
    /// 続けて打った文字と、最後に打った時刻。名前で行を選ぶ。
    typed: (String, Instant),
    /// 信頼した Git のリポジトリでだけ持つ。行に状態を出す。
    git: Option<GitLink>,
    /// 検索などの対象から外したディレクトリ。色を変える。
    exclusions: Option<ExclusionLink>,
    /// 削除や書き換えの直前の内容を残す所。
    local_history: Option<LocalHistory>,
    /// 子と 1 行にまとめず、分けて出すディレクトリ。
    split: SplitDirs,
    undo: UndoHistory,
    /// 名前の変更と移動を、自分で行わずに `FileTreeEvent::Move` で頼む。
    updates_references: bool,
    /// まだ終わっていないファイル操作の数。
    operating: usize,
    /// いま届いている右クリックを、行が受け取ったか。
    right_clicked_row: bool,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
}

struct ExclusionLink {
    exclusions: Entity<Exclusions>,
    _redraw: Subscription,
}

struct GitLink {
    state: Entity<GitState>,
    _redraw: Subscription,
}

impl FileTree {
    /// 行をドラッグできるようにし、ドロップされたものをその行のディレクトリに入れる。
    fn draggable(
        item: ListItem,
        row: &Row,
        name: SharedString,
        cx: &mut Context<Self>,
    ) -> ListItem {
        let Some(path) = row.path().map(Path::to_path_buf) else {
            return item;
        };
        // まとめた行で動くのは、最も深い階層だけ。
        let name = if row.is_merged() {
            display_name(&path).into()
        } else {
            name
        };
        let into = if row.dir_state().is_some() {
            Some(path.clone())
        } else {
            path.parent().map(Path::to_path_buf)
        };
        // ルートは動かせない。
        let item = item.when(row.depth() > 0, |item| {
            let tree = cx.entity();
            item.on_drag(DraggedEntry { path, name }, move |dragged, _, _, cx| {
                let entries = tree.read(cx).dragged_entries(&dragged.path);
                let mut dragged = dragged.clone();
                if entries.len() > 1 {
                    dragged.name = describe_paths(&entries).into();
                }
                cx.new(|_| dragged)
            })
        });
        let Some(into) = into else { return item };
        let external_into = into.clone();
        item.drag_over::<DraggedEntry>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedEntry, window, cx| {
                    this.drop_entry(&dragged.path, &into, window, cx);
                }),
            )
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                this.drop_external(paths, &external_into, window, cx);
            }))
    }

    /// `root` を展開した状態で始める。
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut rows = VisibleRows::new(root.clone());
        let root_dir = rows.expand(0);
        let mut this = Self {
            split: SplitDirs::load(&root, cx),
            root,
            rows,
            loading: HashMap::new(),
            revealing: None,
            typed: (String::new(), Instant::now()),
            git: None,
            exclusions: None,
            local_history: None,
            undo: UndoHistory::default(),
            updates_references: false,
            operating: 0,
            right_clicked_row: false,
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

    /// 除外するディレクトリを、`exclusions` に合わせて出し、`exclusions` に決める。
    pub fn set_exclusions(&mut self, exclusions: Entity<Exclusions>, cx: &mut Context<Self>) {
        self.exclusions = Some(ExclusionLink {
            _redraw: cx.observe(&exclusions, |_, _, cx| cx.notify()),
            exclusions,
        });
        cx.notify();
    }

    /// 削除や書き換えの直前の内容を `history` に残す。
    pub fn keep_history(&mut self, history: LocalHistory) {
        self.local_history = Some(history);
    }

    fn exclusion(&self, path: &Path, cx: &App) -> Option<Exclusion> {
        let excluded = self.exclusions.as_ref()?.exclusions.read(cx).excluded();
        if excluded.is_excluded_dir(path) {
            Some(Exclusion::Directory)
        } else {
            excluded.contains(path).then_some(Exclusion::Inside)
        }
    }

    /// 移したファイルへの参照を書き換えられるか。言語サーバーを使える間だけ立てる。
    pub fn set_updates_references(&mut self, updates: bool) {
        self.updates_references = updates;
    }

    /// 行に出す、除外の状態。まとめた行は、どの階層を除外していても、中のものとしない。
    fn row_exclusion(&self, row: &Row, cx: &App) -> Option<Exclusion> {
        self.excluded_level(row, cx)
            .map(|_| Exclusion::Directory)
            .or_else(|| self.exclusion(row.path()?, cx))
    }

    /// ディレクトリの行にまとめた階層のうち、除外しているもの。
    fn excluded_level<'a>(&self, row: &'a Row, cx: &App) -> Option<&'a Path> {
        let excluded = self.exclusions.as_ref()?.exclusions.read(cx).excluded();
        row.levels().find(|level| excluded.is_excluded_dir(level))
    }

    /// 行に出す Git の状態。まとめた行では、途中の階層で消したファイルなども分かるよう、
    /// 最も浅い階層のものにする。無視しているかは、深い階層にだけ付くことがある。
    fn row_status(&self, row: &Row, cx: &App) -> Option<PathStatus> {
        let path = row.path()?;
        row.head()
            .and_then(|head| self.git_status(head, cx))
            .or_else(|| self.git_status(path, cx))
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
        let split = self.split.clone();
        cx.spawn(async move |this, cx| {
            let listing = cx
                .background_spawn({
                    let dir = dir.clone();
                    async move { Ok(nest(read_listing(&dir, ENTRY_LIMIT)?, &dir, &split)) }
                })
                .await;
            // ビューが閉じていれば結果は要らない。
            this.update(cx, |this, cx| {
                let again = this.loading.remove(&dir).unwrap_or(false);
                // 子が 1 つのディレクトリだけになったので、この行にまとめ直す。
                let merges = dir != this.root
                    && !this.split.contains(&dir)
                    && listing.as_ref().is_ok_and(Listing::is_only_a_dir)
                    && this.rows.exact_position(&dir).is_some();
                if this.rows.apply_listing(&dir, listing) {
                    cx.notify();
                }
                this.load_reopenable(cx);
                if merges {
                    this.reload_around(&dir, cx);
                }
                if again {
                    this.load(Some(dir), cx);
                }
                this.continue_revealing(cx);
            })
            .ok();
        })
        .detach();
    }

    /// 開いているディレクトリ（ルートを除く）。開いたまま消えたものも含む。
    pub fn wanted_dirs(&self) -> BTreeSet<PathBuf> {
        self.rows.wanted_dirs()
    }

    /// `dirs` だけを開いた状態にする。まだ行に出ていないものは、親を読み終えてから順に開く。
    pub fn restore_dirs(&mut self, dirs: BTreeSet<PathBuf>, cx: &mut Context<Self>) {
        self.rows.set_wanted_dirs(dirs);
        self.load_reopenable(cx);
        cx.notify();
    }

    /// 開いておきたいディレクトリのうち、行に出たものを読む。
    fn load_reopenable(&mut self, cx: &mut Context<Self>) {
        for dir in self.rows.take_reopenable() {
            self.load(Some(dir), cx);
            cx.notify();
        }
    }

    /// 外で起きた変更を、開いているディレクトリに反映する。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        if changes.needs_rescan() {
            self.reload(cx);
            return;
        }
        // パスの追加・削除は親の一覧に現れる。ディレクトリ自身のパスで届くこともある。
        let touched: HashSet<&Path> = changes
            .paths()
            .iter()
            .flat_map(|path| [Some(path.as_path()), path.parent()])
            .flatten()
            .collect();
        let dirs = self.open_dirs(|dir| touched.contains(dir));
        let mut rows = self.rows.touched_rows(&touched);
        // 親の一覧を読み直すなら、まとめ方もそこで決まる。
        rows.retain(|row| !dirs.contains(&row.listed_in));
        for dir in dirs {
            self.load(Some(dir), cx);
        }
        self.check_merged(rows, cx);
    }

    /// `rows` のまとめ方が変わっていれば、その行のある一覧を読み直す。
    fn check_merged(&mut self, rows: Vec<TouchedRow>, cx: &mut Context<Self>) {
        if rows.is_empty() {
            return;
        }
        let split = self.split.clone();
        cx.spawn(async move |this, cx| {
            let stale = cx
                .background_spawn(async move {
                    // 多ければ、1 つずつ確かめるより一覧を読み直すほうが軽い。
                    let many = rows.len() > SIBLING_LIMIT;
                    rows.into_iter()
                        .filter(|row| many || deepest(&row.head, &split) != row.path)
                        .map(|row| row.listed_in)
                        .collect::<BTreeSet<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                for dir in this.open_dirs(|dir| stale.contains(dir)) {
                    this.load(Some(dir), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `path` を行に出し、選んで見せる。途中のディレクトリは開く。プロジェクトの外なら何もしない。
    pub fn reveal(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.revealing = path.starts_with(&self.root).then_some(path);
        self.continue_revealing(cx);
    }

    /// 読み込みを待たずに進める所まで進む。
    fn continue_revealing(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.revealing.clone() else {
            return;
        };
        if let Some(ix) = self.rows.position(&target) {
            self.revealing = None;
            self.rows.select(ix);
            self.reveal_selected(cx);
            return;
        }
        // 行に出ている、最も近い親から開いていく。
        let Some((ix, dir)) = target
            .ancestors()
            .skip(1)
            .find_map(|dir| Some((self.rows.position(dir)?, dir)))
        else {
            self.revealing = None;
            return;
        };
        if self.rows.row(ix).and_then(Row::path) != Some(dir) {
            // まとめた途中の階層にできたものは、行が分かれてから出る。
            let listed_in = self
                .rows
                .parent(ix)
                .and_then(|ix| self.rows.row(ix)?.path());
            if !listed_in.is_some_and(|dir| self.loading.contains_key(dir)) {
                self.revealing = None;
            }
        } else if self.rows.row(ix).and_then(Row::dir_state) == Some(DirState::Collapsed) {
            let dir = self.rows.expand(ix);
            self.load(dir, cx);
            cx.notify();
        } else if !self.loading.contains_key(dir) {
            // 読み終えたのに見つからない（消えたか、上限を超えて出していない）。
            self.revealing = None;
        }
    }

    /// `path` が現れる（消える）ディレクトリを読み直す。
    fn reload_around(&mut self, path: &Path, cx: &mut Context<Self>) {
        let open = self.open_dirs(|dir| path.starts_with(dir) && dir != path);
        // 最も深いもの。その下のディレクトリが新しくできたのなら、これの一覧に現れる。
        self.load(open.into_iter().next_back(), cx);
    }

    /// ルートの直下だけが見える状態にする。
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.revealing = None;
        self.rows.collapse_all();
        self.reveal_selected(cx);
    }

    /// 文字のキーで、打った名前で始まる行を選ぶ。
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.platform || modifiers.control || modifiers.alt || modifiers.function {
            return;
        }
        let Some(text) = keystroke
            .key_char
            .as_ref()
            .filter(|text| !text.is_empty() && !text.contains(char::is_control))
        else {
            return;
        };
        let now = Instant::now();
        if now.duration_since(self.typed.1) > TYPE_AHEAD {
            self.typed.0.clear();
        }
        // 続けて打っている間は、いまの行も候補に残す。打ち始めは次の行から探す。
        let from = self
            .rows
            .selected()
            .map_or(0, |ix| if self.typed.0.is_empty() { ix + 1 } else { ix });
        self.typed.0.push_str(text);
        self.typed.1 = now;
        self.rows.select_by_prefix(&self.typed.0, from);
        self.reveal_selected(cx);
        cx.stop_propagation();
    }

    /// 右クリックした行を選び、フォーカスを受け取る。メニューは選んでいる行に効くので、
    /// 選んでいる行の上なら、複数の選択もそのまま残す。
    fn right_click(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        if self.rows.is_selected(ix) {
            self.rows.focus_selected(ix);
        } else {
            self.rows.select(ix);
        }
        cx.notify();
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

    /// 修飾キーがなければ、選んで開く。⇧ なら範囲で、⌘（Ctrl）なら 1 つずつ、選択に足すだけ。
    fn click_row(
        &mut self,
        ix: usize,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let modifiers = event.modifiers();
        self.focus_handle.focus(window, cx);
        if modifiers.shift {
            self.rows.extend_to(ix);
            cx.notify();
        } else if modifiers.secondary(cx) {
            self.rows.toggle_selected(ix);
            cx.notify();
        } else {
            self.rows.select(ix);
            self.toggle_or_open(ix, event.click_count() > 1, cx);
        }
    }

    /// ディレクトリなら開閉し、ファイルなら開くよう知らせる。`focus` は [`FileTreeEvent::Open`] のもの。
    fn toggle_or_open(&mut self, ix: usize, focus: bool, cx: &mut Context<Self>) {
        if let Some(RowKind::File { path, .. }) = self.rows.row(ix).map(Row::kind) {
            cx.emit(FileTreeEvent::Open {
                path: path.clone(),
                focus,
            });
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

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        self.rows.select_first();
        self.reveal_selected(cx);
    }

    fn select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        self.rows.select_last();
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
        if self.rows.has_multiple_selected() {
            self.open_selected_files(cx);
        } else if let Some(ix) = self.rows.selected() {
            self.toggle_or_open(ix, true, cx);
        }
    }

    /// 選んでいるファイルをすべて開く。多すぎるときは、選び間違いとみなして開かない。
    fn open_selected_files(&mut self, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = self
            .rows
            .selected_rows()
            .filter_map(|row| match row.kind() {
                RowKind::File { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect();
        if files.len() > MAX_OPEN {
            cx.emit(Notice::warning(tr_format!(
                "一度に開けるのは {MAX_OPEN} 個までです",
                "You can open up to {MAX_OPEN} files at once",
                "한 번에 최대 {MAX_OPEN}개까지 열 수 있습니다"
            )));
            return;
        }
        for path in files {
            cx.emit(FileTreeEvent::Open { path, focus: true });
        }
    }

    fn reveal_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.rows.selected() {
            self.scroll_handle
                .scroll_to_item(ix, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn render_rows(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<ListItem> {
        let focused = self.focus_handle.is_focused(window);
        range
            .filter_map(|ix| Some(self.render_row(ix, self.rows.row(ix)?, focused, cx)))
            .collect()
    }

    fn render_row(&self, ix: usize, row: &Row, focused: bool, cx: &mut Context<Self>) -> ListItem {
        let muted = cx.theme().muted_foreground;
        let (id, expanded, icon, label) = describe(row);
        let selected = self.rows.is_selected(ix);
        // プロジェクト全体の状態は、ルートの行に付けても情報にならない。
        let status = (row.depth() > 0)
            .then(|| self.row_status(row, cx))
            .flatten();
        let exclusion = self.row_exclusion(row, cx);
        // 除外は中身も含めて見分けられるよう、Git の状態の色より優先する（状態は記号でも出る）。
        let color = if exclusion.is_some() {
            Some(excluded_color(cx.theme()))
        } else {
            status.map(|status| status_color(status.stage(), cx.theme()))
        };
        let accessible_label = accessible_label(&label, exclusion, status);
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
            .when(selected, |item| selected_row::highlight(item, focused, cx))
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
                            // 操作の効く、最も深い階層の名前を残す。
                            .when(row.is_merged(), gpui_kit::Styled::text_ellipsis_start)
                            .child(label.clone()),
                    )
                    .children((exclusion == Some(Exclusion::Directory)).then(|| {
                        div()
                            .flex_none()
                            .text_xs()
                            .child(tr!("除外", "Excluded", "제외됨"))
                    }))
                    .children(badge),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.click_row(ix, event, window, cx);
            }))
            // メニューは押したときに開くので、それより先に（キャプチャで）選んでおく。
            .capture_any_mouse_down(cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if event.button == MouseButton::Right {
                    this.right_clicked_row = true;
                    this.right_click(ix, window, cx);
                }
            }));
        let item = Self::draggable(item, row, label, cx);
        match expanded {
            Some(expanded) => item.aria_expanded(expanded),
            None => item,
        }
    }
}

/// 行が、検索などの対象から外れている理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exclusion {
    /// 除外しているディレクトリそのもの。
    Directory,
    /// 除外しているディレクトリの中にある。
    Inside,
}

/// 読み上げる行の名前と、除外・Git の状態。
fn accessible_label(
    label: &SharedString,
    exclusion: Option<Exclusion>,
    status: Option<PathStatus>,
) -> SharedString {
    let mut parts = vec![label.to_string()];
    if exclusion.is_some() {
        parts.push(tr!("除外", "Excluded", "제외됨").to_owned());
    }
    parts.extend(status.map(PathStatus::description));
    parts.join(tr!("、", ", ", ", ")).into()
}

/// 行の ID・開閉の状態（ディレクトリだけが持つ）・アイコン・表示する文。
fn describe(row: &Row) -> (SharedString, Option<bool>, Option<AssetIcon>, SharedString) {
    match row.kind() {
        RowKind::Directory {
            path, name, state, ..
        } => {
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
        RowKind::Omitted { dir, count } => {
            let items = plural(*count, "item", "items");
            (
                format!("{}#omitted", dir.to_string_lossy()).into(),
                None,
                None,
                tr_format!(
                    "ほか {count} 件は表示していません",
                    "{count} more {items} not shown",
                    "외 {count}개는 표시하지 않습니다"
                )
                .into(),
            )
        }
        RowKind::Unreadable { dir, message } => (
            format!("{}#unreadable", dir.to_string_lossy()).into(),
            None,
            None,
            tr_format!(
                "読み込めません: {message}",
                "Couldn't load: {message}",
                "불러올 수 없습니다: {message}"
            )
            .into(),
        ),
    }
}

/// ドラッグしている行。ドラッグ中はポインタに付いて名前を描く。
#[derive(Clone)]
struct DraggedEntry {
    path: PathBuf,
    name: SharedString,
}

impl Render for DraggedEntry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .text_sm()
            .text_color(cx.theme().popover_foreground)
            .child(self.name.clone())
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
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::new_directory))
            .on_action(cx.listener(Self::rename))
            .on_action(cx.listener(Self::duplicate))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::move_to_trash))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::extend_previous))
            .on_action(cx.listener(Self::extend_next))
            .on_action(cx.listener(Self::select_only_current))
            .on_action(cx.listener(Self::copy_path))
            .on_action(cx.listener(Self::copy_relative_path))
            .on_action(cx.listener(Self::reveal_in_file_manager))
            .on_action(cx.listener(Self::open_with_system))
            .on_action(cx.listener(Self::open_in_terminal))
            .on_action(cx.listener(Self::find_in_directory))
            .on_action(cx.listener(Self::reload_action))
            .on_action(cx.listener(Self::collapse_all_action))
            .on_action(cx.listener(Self::split_row))
            .on_action(cx.listener(Self::merge_row))
            .on_action(cx.listener(Self::exclude))
            .on_action(cx.listener(Self::include))
            .on_key_down(cx.listener(Self::key_down))
            // 行のない所を右クリックしたら、ルートのメニューを出す。
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    if !std::mem::take(&mut this.right_clicked_row) {
                        this.right_click(0, window, cx);
                    }
                }),
            )
            .child(
                uniform_list(
                    "file-tree-rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        this.render_rows(range, window, cx)
                    }),
                )
                .size_full()
                .px_1()
                .track_scroll(&self.scroll_handle),
            )
            .vertical_scrollbar(&self.scroll_handle)
            .context_menu({
                let tree = cx.entity();
                move |menu, window, cx| menu::build(menu, &tree, window, cx)
            })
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
        AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, InputEvent as _, Modifiers,
        MouseButton, MouseDownEvent, TestAppContext, WindowBounds, WindowOptions, point, px, size,
    };

    use super::rows::{DirState, RowKind};
    use super::{FileTree, FileTreeEvent, MAX_OPEN};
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
            crate::keymap::init(cx);
            if !cx.has_global::<super::SplitDirsStore>() {
                super::SplitDirsStore::init_with_file(None, cx);
            }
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
                if let FileTreeEvent::Open { path, .. } = event {
                    sink.borrow_mut().push(path.clone());
                }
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

    // ---- 見せる・名前で選ぶ・右クリックとファイルの操作 ----

    /// 条件が満たされるまで、短い間隔で確かめる（ディスクの操作はバックグラウンドで行う）。
    #[track_caller]
    fn wait_for(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        mut done: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        crate::test_wait::wait_until(cx, |cx| {
            render(cx, handle);
            done(cx)
        });
    }

    fn selected_path(cx: &TestAppContext, tree: &Entity<FileTree>) -> Option<PathBuf> {
        cx.read(|cx| tree.read(cx).selected_path().map(Path::to_path_buf))
    }

    /// 開いた直後の、描き終えたツリー。
    async fn open_loaded(
        cx: &mut TestAppContext,
        root: &Path,
    ) -> (AnyWindowHandle, Entity<FileTree>) {
        let (handle, tree) = open(cx, root).await;
        cx.run_until_parked();
        render(cx, handle);
        (handle, tree)
    }

    fn right_click(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.right_click(row_id(path), cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    /// 開いているメニューの、`label` の項目の ID。
    fn menu_item(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        label: &str,
    ) -> Option<ElementId> {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (0..40_usize).map(ElementId::from).find(|id| {
                window
                    .try_find(id.clone())
                    .is_some_and(|item| item.label() == Some(label))
            })
        })
        .unwrap()
    }

    /// `path` の行を右クリックして、メニューの `label` を選ぶ。
    fn choose(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path, label: &str) {
        right_click(cx, handle, path);
        let item = menu_item(cx, handle, label).unwrap_or_else(|| panic!("no item {label}"));
        click(cx, handle, item);
    }

    fn enter_name(cx: &mut TestAppContext, handle: AnyWindowHandle, name: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input(name, cx);
            window.press("enter", cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    fn has_dialog(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
        use gpui_kit::component::WindowExt as _;
        cx.update_window(handle, |_, window, cx| window.has_active_dialog(cx))
            .unwrap()
    }

    /// ツリーが出したイベントを、文字にして集める。
    fn record_events(
        cx: &mut TestAppContext,
        tree: &Entity<FileTree>,
    ) -> Rc<RefCell<Vec<(&'static str, PathBuf)>>> {
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        cx.update(|cx| {
            cx.subscribe(tree, move |_, event: &FileTreeEvent, _| {
                sink.borrow_mut().push(match event {
                    FileTreeEvent::Open { path, .. } => ("open", path.clone()),
                    FileTreeEvent::Renamed { from, to } => {
                        assert_eq!(from.parent(), to.parent());
                        ("renamed", to.clone())
                    }
                    FileTreeEvent::Removed(path) => ("removed", path.clone()),
                    FileTreeEvent::OpenTerminal(path) => ("terminal", path.clone()),
                    FileTreeEvent::FindIn(path) => ("find", path.clone()),
                    FileTreeEvent::Compare(_) => ("compare", PathBuf::new()),
                    FileTreeEvent::ShowHistory(target) => ("history", target.path().into()),
                    FileTreeEvent::Move(_) => ("move", PathBuf::new()),
                    FileTreeEvent::Rewritten(paths) => ("rewritten", paths[0].clone()),
                });
            })
            .detach();
        });
        events
    }

    #[gpui_kit::test]
    async fn reveal_opens_closed_directories_and_selects_the_path(cx: &mut TestAppContext) {
        let dir = project();
        fs::create_dir(dir.path().join("alpha/nested")).unwrap();
        let target = dir.path().join("alpha/nested/leaf.txt");
        fs::write(&target, "").unwrap();
        let (handle, tree) = open_loaded(cx, dir.path()).await;

        cx.update(|cx| tree.update(cx, |tree, cx| tree.reveal(target.clone(), cx)));
        cx.run_until_parked();
        render(cx, handle);

        assert_eq!(selected_path(cx, &tree), Some(target));
        assert_eq!(
            entries(cx, &tree),
            ["alpha", "nested", "leaf.txt", "inner.txt", "beta.txt"]
        );
    }

    #[gpui_kit::test]
    async fn reveal_does_nothing_for_a_missing_path_or_one_outside_the_root(
        cx: &mut TestAppContext,
    ) {
        let dir = project();
        let (_handle, tree) = open_loaded(cx, dir.path()).await;

        for path in [
            PathBuf::from("/elsewhere/a.txt"),
            dir.path().join("missing"),
        ] {
            cx.update(|cx| tree.update(cx, |tree, cx| tree.reveal(path.clone(), cx)));
            cx.run_until_parked();

            assert_eq!(selected(cx, &tree), None, "{path:?}");
            assert_eq!(entries(cx, &tree), ["alpha", "beta.txt"], "{path:?}");
            cx.read(|cx| assert!(tree.read(cx).revealing.is_none(), "{path:?}"));
        }
    }

    #[gpui_kit::test]
    async fn typing_selects_the_row_whose_name_starts_with_the_text(cx: &mut TestAppContext) {
        let dir = project();
        fs::write(dir.path().join("bingo.txt"), "").unwrap();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("alpha")));

        press(cx, handle, "b");
        assert_eq!(selected_path(cx, &tree), Some(dir.path().join("beta.txt")));
        // 続けて打つと、いまの行も含めて絞り込む。
        press(cx, handle, "i");
        assert_eq!(selected_path(cx, &tree), Some(dir.path().join("bingo.txt")));
    }

    #[gpui_kit::test]
    async fn right_clicking_a_row_selects_it_and_shows_its_menu(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open_loaded(cx, dir.path()).await;

        right_click(cx, handle, &dir.path().join("beta.txt"));

        assert_eq!(selected_path(cx, &tree), Some(dir.path().join("beta.txt")));
        for label in ["開く", "新しいファイル…", "名前を変更…", "ゴミ箱に移す…"]
        {
            assert!(menu_item(cx, handle, label).is_some(), "{label}");
        }
    }

    #[gpui_kit::test]
    async fn the_menu_of_the_root_offers_nothing_that_would_move_it(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, _tree) = open_loaded(cx, dir.path()).await;

        right_click(cx, handle, dir.path());

        assert!(menu_item(cx, handle, "新しいファイル…").is_some());
        for label in ["開く", "切り取り", "複製", "名前を変更…", "ゴミ箱に移す…"]
        {
            assert!(menu_item(cx, handle, label).is_none(), "{label}");
        }
    }

    #[gpui_kit::test]
    async fn a_new_file_from_the_menu_is_created_selected_and_opened(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let events = record_events(cx, &tree);
        let created = dir.path().join("alpha/sub/new.txt");

        choose(cx, handle, &dir.path().join("alpha"), "新しいファイル…");
        enter_name(cx, handle, "sub/new.txt");
        wait_for(cx, handle, |cx| {
            selected_path(cx, &tree).as_ref() == Some(&created)
        });

        assert!(created.is_file());
        assert!(!has_dialog(cx, handle));
        assert!(entries(cx, &tree).contains(&"new.txt".to_owned()));
        assert_eq!(*events.borrow(), [("open", created)]);
    }

    #[gpui_kit::test]
    async fn renaming_from_the_menu_keeps_the_extension_and_reports_it(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let events = record_events(cx, &tree);
        let from = dir.path().join("beta.txt");
        let to = dir.path().join("gamma.txt");

        choose(cx, handle, &from, "名前を変更…");
        // 拡張子の前までが選ばれているので、打つと名前だけが入れ替わる。
        enter_name(cx, handle, "gamma");
        wait_for(cx, handle, |cx| {
            selected_path(cx, &tree).as_ref() == Some(&to)
        });

        assert!(to.is_file());
        assert!(!from.exists());
        assert_eq!(entries(cx, &tree), ["alpha", "gamma.txt"]);
        assert_eq!(*events.borrow(), [("renamed", to)]);
    }

    #[gpui_kit::test]
    async fn an_existing_name_keeps_the_dialog_open_and_changes_nothing(cx: &mut TestAppContext) {
        let dir = project();
        fs::write(dir.path().join("beta.txt"), "beta").unwrap();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let events = record_events(cx, &tree);

        choose(cx, handle, &dir.path().join("beta.txt"), "新しいファイル…");
        enter_name(cx, handle, "beta.txt");

        assert!(has_dialog(cx, handle));
        assert_eq!(
            fs::read_to_string(dir.path().join("beta.txt")).unwrap(),
            "beta"
        );
        assert!(events.borrow().is_empty());
    }

    #[gpui_kit::test]
    async fn copy_and_paste_puts_a_copy_in_the_selected_directory(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let copy = dir.path().join("alpha/beta.txt");

        choose(cx, handle, &dir.path().join("beta.txt"), "コピー");
        choose(cx, handle, &dir.path().join("alpha"), "貼り付け");
        wait_for(cx, handle, |cx| {
            selected_path(cx, &tree).as_ref() == Some(&copy)
        });

        assert!(copy.is_file());
        assert!(dir.path().join("beta.txt").is_file());
    }

    #[gpui_kit::test]
    async fn cut_and_paste_moves_the_file(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let from = dir.path().join("beta.txt");
        let to = dir.path().join("alpha/beta.txt");

        choose(cx, handle, &from, "切り取り");
        choose(cx, handle, &dir.path().join("alpha"), "貼り付け");
        wait_for(cx, handle, |cx| {
            selected_path(cx, &tree).as_ref() == Some(&to)
        });

        assert!(to.is_file());
        assert!(!from.exists());
    }

    const PASTE_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    };

    #[gpui_kit::test]
    async fn a_failed_move_leaves_the_clipboard_on_the_cut_file(cx: &mut TestAppContext) {
        let dir = project();
        fs::write(dir.path().join("beta.txt"), "cut me").unwrap();
        fs::write(dir.path().join("alpha/beta.txt"), "other").unwrap();
        fs::create_dir(dir.path().join("gamma")).unwrap();
        let (handle, tree) = open_loaded(cx, dir.path()).await;

        choose(cx, handle, &dir.path().join("beta.txt"), "切り取り");
        // 同じ名前があるので、移せない。
        choose(cx, handle, &dir.path().join("alpha"), "貼り付け");
        // 失敗の通知が行に重なるので、ここからはメニューを使わない。
        let gamma = dir.path().join("gamma");
        cx.update(|cx| tree.update(cx, |tree, cx| tree.reveal(gamma.clone(), cx)));
        press(cx, handle, PASTE_KEY);
        let pasted = gamma.join("beta.txt");
        wait_for(cx, handle, |_| pasted.exists());

        assert_eq!(fs::read_to_string(pasted).unwrap(), "cut me");
    }

    // ---- 複数の選択 ----

    const COPY_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    const CUT_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-x"
    } else {
        "ctrl-x"
    };
    const SELECT_ALL_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    };
    // このキーで取り消してよいのは、名前の変更と移動だけ（作成とコピーの取り消しは、
    // 利用者のゴミ箱に移してしまう）。
    const UNDO_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-z"
    } else {
        "ctrl-z"
    };
    const REDO_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-shift-z"
    } else {
        "ctrl-shift-z"
    };

    /// ```text
    /// root
    ///   alpha/
    ///     inner.txt
    ///   other/
    ///   beta.txt
    ///   delta.txt
    ///   gamma.txt
    /// ```
    fn files() -> tempfile::TempDir {
        let dir = project();
        fs::create_dir(dir.path().join("other")).unwrap();
        fs::write(dir.path().join("delta.txt"), "").unwrap();
        fs::write(dir.path().join("gamma.txt"), "").unwrap();
        dir
    }

    fn click_with(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        path: &Path,
        modifiers: Modifiers,
    ) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click_with_modifiers(row_id(path), modifiers, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    fn shift_click(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
        click_with(cx, handle, path, Modifiers::shift());
    }

    fn toggle_click(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
        let modifiers = cx.read(Modifiers::secondary_key);
        click_with(cx, handle, path, modifiers);
    }

    /// 選んでいる行の名前を、上から並べたもの。
    fn chosen(cx: &TestAppContext, tree: &Entity<FileTree>) -> Vec<String> {
        cx.read(|cx| {
            tree.read(cx)
                .rows
                .selected_rows()
                .map(|row| {
                    let name = row.path().unwrap().file_name().unwrap();
                    name.to_string_lossy().into_owned()
                })
                .collect()
        })
    }

    fn reveal(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tree: &Entity<FileTree>,
        path: &Path,
    ) {
        cx.update(|cx| tree.update(cx, |tree, cx| tree.reveal(path.to_path_buf(), cx)));
        cx.run_until_parked();
        render(cx, handle);
    }

    /// ファイルの操作が、取り消しの記録まで終わって `done` になるのを待つ。
    fn wait_for_operation(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        tree: &Entity<FileTree>,
        done: impl Fn() -> bool,
    ) {
        wait_for(cx, handle, |cx| {
            done() && cx.read(|cx| tree.read(cx).operating == 0)
        });
    }

    #[gpui_kit::test]
    async fn shift_and_secondary_clicks_select_without_opening(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let at = |name: &str| dir.path().join(name);
        click(cx, handle, row_id(&at("beta.txt")));
        let opened = record_opens(cx, &tree);

        shift_click(cx, handle, &at("gamma.txt"));
        assert_eq!(chosen(cx, &tree), ["beta.txt", "delta.txt", "gamma.txt"]);
        toggle_click(cx, handle, &at("delta.txt"));
        assert_eq!(chosen(cx, &tree), ["beta.txt", "gamma.txt"]);
        // ディレクトリも、開閉せずに選ぶだけ。
        toggle_click(cx, handle, &at("alpha"));

        assert_eq!(chosen(cx, &tree), ["alpha", "beta.txt", "gamma.txt"]);
        assert_eq!(entries(cx, &tree).len(), 5);
        assert!(opened.borrow().is_empty());
    }

    #[gpui_kit::test]
    async fn right_clicking_a_selected_row_keeps_the_selection(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        shift_click(cx, handle, &dir.path().join("gamma.txt"));

        right_click(cx, handle, &dir.path().join("delta.txt"));

        assert_eq!(chosen(cx, &tree), ["beta.txt", "delta.txt", "gamma.txt"]);
        assert_eq!(selected_path(cx, &tree), Some(dir.path().join("delta.txt")));
        assert!(menu_item(cx, handle, "切り取り").is_some());
        // 1 つを対象にする操作は出さない。
        assert!(menu_item(cx, handle, "名前を変更…").is_none());
    }

    #[gpui_kit::test]
    async fn right_clicking_an_unselected_row_selects_only_it(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        shift_click(cx, handle, &dir.path().join("delta.txt"));

        right_click(cx, handle, &dir.path().join("gamma.txt"));

        assert_eq!(chosen(cx, &tree), ["gamma.txt"]);
    }

    #[gpui_kit::test]
    async fn right_clicking_below_the_rows_selects_the_root(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        shift_click(cx, handle, &dir.path().join("gamma.txt"));

        // 行のない所には ID がないので、位置を指してイベントを送る。
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let below = MouseDownEvent {
                button: MouseButton::Right,
                position: point(px(100.), px(500.)),
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(below.to_platform_input(), cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);

        assert_eq!(selected(cx, &tree), Some(0));
        assert_eq!(chosen(cx, &tree).len(), 1);
    }

    #[gpui_kit::test]
    async fn escape_returns_to_the_center_row(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        press(cx, handle, "shift-down");
        press(cx, handle, "shift-down");
        assert_eq!(chosen(cx, &tree), ["beta.txt", "delta.txt", "gamma.txt"]);

        press(cx, handle, "escape");

        assert_eq!(chosen(cx, &tree), ["gamma.txt"]);
    }

    #[gpui_kit::test]
    async fn enter_opens_every_selected_file(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let at = |name: &str| dir.path().join(name);
        click(cx, handle, row_id(&at("beta.txt")));
        toggle_click(cx, handle, &at("gamma.txt"));
        toggle_click(cx, handle, &at("alpha"));
        let opened = record_opens(cx, &tree);

        press(cx, handle, "enter");

        assert_eq!(*opened.borrow(), [at("beta.txt"), at("gamma.txt")]);
        // 選んでいるディレクトリは開閉しない。
        assert_eq!(entries(cx, &tree).len(), 5);
    }

    #[gpui_kit::test]
    async fn enter_opens_nothing_when_too_many_files_are_selected(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        for number in 0..=MAX_OPEN {
            fs::write(dir.path().join(format!("{number:02}.txt")), "").unwrap();
        }
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("00.txt")));
        press(cx, handle, SELECT_ALL_KEY);
        let opened = record_opens(cx, &tree);
        let notices = crate::notifications::record_notices(&tree, cx);

        press(cx, handle, "enter");

        assert!(opened.borrow().is_empty());
        assert_eq!(notices.borrow().len(), 1);

        // 上限ちょうどなら開ける。
        toggle_click(cx, handle, &dir.path().join("00.txt"));
        press(cx, handle, "enter");
        assert_eq!(opened.borrow().len(), MAX_OPEN);
    }

    #[gpui_kit::test]
    async fn several_files_are_copied_and_pasted_together(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        toggle_click(cx, handle, &dir.path().join("gamma.txt"));
        press(cx, handle, COPY_KEY);
        let other = dir.path().join("other");
        reveal(cx, handle, &tree, &other);

        press(cx, handle, PASTE_KEY);
        wait_for_operation(cx, handle, &tree, || {
            other.join("beta.txt").exists() && other.join("gamma.txt").exists()
        });

        assert_eq!(fs::read_dir(&other).unwrap().count(), 2);
        assert!(dir.path().join("beta.txt").exists());
        assert!(dir.path().join("gamma.txt").exists());
    }

    #[gpui_kit::test]
    async fn a_child_selected_with_its_directory_is_not_copied_twice(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let alpha = dir.path().join("alpha");
        click(cx, handle, row_id(&alpha));
        shift_click(cx, handle, &alpha.join("inner.txt"));
        assert_eq!(chosen(cx, &tree), ["alpha", "inner.txt"]);
        press(cx, handle, COPY_KEY);
        let other = dir.path().join("other");
        reveal(cx, handle, &tree, &other);

        press(cx, handle, PASTE_KEY);
        wait_for_operation(cx, handle, &tree, || other.join("alpha/inner.txt").exists());

        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    }

    #[gpui_kit::test]
    async fn only_the_files_that_failed_to_move_stay_cut(cx: &mut TestAppContext) {
        let dir = files();
        let alpha = dir.path().join("alpha");
        let other = dir.path().join("other");
        fs::write(dir.path().join("delta.txt"), "cut me").unwrap();
        fs::write(alpha.join("delta.txt"), "keep").unwrap();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        toggle_click(cx, handle, &dir.path().join("delta.txt"));
        press(cx, handle, CUT_KEY);

        reveal(cx, handle, &tree, &alpha);
        press(cx, handle, PASTE_KEY);
        wait_for_operation(cx, handle, &tree, || alpha.join("beta.txt").exists());
        assert!(dir.path().join("delta.txt").exists());
        assert_eq!(fs::read_to_string(alpha.join("delta.txt")).unwrap(), "keep");

        reveal(cx, handle, &tree, &other);
        press(cx, handle, PASTE_KEY);
        wait_for_operation(cx, handle, &tree, || other.join("delta.txt").exists());

        // 残りはコピーではなく移動し、移し終えた beta.txt は持ってこない。
        assert!(!dir.path().join("delta.txt").exists());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
        assert!(alpha.join("beta.txt").exists());
    }

    #[gpui_kit::test]
    async fn a_rename_is_undone_and_redone_by_keys(cx: &mut TestAppContext) {
        let dir = project();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let from = dir.path().join("beta.txt");
        let to = dir.path().join("gamma.txt");
        choose(cx, handle, &from, "名前を変更…");
        enter_name(cx, handle, "gamma");
        wait_for_operation(cx, handle, &tree, || to.exists() && !from.exists());

        // 閉じたダイアログがツリーにフォーカスを戻すのは、少し後になる。
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        wait_for(cx, handle, |cx| {
            cx.update_window(handle, |_, window, cx| {
                tree.read(cx).focus_handle.is_focused(window)
            })
            .unwrap()
        });

        press(cx, handle, UNDO_KEY);
        wait_for_operation(cx, handle, &tree, || from.exists() && !to.exists());
        wait_for(cx, handle, |cx| entries(cx, &tree) == ["alpha", "beta.txt"]);

        press(cx, handle, REDO_KEY);
        wait_for_operation(cx, handle, &tree, || to.exists() && !from.exists());
        wait_for(cx, handle, |cx| {
            entries(cx, &tree) == ["alpha", "gamma.txt"]
        });
    }

    #[gpui_kit::test]
    async fn moving_several_files_is_undone_and_redone_in_one_step(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let other = dir.path().join("other");
        let names = ["beta.txt", "gamma.txt"];
        let at_root = || names.iter().all(|name| dir.path().join(name).exists());
        let moved = || names.iter().all(|name| other.join(name).exists());
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        toggle_click(cx, handle, &dir.path().join("gamma.txt"));
        press(cx, handle, CUT_KEY);
        reveal(cx, handle, &tree, &other);
        press(cx, handle, PASTE_KEY);
        wait_for_operation(cx, handle, &tree, moved);
        // コピーになっていたら、取り消すとゴミ箱に入るので、ここで止める。
        assert!(!dir.path().join("beta.txt").exists());
        assert!(!dir.path().join("gamma.txt").exists());

        press(cx, handle, UNDO_KEY);
        wait_for_operation(cx, handle, &tree, at_root);
        assert_eq!(fs::read_dir(&other).unwrap().count(), 0);

        press(cx, handle, REDO_KEY);
        wait_for_operation(cx, handle, &tree, moved);
        assert!(!dir.path().join("beta.txt").exists());
        assert!(!dir.path().join("gamma.txt").exists());
    }

    #[gpui_kit::test]
    async fn the_rename_key_does_nothing_while_several_rows_are_selected(cx: &mut TestAppContext) {
        let dir = files();
        let (handle, _tree) = open_loaded(cx, dir.path()).await;
        click(cx, handle, row_id(&dir.path().join("beta.txt")));
        shift_click(cx, handle, &dir.path().join("delta.txt"));

        for key in ["f2", "shift-f6"] {
            press(cx, handle, key);
            assert!(!has_dialog(cx, handle), "{key}");
        }
    }

    #[gpui_kit::test]
    async fn the_rename_key_does_nothing_for_a_directory_selected_with_its_child(
        cx: &mut TestAppContext,
    ) {
        let dir = project();
        let (handle, _tree) = open_loaded(cx, dir.path()).await;
        let alpha = dir.path().join("alpha");
        click(cx, handle, row_id(&alpha));
        shift_click(cx, handle, &alpha.join("inner.txt"));

        press(cx, handle, "f2");

        assert!(!has_dialog(cx, handle));
    }

    #[gpui_kit::test]
    async fn the_menu_excludes_what_is_not_excluded_yet_and_never_the_root(
        cx: &mut TestAppContext,
    ) {
        use crate::exclusions::{ExclusionStore, Exclusions};
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        let dir = tempfile::tempdir().unwrap();
        for path in ["__pycache__/inner", "alpha", "beta"] {
            fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        fs::write(dir.path().join("file.txt"), "").unwrap();
        // 子が 1 つだけだと、1 行にまとまる。
        fs::write(dir.path().join("__pycache__/a.pyc"), "").unwrap();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let exclusions = cx.new(|cx| Exclusions::new(dir.path().to_path_buf(), cx));
        cx.update(|cx| {
            tree.update(cx, |tree, cx| tree.set_exclusions(exclusions.clone(), cx));
        });
        cx.run_until_parked();
        let cache = dir.path().join("__pycache__");
        click(cx, handle, row_id(&cache));

        let offered = |cx: &mut TestAppContext, path: &Path| {
            right_click(cx, handle, path);
            let offered =
                ["除外する", "除外を解除"].map(|label| menu_item(cx, handle, label).is_some());
            press(cx, handle, "escape");
            offered
        };
        assert_eq!(offered(cx, &cache), [false, true]);
        assert_eq!(offered(cx, &cache.join("inner")), [false, false]);
        assert_eq!(offered(cx, &dir.path().join("alpha")), [true, false]);
        assert_eq!(offered(cx, &dir.path().join("file.txt")), [false, false]);
        assert_eq!(offered(cx, dir.path()), [false, false]);

        // 複数を選んでいれば、まとめて効く。
        click(cx, handle, row_id(&dir.path().join("alpha")));
        toggle_click(cx, handle, &dir.path().join("beta"));
        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(super::actions::Exclude), cx);
        })
        .unwrap();
        cx.run_until_parked();
        let excluded = |name: &str| {
            cx.read(|cx| {
                exclusions
                    .read(cx)
                    .excluded()
                    .is_excluded_dir(&dir.path().join(name))
            })
        };
        assert!(excluded("alpha") && excluded("beta"));
    }

    #[gpui_kit::test]
    async fn the_longest_menu_fits_without_scrolling(cx: &mut TestAppContext) {
        use crate::exclusions::{ExclusionStore, Exclusions};
        use crate::file_ops::FileOperation;
        use crate::git::Repository;
        use crate::git::test_repo::{commit, init};
        use crate::git_state::GitState;
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        let dir = init();
        let nested = dir.path().join("nested");
        fs::create_dir(&nested).unwrap();
        commit(dir.path(), "nested/a.txt", "Add a");
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let exclusions = cx.new(|cx| Exclusions::new(dir.path().to_path_buf(), cx));
        let repository = Repository::discover(dir.path()).unwrap();
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.update_window(handle, |_, window, cx| {
            tree.update(cx, |tree, cx| {
                tree.set_exclusions(exclusions, cx);
                tree.set_git(Some(state), cx);
                let create = FileOperation::CreateDirectory(dir.path().join("new"));
                tree.perform(vec![create], window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        let events = record_events(cx, &tree);

        right_click(cx, handle, &nested);

        for label in ["Git", "除外する"] {
            assert!(menu_item(cx, handle, label).is_some(), "{label}");
        }
        // 部品は、区切りも含めて 20 を超えるとスクロールの表示にする。
        let last = menu_item(cx, handle, "ツリー").unwrap();
        assert_eq!(last, ElementId::from(19_usize));
        let find = menu_item(cx, handle, "この中を検索").unwrap();
        click(cx, handle, find);
        assert_eq!(*events.borrow(), [("find", nested)]);
    }

    // ---- 1 行にまとめた並び ----

    /// ```text
    /// root
    ///   java/
    ///     jp/co/taso/
    ///       app/
    ///         x.kt
    ///       Main.kt
    ///     other.txt
    /// ```
    fn nested() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("java/jp/co/taso/app")).unwrap();
        for file in ["jp/co/taso/app/x.kt", "jp/co/taso/Main.kt", "other.txt"] {
            fs::write(dir.path().join("java").join(file), "").unwrap();
        }
        dir
    }

    /// `java` と、その中のまとめた行を開いたツリー。
    async fn open_nested(
        cx: &mut TestAppContext,
        root: &Path,
    ) -> (AnyWindowHandle, Entity<FileTree>) {
        let (handle, tree) = open_loaded(cx, root).await;
        click(cx, handle, row_id(&root.join("java")));
        click(cx, handle, row_id(&root.join("java/jp/co/taso")));
        assert_eq!(entries(cx, &tree), MERGED);
        (handle, tree)
    }

    const MERGED: [&str; 5] = ["java", "jp/co/taso", "app", "Main.kt", "other.txt"];

    /// 右クリックして、サブメニュー `menu` の `label` を選ぶ。
    fn choose_nested(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        path: &Path,
        menu: &str,
        label: &str,
    ) {
        right_click(cx, handle, path);
        let parent = menu_item(cx, handle, menu).unwrap_or_else(|| panic!("no menu {menu}"));
        click(cx, handle, parent);
        cx.update_window(handle, |_, window, cx| {
            use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
            window.render_frame(cx);
            let at = window.find_by_label(label).bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, handle);
    }

    #[gpui_kit::test]
    async fn operations_on_a_merged_row_apply_to_the_deepest_directory(cx: &mut TestAppContext) {
        let dir = nested();
        let (handle, tree) = open_nested(cx, dir.path()).await;
        let taso = dir.path().join("java/jp/co/taso");
        let created = taso.join("new.txt");

        choose(cx, handle, &taso, "新しいファイル…");
        enter_name(cx, handle, "new.txt");
        wait_for(cx, handle, |cx| {
            selected_path(cx, &tree).as_ref() == Some(&created)
        });
        choose(cx, handle, &taso, "相対パスをコピー");
        let copied = cx.update(|cx| cx.read_from_clipboard()?.text());
        assert_eq!(copied.as_deref(), Some("java/jp/co/taso"));
        cx.read(|cx| {
            let tree = tree.read(cx);
            let only = std::slice::from_ref(&taso);
            assert_eq!(tree.selected_entries(), only);
            assert_eq!(tree.merged_above(only).as_deref(), Some("jp/co"));
            assert_eq!(tree.dragged_entries(&taso), only);
        });
    }

    #[gpui_kit::test]
    async fn a_level_in_the_middle_is_renamed_from_the_menu(cx: &mut TestAppContext) {
        let dir = nested();
        let (handle, tree) = open_nested(cx, dir.path()).await;
        let java = dir.path().join("java");

        choose_nested(cx, handle, &java.join("jp/co/taso"), "名前を変更", "co…");
        enter_name(cx, handle, "com");
        wait_for_operation(cx, handle, &tree, || java.join("jp/com/taso").exists());

        wait_for(cx, handle, |cx| {
            entries(cx, &tree) == ["java", "jp/com/taso", "other.txt"]
        });
        assert_eq!(selected_path(cx, &tree), Some(java.join("jp/com/taso")));
        assert!(!java.join("jp/co").exists());
    }

    #[gpui_kit::test]
    async fn a_row_is_split_and_merged_from_the_menu_and_the_choice_is_kept(
        cx: &mut TestAppContext,
    ) {
        let dir = nested();
        let taso = dir.path().join("java/jp/co/taso");
        let split = ["java", "jp", "co", "taso", "app", "Main.kt", "other.txt"];
        let (handle, tree) = open_nested(cx, dir.path()).await;

        choose_nested(cx, handle, &taso, "ツリー", "階層ごとの行に分ける");
        assert_eq!(entries(cx, &tree), split);
        assert_eq!(selected_path(cx, &tree), Some(taso.clone()));

        // 開き直しても、分けたまま出す。
        let wanted = cx.read(|cx| tree.read(cx).wanted_dirs());
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        cx.update(|cx| tree.update(cx, |tree, cx| tree.restore_dirs(wanted, cx)));
        cx.run_until_parked();
        assert_eq!(entries(cx, &tree), split);

        // 分けたどの行からでも、まとめ直せる。
        let co = dir.path().join("java/jp/co");
        choose_nested(cx, handle, &co, "ツリー", "1 行にまとめる");
        assert_eq!(entries(cx, &tree), MERGED);
        assert_eq!(selected_path(cx, &tree), Some(taso));
        cx.read(|cx| assert_eq!(tree.read(cx).mergeable_dirs(), [] as [PathBuf; 0]));
    }

    #[gpui_kit::test]
    async fn the_split_follows_a_renamed_directory(cx: &mut TestAppContext) {
        let dir = nested();
        let java = dir.path().join("java");
        let (handle, tree) = open_nested(cx, dir.path()).await;
        choose_nested(
            cx,
            handle,
            &java.join("jp/co/taso"),
            "ツリー",
            "階層ごとの行に分ける",
        );

        choose(cx, handle, &java.join("jp"), "名前を変更…");
        enter_name(cx, handle, "com");
        wait_for_operation(cx, handle, &tree, || java.join("com").exists());

        wait_for(cx, handle, |cx| {
            entries(cx, &tree) == ["java", "com", "other.txt"]
        });
        cx.read(|cx| {
            let split = &tree.read(cx).split;
            assert!(split.contains(&java.join("com")) && split.contains(&java.join("com/co")));
            assert!(!split.contains(&java.join("jp")));
        });
    }

    #[gpui_kit::test]
    async fn changes_outside_split_and_merge_rows_without_moving_the_selection(
        cx: &mut TestAppContext,
    ) {
        let dir = nested();
        let (handle, tree) = open_nested(cx, dir.path()).await;
        let jp = dir.path().join("java/jp");
        let main = jp.join("co/taso/Main.kt");
        click(cx, handle, row_id(&main));

        let added = jp.join("notes.txt");
        fs::write(&added, "").unwrap();
        files_changed(cx, &tree, std::slice::from_ref(&added));
        assert_eq!(
            entries(cx, &tree),
            [
                "java",
                "jp",
                "co/taso",
                "app",
                "Main.kt",
                "notes.txt",
                "other.txt"
            ]
        );
        assert_eq!(selected_path(cx, &tree), Some(main.clone()));

        fs::remove_file(&added).unwrap();
        files_changed(cx, &tree, &[added]);
        assert_eq!(entries(cx, &tree), MERGED);
        assert_eq!(selected_path(cx, &tree), Some(main));
    }

    #[gpui_kit::test]
    async fn a_closed_row_follows_the_changes_below_it(cx: &mut TestAppContext) {
        let dir = project();
        let (_handle, tree) = open_loaded(cx, dir.path()).await;
        let alpha = dir.path().join("alpha");
        fs::create_dir_all(alpha.join("one/two")).unwrap();
        fs::remove_file(alpha.join("inner.txt")).unwrap();
        files_changed(cx, &tree, &[alpha.join("one"), alpha.join("inner.txt")]);
        assert_eq!(entries(cx, &tree), ["alpha/one/two", "beta.txt"]);

        fs::write(alpha.join("one/file.txt"), "").unwrap();
        files_changed(cx, &tree, &[alpha.join("one/file.txt")]);
        assert_eq!(entries(cx, &tree), ["alpha/one", "beta.txt"]);
    }

    #[gpui_kit::test]
    async fn reveal_reaches_what_is_in_and_beside_a_merged_row(cx: &mut TestAppContext) {
        let dir = nested();
        let (handle, tree) = open_loaded(cx, dir.path()).await;
        let java = dir.path().join("java");
        let file = java.join("jp/co/taso/app/x.kt");
        reveal(cx, handle, &tree, &file);
        assert_eq!(selected_path(cx, &tree), Some(file));

        // 途中の階層は、それを含む行を選ぶ。
        reveal(cx, handle, &tree, &java.join("jp"));
        assert_eq!(selected_path(cx, &tree), Some(java.join("jp/co/taso")));

        // 途中の階層に作ったばかりのものは、行が分かれるのを待って選ぶ。
        let added = java.join("jp/notes.txt");
        fs::write(&added, "").unwrap();
        cx.update(|cx| {
            tree.update(cx, |tree, cx| {
                tree.reload_around(&added, cx);
                tree.reveal(added.clone(), cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(selected_path(cx, &tree), Some(added));
        cx.read(|cx| assert!(tree.read(cx).revealing.is_none()));
    }

    #[gpui_kit::test]
    async fn arrow_keys_treat_a_merged_row_as_one_directory(cx: &mut TestAppContext) {
        let dir = nested();
        let (handle, tree) = open_nested(cx, dir.path()).await;
        let java = dir.path().join("java");
        click(cx, handle, row_id(&java.join("jp/co/taso/Main.kt")));

        press(cx, handle, "left");
        assert_eq!(selected_path(cx, &tree), Some(java.join("jp/co/taso")));
        press(cx, handle, "left");
        assert_eq!(entries(cx, &tree), ["java", "jp/co/taso", "other.txt"]);
        press(cx, handle, "left");
        assert_eq!(selected_path(cx, &tree), Some(java));
        press(cx, handle, "right");
        press(cx, handle, "right");
        assert_eq!(entries(cx, &tree), MERGED);
    }

    #[gpui_kit::test]
    async fn an_excluded_level_in_the_middle_is_shown_and_included_again(cx: &mut TestAppContext) {
        use crate::exclusions::{ExclusionStore, Exclusions};
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        let dir = nested();
        let (handle, tree) = open_nested(cx, dir.path()).await;
        let (co, taso) = (
            dir.path().join("java/jp/co"),
            dir.path().join("java/jp/co/taso"),
        );
        let exclusions = cx.new(|cx| Exclusions::new(dir.path().to_path_buf(), cx));
        cx.update(|cx| {
            exclusions.update(cx, |exclusions, cx| {
                exclusions.set_excluded(std::slice::from_ref(&co), true, cx);
            });
            tree.update(cx, |tree, cx| tree.set_exclusions(exclusions, cx));
        });
        cx.run_until_parked();
        right_click(cx, handle, &taso);
        let targets = |cx: &TestAppContext| cx.read(|cx| tree.read(cx).exclusion_targets(cx));
        assert_eq!(targets(cx), (vec![], vec![co]));

        let include = menu_item(cx, handle, "除外を解除").unwrap();
        click(cx, handle, include);
        // 除外するのは、最も深い階層。
        assert_eq!(targets(cx), (vec![taso], vec![]));
    }

    #[gpui_kit::test]
    async fn a_merged_row_shows_the_git_status_of_every_level(cx: &mut TestAppContext) {
        use crate::git::Repository;
        use crate::git::test_repo::{commit, init};
        use crate::git_state::GitState;
        let dir = init();
        fs::create_dir_all(dir.path().join("jp/co")).unwrap();
        fs::create_dir_all(dir.path().join("build/out")).unwrap();
        commit(dir.path(), "jp/gone.txt", "Add gone");
        commit(dir.path(), "jp/co/a.txt", "Add a");
        fs::write(dir.path().join(".gitignore"), "build/out/\n").unwrap();
        fs::write(dir.path().join("build/out/x"), "").unwrap();
        fs::remove_file(dir.path().join("jp/gone.txt")).unwrap();
        let (_handle, tree) = open_loaded(cx, dir.path()).await;
        let repository = Repository::discover(dir.path()).unwrap();
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.update(|cx| tree.update(cx, |tree, cx| tree.set_git(Some(state), cx)));
        cx.run_until_parked();

        cx.read(|cx| {
            let tree = tree.read(cx);
            let stage_of = |path: &str| {
                let ix = tree.rows.exact_position(&dir.path().join(path)).unwrap();
                let row = tree.rows.row(ix).unwrap();
                tree.row_status(row, cx).map(crate::git::PathStatus::stage)
            };
            // 消したファイルは jp の直下にあり、co の中には変更がない。
            assert_eq!(stage_of("jp/co"), Some(crate::git::Stage::Unstaged));
            assert_eq!(stage_of("build/out"), Some(crate::git::Stage::Ignored));
        });
    }
}

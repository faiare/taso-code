//! Git のツールウィンドウ。左にブランチとタグのツリー、中央にグラフ付きのログ、
//! 右に選んだコミットの変更ファイルと詳細を並べる。ログの上の行を選ぶと、右にコミットしていない
//! 変更を並べる。
//!
//! ブランチ・タグ・コミットの操作は右クリックメニューから行う。

mod branch_tree;
mod graph_cell;

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::resizable::{
    ResizablePanel, ResizableState, h_resizable, resizable_panel,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tree::{TreeEntry, TreeEvent, TreeState, tree};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding, MouseButton,
    ParentElement as _, Pixels, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, UniformListScrollHandle,
    Window, actions, div, prelude::FluentBuilder as _, px, uniform_list,
};

use crate::git::{
    ChangeKind, ChangedFile, Commit, CommitDetails, Comparison, HistoryTarget, PathHistory, Ref,
    RefKind, Revisions, relative_time,
};
use crate::git_menus;
use crate::git_state::{GitState, LOG_PAGE, Loaded};
use branch_tree::Node;

actions!(git_log, [SelectPrevious, SelectNext, CompareSelected]);

const CONTEXT: &str = "GitLog";

/// ログの 1 行の高さ。
const ROW_HEIGHT: f32 = 24.;

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("enter", CompareSelected, Some(CONTEXT)),
    ]);
}

pub enum GitLogEvent {
    /// 変更の一覧で選んだファイルの新旧を比べる。
    Compare(Comparison),
    /// 左右のペインの幅を変えた。
    PanesResized(LogPaneSizes),
}

impl EventEmitter<GitLogEvent> for GitLog {}

/// 左右のペインの幅。残りを中央のログが使う。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogPaneSizes {
    pub branches: Pixels,
    pub details: Pixels,
}

impl Default for LogPaneSizes {
    fn default() -> Self {
        Self {
            branches: px(200.),
            details: px(300.),
        }
    }
}

/// 左右のペインを広げても、中央のログにはこれだけ残す。
const MIN_LOG_WIDTH: Pixels = px(100.);

/// 右に出すもの。
enum Details {
    /// コミットしていない変更。
    WorkingChanges,
    /// 出すものがない（履歴が空のとき）。
    Nothing,
    Loading,
    Loaded(Box<CommitDetails>),
    Failed(SharedString),
}

/// 変更の一覧の 1 行。
enum ChangeRow {
    Heading(SharedString),
    File {
        /// 行の `ElementId`。同じファイルがステージ済みと未ステージの両方に並ぶことがある。
        id: SharedString,
        comparison: Comparison,
    },
}

/// ログの代わりに出す、1 つのファイルかディレクトリの履歴。
struct History {
    target: HistoryTarget,
    /// 読むコミットの数。
    limit: usize,
    /// 読んだときの HEAD。動いたら読み直す。
    head: Option<String>,
    /// 読み終えるまでは `None`。読み直している間は、前の結果を出しておく。
    loaded: Option<Result<PathHistory, SharedString>>,
    _task: Task<()>,
}

impl History {
    fn commits(&self) -> Option<&PathHistory> {
        self.loaded.as_ref()?.as_ref().ok()
    }
}

pub struct GitLog {
    state: Entity<GitState>,
    pane_sizes: LogPaneSizes,
    panes: Entity<ResizableState>,
    /// 最後に行とツリーを作ったときの読み込み結果。変わったら作り直す。
    shown: Option<Arc<Loaded>>,
    branch_tree: Entity<TreeState>,
    branch_filter: Entity<InputState>,
    /// 利用者が既定から開閉を切り替えたフォルダー。
    toggled: HashSet<String>,
    /// ツリーで最後に選んだ行。
    revealed: Option<SharedString>,
    text_filter: Entity<InputState>,
    /// `Some` なら、ログの代わりに出す。
    history: Option<History>,
    /// 出している行の、ログ（か履歴）での位置。絞り込んでいなければすべて。
    visible: Vec<usize>,
    selected: Option<String>,
    details: Details,
    details_task: Option<Task<()>>,
    /// 右に並べる変更の一覧。
    change_rows: Rc<Vec<ChangeRow>>,
    changes_scroll_handle: UniformListScrollHandle,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl GitLog {
    pub fn new(
        state: Entity<GitState>,
        pane_sizes: LogPaneSizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let branch_tree = cx.new(|cx| TreeState::new(cx));
        let branch_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("ブランチまたはタグ"));
        let text_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("テキストまたはハッシュ"));
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.sync(false, cx)),
            cx.subscribe(&branch_filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.sync(true, cx);
                }
            }),
            cx.subscribe(&text_filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.sync(true, cx);
                }
            }),
            cx.subscribe(&branch_tree, |this, _, event: &TreeEvent, cx| {
                let id = match event {
                    TreeEvent::Expanded(id) | TreeEvent::Collapsed(id) => id.to_string(),
                };
                // 絞り込み中はすべて開いているので、利用者の開閉として覚えない。
                let filtering = !this.branch_filter.read(cx).value().trim().is_empty();
                if !filtering && !this.toggled.remove(&id) {
                    this.toggled.insert(id);
                }
            }),
            cx.observe(&branch_tree, |this, tree, cx| {
                // ツリーは開閉や作り直しでも知らせてくるので、選んだ行が変わったときだけ移る。
                let selected = tree.read(cx).selected_item().map(|item| item.id.clone());
                if selected != this.revealed {
                    this.revealed.clone_from(&selected);
                    if let Some(id) = selected {
                        this.reveal_ref(id.as_ref(), cx);
                    }
                }
            }),
        ];
        let mut this = Self {
            state,
            pane_sizes,
            panes: cx.new(|_| ResizableState::default()),
            shown: None,
            branch_tree,
            branch_filter,
            toggled: HashSet::new(),
            revealed: None,
            text_filter,
            history: None,
            visible: Vec::new(),
            selected: None,
            details: Details::WorkingChanges,
            details_task: None,
            change_rows: Rc::default(),
            changes_scroll_handle: UniformListScrollHandle::default(),
            scroll_handle: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.sync(true, cx);
        this
    }

    /// 読み込み結果や絞り込みが変わったら、ツリーと行を作り直す。
    fn sync(&mut self, force: bool, cx: &mut Context<Self>) {
        let loaded = self.state.read(cx).loaded().clone();
        let changed = self
            .shown
            .as_ref()
            .is_none_or(|shown| !Arc::ptr_eq(shown, &loaded));
        if !changed && !force {
            cx.notify();
            return;
        }
        let branch_filter = self.branch_filter.read(cx).value().to_string();
        let items = branch_tree::build(loaded.snapshot(), &branch_filter, &self.toggled);
        self.branch_tree
            .update(cx, |tree, cx| tree.set_items(items, cx));

        // コミットが増えたか、ブランチを切り替えた。
        if let Some(history) = &self.history
            && history.head.as_deref() != loaded.snapshot().head().oid()
        {
            let (target, limit) = (history.target.clone(), history.limit);
            self.load_history(target, limit, cx);
        }

        self.shown = Some(loaded);
        let query = self.text_filter.read(cx).value().trim().to_lowercase();
        self.visible = self
            .commits()
            .iter()
            .enumerate()
            .filter(|(_, commit)| {
                query.is_empty()
                    || commit.oid().starts_with(&query)
                    || commit.subject().to_lowercase().contains(&query)
                    || commit.author().to_lowercase().contains(&query)
            })
            .map(|(ix, _)| ix)
            .collect();
        // 選んでいたコミットが消えたら、詳細も消す。
        if let Some(selected) = &self.selected
            && !self.commits().iter().any(|commit| commit.oid() == selected)
        {
            self.selected = None;
            self.details = if self.history.is_some() {
                Details::Nothing
            } else {
                Details::WorkingChanges
            };
        }
        self.rebuild_change_rows();
        cx.notify();
    }

    /// 並べるコミット。履歴を出していれば履歴の、そうでなければログのもの。
    fn commits(&self) -> &[Commit] {
        match (&self.history, &self.shown) {
            (Some(history), _) => history.commits().map_or(&[], PathHistory::commits),
            (None, Some(loaded)) => loaded.snapshot().commits(),
            (None, None) => &[],
        }
    }

    /// ログの代わりに、`target` を変えたコミットだけを並べる。
    pub fn show_history(&mut self, target: HistoryTarget, cx: &mut Context<Self>) {
        self.history = None;
        self.selected = None;
        self.details = Details::Loading;
        self.details_task = None;
        self.load_history(target, LOG_PAGE, cx);
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.sync(true, cx);
    }

    fn load_history(&mut self, target: HistoryTarget, limit: usize, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let head = state.loaded().snapshot().head().oid().map(str::to_owned);
        let read = self.state.update(cx, |state, cx| {
            state.path_history(target.clone(), limit, cx)
        });
        // 読み直しを始めたら、前の読み込みは落として結果を捨てる。
        let task = cx.spawn(async move |this, cx| {
            let result = read.await.map_err(|error| error.to_string().into());
            this.update(cx, |this, cx| {
                let Some(history) = &mut this.history else {
                    return;
                };
                let first = history.loaded.is_none();
                history.loaded = Some(result);
                this.sync(true, cx);
                if this.selected.is_none() {
                    this.details = Details::Nothing;
                    this.rebuild_change_rows();
                    if first {
                        this.select_row(0, cx);
                    }
                }
            })
            .ok();
        });
        let loaded = self.history.take().and_then(|history| history.loaded);
        self.history = Some(History {
            target,
            limit,
            head,
            loaded,
            _task: task,
        });
    }

    /// 履歴を閉じて、ログに戻る。選んでいたコミットがログにもあれば、選んだままにする。
    fn close_history(&mut self, cx: &mut Context<Self>) {
        self.history = None;
        self.sync(true, cx);
        if self.selected.is_none() {
            self.select_working_changes(cx);
        } else if let Some(row) = self.selected_row() {
            self.scroll_handle
                .scroll_to_item(row, ScrollStrategy::Center);
        }
    }

    /// 履歴で選んでいるコミットの、対象のファイルの比較を開く。
    fn compare_selected(
        &mut self,
        _: &CompareSelected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 絞り込みの入力欄などで打った Enter では開かない。
        if self.focus_handle.is_focused(window) {
            self.compare_history(cx);
        } else {
            cx.propagate();
        }
    }

    /// 対象がディレクトリなら、どのファイルかを決められないので、右の一覧から選んでもらう。
    fn compare_history(&mut self, cx: &mut Context<Self>) {
        let Some(history) = self.history.as_ref().filter(|h| !h.target.is_dir()) else {
            return;
        };
        let Some((commits, oid)) = history.commits().zip(self.selected.as_deref()) else {
            return;
        };
        let commit = commits.commits().iter().find(|commit| commit.oid() == oid);
        if let Some((commit, file)) = commit.zip(commits.files(oid).first()) {
            let revisions = Revisions::Commit {
                oid: oid.to_owned(),
                parent: commit.parents().first().cloned(),
            };
            cx.emit(GitLogEvent::Compare(Comparison::new(
                revisions,
                file.clone(),
            )));
        }
    }

    fn is_filtering_commits(&self, cx: &App) -> bool {
        !self.text_filter.read(cx).value().trim().is_empty()
    }

    fn loaded(&self) -> Arc<Loaded> {
        self.shown.clone().unwrap_or_default()
    }

    /// 右に出しているものに合わせて、変更の一覧の行を作り直す。
    fn rebuild_change_rows(&mut self) {
        let mut rows = Vec::new();
        let mut section = |key: &str, title: &str, revisions: &Revisions, files: &[ChangedFile]| {
            rows.push(ChangeRow::Heading(
                format!("{title}（{}）", files.len()).into(),
            ));
            rows.extend(files.iter().map(|file| ChangeRow::File {
                id: format!("change:{key}:{}", file.path()).into(),
                comparison: Comparison::new(revisions.clone(), file.clone()),
            }));
        };
        match &self.details {
            Details::WorkingChanges => {
                let loaded = self.loaded();
                let changes = loaded.snapshot().changes();
                if !changes.staged().is_empty() {
                    section(
                        "staged",
                        "ステージ済み",
                        &Revisions::Staged,
                        changes.staged(),
                    );
                }
                if !changes.unstaged().is_empty() {
                    section(
                        "unstaged",
                        "ステージしていない変更",
                        &Revisions::Unstaged,
                        changes.unstaged(),
                    );
                }
            }
            Details::Loaded(details) => {
                let revisions = Revisions::Commit {
                    oid: details.oid().to_owned(),
                    parent: details.parents().first().cloned(),
                };
                let mut others = true;
                if let Some(history) = &self.history
                    && let Some(commits) = history.commits()
                {
                    let title = if history.target.is_dir() {
                        "このディレクトリの変更"
                    } else {
                        "このファイルの変更"
                    };
                    let files = commits.files(details.oid());
                    section("history", title, &revisions, files);
                    // ほかに変わったファイルがなければ、同じ一覧を繰り返さない。
                    others = details.changes().len() > files.len();
                }
                if others {
                    section(
                        "commit",
                        "変更されたファイル",
                        &revisions,
                        details.changes(),
                    );
                }
            }
            Details::Nothing | Details::Loading | Details::Failed(_) => {}
        }
        self.change_rows = Rc::new(rows);
    }

    /// コミットの代わりに、コミットしていない変更を右に出す。
    fn select_working_changes(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.details = Details::WorkingChanges;
        self.details_task = None;
        self.show_change_rows();
        cx.notify();
    }

    /// 右に出すものを切り替えた後に、一覧を先頭から出す。
    fn show_change_rows(&mut self) {
        self.rebuild_change_rows();
        self.changes_scroll_handle
            .scroll_to_item(0, ScrollStrategy::Top);
    }

    /// `oid` のコミットを選び、詳細を読む。
    fn select(&mut self, oid: String, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(oid.as_str()) {
            return;
        }
        self.selected = Some(oid.clone());
        self.details = Details::Loading;
        let task = self
            .state
            .update(cx, |state, cx| state.commit_details(oid.clone(), cx));
        self.details_task = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                // 読んでいる間にほかのコミットを選んでいたら捨てる。
                if this.selected.as_deref() != Some(oid.as_str()) {
                    return;
                }
                this.details = match result {
                    Ok(details) => Details::Loaded(Box::new(details)),
                    Err(error) => Details::Failed(error.to_string().into()),
                };
                this.show_change_rows();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 出している行のうち、選んでいるものの位置。
    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        let commits = self.commits();
        self.visible
            .iter()
            .position(|ix| commits[*ix].oid() == selected)
    }

    fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(ix) = self.visible.get(row) else {
            return;
        };
        self.select(self.commits()[*ix].oid().to_owned(), cx);
        self.scroll_handle
            .scroll_to_item(row, ScrollStrategy::Nearest);
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected_row().map_or(0, |row| row.saturating_sub(1));
        self.select_row(row, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let row = self
            .selected_row()
            .map_or(0, |row| (row + 1).min(self.visible.len().saturating_sub(1)));
        self.select_row(row, cx);
    }

    /// ツリーで選んだブランチ・タグの指すコミットへ移る。
    fn reveal_ref(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(loaded) = self.shown.clone() else {
            return;
        };
        let snapshot = loaded.snapshot();
        let oid = match branch_tree::node(id) {
            Node::Head => snapshot.head().oid().map(str::to_owned),
            Node::Ref { kind, name } => snapshot
                .refs()
                .iter()
                .find(|r| r.kind() == kind && r.name() == name)
                .map(|r| r.oid().to_owned()),
            Node::Folder => None,
        };
        let Some(oid) = oid else { return };
        if self.selected.as_deref() == Some(oid.as_str()) {
            return;
        }
        let commits = self.commits();
        if let Some(row) = self.visible.iter().position(|ix| commits[*ix].oid() == oid) {
            self.select_row(row, cx);
        }
    }

    fn render_branches(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.loaded();
        let current = loaded.snapshot().head().branch().map(str::to_owned);
        let menu_state = self.state.clone();
        let theme = cx.theme();
        let (muted, current_color) = (theme.muted_foreground, theme.warning);
        v_flex()
            .size_full()
            .child(
                div().p_1().child(
                    Input::new(&self.branch_filter)
                        .small()
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    tree(&self.branch_tree, move |ix, entry, _, _, _| {
                        render_branch_row(ix, entry, current.as_deref(), muted, current_color)
                    })
                    .context_menu(move |_, entry, menu, _, cx| {
                        let loaded = menu_state.read(cx).loaded().clone();
                        match ref_for_node(&loaded, &branch_tree::node(&entry.item().id)) {
                            Some(r) => git_menus::ref_menu(menu, &menu_state, &r, cx),
                            None => menu,
                        }
                    }),
                ),
            )
    }

    fn render_log(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let busy = state.running().is_some();
        let loading = state.is_loading();
        let history_error = self.history.as_ref().and_then(|history| {
            history
                .loaded
                .as_ref()?
                .as_ref()
                .err()
                .map(ToString::to_string)
        });
        let load_error = state.load_error().map(str::to_owned).or(history_error);
        let muted = cx.theme().muted_foreground;
        let loaded = self.loaded();
        let more = self.history.as_ref().map_or_else(
            || loaded.snapshot().truncated(),
            |history| history.commits().is_some_and(PathHistory::truncated),
        );
        let truncated = more && !self.is_filtering_commits(cx);
        let row_count = self.visible.len() + usize::from(truncated);

        let toolbar = h_flex()
            .gap_1()
            .p_1()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.text_filter)
                        .small()
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .child(
                Button::new("refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .tooltip("再読み込み")
                    .loading(loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, GitState::refresh);
                    })),
            )
            .child(
                Button::new("fetch")
                    .ghost()
                    .small()
                    .icon(IconName::CloudDownload)
                    .tooltip("フェッチ")
                    .disabled(busy || loaded.snapshot().remotes().is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| {
                            state.run(crate::git::Operation::Fetch, cx);
                        });
                    })),
            );

        let body: AnyElement = if let Some(error) = load_error {
            message(error, cx.theme().danger).into_any_element()
        } else if self.visible.is_empty() {
            message(self.empty_message(loading, cx), muted).into_any_element()
        } else {
            div()
                .id("git-log")
                .role(Role::List)
                .size_full()
                .child(
                    uniform_list(
                        "git-log-rows",
                        row_count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            this.render_rows(range, cx)
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.scroll_handle),
                )
                .vertical_scrollbar(&self.scroll_handle)
                .into_any_element()
        };

        v_flex()
            .size_full()
            .child(toolbar)
            .child(match &self.history {
                Some(history) => Self::render_history_bar(&history.target, cx),
                None => self.render_working_changes_row(cx).into_any_element(),
            })
            .child(div().flex_1().min_h_0().child(body))
    }

    /// 並べるコミットがないときのお知らせ。
    fn empty_message(&self, loading: bool, cx: &App) -> &'static str {
        let loading = self
            .history
            .as_ref()
            .map_or(loading, |history| history.loaded.is_none());
        if self.commits().is_empty() && loading {
            "読み込んでいます…"
        } else if self.is_filtering_commits(cx) {
            "一致するコミットはありません"
        } else if self.history.is_some() {
            "今のブランチに、これを変えたコミットはありません"
        } else {
            "コミットはまだありません"
        }
    }

    /// 何の履歴を出しているかと、ログに戻るボタン。
    fn render_history_bar(target: &HistoryTarget, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .h(px(ROW_HEIGHT))
            .gap_1()
            .pl_2()
            .pr_1()
            .bg(theme.muted)
            .text_sm()
            .child(
                Icon::new(IconName::RotateCcwClock)
                    .small()
                    .text_color(theme.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{} の履歴", target.path())),
            )
            .child(
                Button::new("close-history")
                    .ghost()
                    .xsmall()
                    .icon(gpui_kit::component::IconName::Close)
                    .tooltip("すべてのコミットに戻る")
                    .on_click(cx.listener(|this, _, _, cx| this.close_history(cx))),
            )
            .into_any_element()
    }

    /// ログの上に固定した、コミットしていない変更の行。
    fn render_working_changes_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.loaded();
        let changes = loaded.snapshot().changes();
        let selected = matches!(self.details, Details::WorkingChanges);
        let summary = match (changes.staged().len(), changes.unstaged().len()) {
            (0, 0) => "なし".to_owned(),
            (staged, unstaged) => format!("ステージ済み {staged}、未ステージ {unstaged}"),
        };
        ListItem::new("working-changes")
            .flex_none()
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .px_2()
            .rounded_none()
            .text_sm()
            .selected(selected)
            .role(Role::ListItem)
            .accessibility_label("コミットしていない変更")
            .aria_selected(selected)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_none().child("コミットしていない変更"))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.focus_handle.focus(window, cx);
                this.select_working_changes(cx);
            }))
    }

    /// 変更の一覧。数が多くてもよいように、画面に入っている分だけを描く。
    fn render_change_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("changed-files")
            .role(Role::List)
            .flex_1()
            .min_h_0()
            .p_1()
            .child(
                uniform_list(
                    "changed-file-rows",
                    self.change_rows.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        let rows = this.change_rows.clone();
                        rows[range]
                            .iter()
                            .map(|row| match row {
                                ChangeRow::Heading(title) => render_change_heading(title, cx),
                                ChangeRow::File { id, comparison } => {
                                    render_changed_file(id, comparison, cx)
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(&self.changes_scroll_handle),
            )
            .vertical_scrollbar(&self.changes_scroll_handle)
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let loaded = self.loaded();
        // 間のコミットを抜くと、線がつながらない。
        let show_graph = self.history.is_none() && !self.is_filtering_commits(cx);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
            });
        range
            .map(|row| match self.visible.get(row) {
                Some(&ix) => self.render_row(&loaded, ix, show_graph, now, cx),
                None => Self::render_load_more(cx),
            })
            .collect()
    }

    fn render_row(
        &self,
        loaded: &Arc<Loaded>,
        ix: usize,
        show_graph: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let commit = &self.commits()[ix];
        let oid = commit.oid().to_owned();
        let is_head = loaded.snapshot().head().oid() == Some(commit.oid());
        let selected = self.selected.as_deref() == Some(commit.oid());
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        // マージコミットは目立たせない。
        let subject_color = if commit.is_merge() {
            muted
        } else {
            theme.foreground
        };
        let current = loaded.snapshot().head().branch();
        let labels: Vec<AnyElement> = loaded
            .refs_at(commit.oid())
            .map(|r| ref_label(r, current, cx))
            .collect();
        let menu_state = self.state.clone();
        let menu_oid = oid.clone();
        let select_oid = oid.clone();

        let cells = h_flex()
            .size_full()
            .gap_2()
            .when(show_graph, |row| {
                row.child(graph_cell::graph_cell(loaded.clone(), ix, is_head, px(ROW_HEIGHT), cx))
            })
            .when(!show_graph, gpui_kit::Styled::pl_2)
            // 狭いときは件名を残し、ブランチ名の方を縮める。
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .truncate()
                    .text_color(subject_color)
                    .child(commit.subject().to_owned()),
            )
            .when(!labels.is_empty(), |row| {
                row.child(
                    h_flex()
                        .flex_shrink(1.)
                        .min_w_0()
                        .overflow_hidden()
                        .gap_2()
                        .children(labels),
                )
            })
            .child(
                div()
                    .flex_none()
                    .w(px(88.))
                    .truncate()
                    .text_color(muted)
                    .child(relative_time(now, commit.timestamp(), commit.date())),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(96.))
                    .truncate()
                    .text_color(muted)
                    .child(commit.author().to_owned()),
            );

        ListItem::new(ElementId::Name(oid.clone().into()))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_0()
            .pr_2()
            .rounded_none()
            .text_sm()
            .selected(selected)
            .role(Role::ListItem)
            .accessibility_label(commit.subject().to_owned())
            .aria_selected(selected)
            .child(cells)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.select(select_oid.clone(), cx)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus_handle.focus(window, cx);
                this.select(oid.clone(), cx);
                if event.click_count() == 2 {
                    this.compare_history(cx);
                }
            }))
            .context_menu(move |menu, window, cx| {
                git_menus::commit_menu(menu, &menu_state, &menu_oid, window, cx)
            })
            .into_any_element()
    }

    fn render_load_more(cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .id("load-more")
            .h(px(ROW_HEIGHT))
            .justify_center()
            .child(
                Button::new("load-more-button")
                    .ghost()
                    .xsmall()
                    .label("さらに読み込む")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(history) = &this.history {
                            let (target, limit) = (history.target.clone(), history.limit);
                            this.load_history(target, limit + LOG_PAGE, cx);
                        } else {
                            this.state.update(cx, GitState::load_more);
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let details = match &self.details {
            Details::WorkingChanges if self.change_rows.is_empty() => {
                return message("コミットしていない変更はありません", muted).into_any_element();
            }
            Details::WorkingChanges => {
                return v_flex()
                    .size_full()
                    .child(self.render_change_list(cx))
                    .into_any_element();
            }
            Details::Nothing => return div().into_any_element(),
            Details::Loading => return message("読み込んでいます…", muted).into_any_element(),
            Details::Failed(error) => {
                return message(error.clone(), cx.theme().danger).into_any_element();
            }
            Details::Loaded(details) => details,
        };
        let loaded = self.loaded();
        let current = loaded.snapshot().head().branch();
        let labels: Vec<AnyElement> = loaded
            .refs_at(details.oid())
            .map(|r| ref_label(r, current, cx))
            .collect();
        let (subject, body) = details
            .message()
            .split_once('\n')
            .map_or((details.message(), ""), |(subject, body)| {
                (subject, body.trim())
            });

        let info = v_flex()
            .id("commit-info")
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .overflow_y_scrollbar()
            .child(div().text_sm().font_semibold().child(subject.to_owned()))
            .when(!body.is_empty(), |this| {
                this.child(div().text_sm().whitespace_normal().child(body.to_owned()))
            })
            .child(
                v_flex()
                    .gap_0p5()
                    .text_xs()
                    .text_color(muted)
                    .child(details.oid().to_owned())
                    .child(format!("{}  {}", details.author(), details.author_date()))
                    .when(details.committer() != details.author(), |this| {
                        this.child(format!(
                            "コミット: {}  {}",
                            details.committer(),
                            details.commit_date()
                        ))
                    }),
            )
            .when(!labels.is_empty(), |this| {
                this.child(h_flex().flex_wrap().gap_1().children(labels))
            });

        v_flex()
            .size_full()
            .child(self.render_change_list(cx))
            .child(info)
            .into_any_element()
    }
}

impl Focusable for GitLog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GitLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let LogPaneSizes { branches, details } = self.pane_sizes;
        // 左右のペインは、ウィンドウの大きさが変わっても利用者の決めた幅のままにする。
        // 収まらないときだけ、部品に縮めさせる。
        let available = self.panes.read(cx).container_size();
        let fits = available == px(0.) || branches + details + MIN_LOG_WIDTH <= available;
        let this = cx.entity().downgrade();
        div()
            .id("git-log-window")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::compare_selected))
            .size_full()
            .child(
                h_resizable("git-log-panes")
                    .with_state(&self.panes)
                    .on_resize(move |panes, _, cx| {
                        let &[branches, _, details] = panes.read(cx).sizes().as_slice() else {
                            return;
                        };
                        this.update(cx, |this, cx| {
                            this.pane_sizes = LogPaneSizes { branches, details };
                            cx.emit(GitLogEvent::PanesResized(this.pane_sizes));
                            cx.notify();
                        })
                        .ok();
                    })
                    .child(
                        resizable_panel()
                            .size(branches)
                            .when(fits, ResizablePanel::fixed)
                            .size_range(px(120.)..px(480.))
                            .child(
                                div()
                                    .size_full()
                                    .border_r_1()
                                    .border_color(border)
                                    .child(self.render_branches(cx)),
                            ),
                    )
                    .child(
                        resizable_panel()
                            .size_range(MIN_LOG_WIDTH..Pixels::MAX)
                            .child(self.render_log(cx)),
                    )
                    .child(
                        resizable_panel()
                            .size(details)
                            .when(fits, ResizablePanel::fixed)
                            .size_range(px(200.)..px(720.))
                            .child(
                                div()
                                    .size_full()
                                    .border_l_1()
                                    .border_color(border)
                                    .child(self.render_details(cx)),
                            ),
                    ),
            )
    }
}

/// 変更の一覧の見出し。
fn render_change_heading(title: &SharedString, cx: &App) -> AnyElement {
    h_flex()
        .h(px(ROW_HEIGHT))
        .px_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(title.clone())
        .into_any_element()
}

/// 変更の一覧の、ファイルの行。クリックか右クリックメニューで、新旧の比較を開く。
fn render_changed_file(
    id: &SharedString,
    comparison: &Comparison,
    cx: &Context<GitLog>,
) -> AnyElement {
    let file = comparison.file();
    let clicked = comparison.clone();
    let from_menu = comparison.clone();
    let this = cx.entity().downgrade();
    let (dir, name) = file.dir_and_name();
    ListItem::new(ElementId::Name(id.clone()))
        .h(px(ROW_HEIGHT))
        .w_full()
        .py_0()
        .px_1()
        .text_sm()
        .role(Role::ListItem)
        .accessibility_label(file.path().to_owned())
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .w_3()
                        .text_color(change_color(file.kind(), cx))
                        .child(file.kind().letter()),
                )
                .child(div().flex_none().child(name.to_owned()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(match file.old_path() {
                            Some(old) => format!("{dir}  ← {old}"),
                            None => dir.to_owned(),
                        }),
                ),
        )
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(GitLogEvent::Compare(clicked.clone()));
        }))
        .context_menu(move |menu, _, _| {
            let this = this.clone();
            let comparison = from_menu.clone();
            menu.item(
                PopupMenuItem::new("変更前と比較").on_click(move |_, _, cx| {
                    this.update(cx, |_, cx| {
                        cx.emit(GitLogEvent::Compare(comparison.clone()));
                    })
                    .ok();
                }),
            )
        })
        .into_any_element()
}

/// ツリーの 1 行。
fn render_branch_row(
    ix: usize,
    entry: &TreeEntry,
    current: Option<&str>,
    muted: gpui_kit::Hsla,
    current_color: gpui_kit::Hsla,
) -> ListItem {
    let item = entry.item();
    let node = branch_tree::node(&item.id);
    let is_current = matches!(
        &node,
        Node::Ref { kind: RefKind::LocalBranch, name } if Some(name.as_str()) == current
    );
    let (icon, color) = match &node {
        Node::Head => (None, muted),
        Node::Folder if entry.depth() == 0 => (None, muted),
        Node::Folder => (
            Some(if entry.is_expanded() {
                IconName::FolderOpen
            } else {
                IconName::Folder
            }),
            muted,
        ),
        Node::Ref {
            kind: RefKind::Tag, ..
        } => (Some(IconName::Tag), muted),
        Node::Ref { .. } if is_current => (Some(IconName::Tag), current_color),
        Node::Ref { .. } => (Some(IconName::GitBranch), muted),
    };
    let chevron = item.is_folder().then(|| {
        if entry.is_expanded() {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        }
    });
    #[allow(clippy::cast_precision_loss)]
    let indent = px(4. + 14. * entry.depth() as f32);
    ListItem::new(ix).h_6().py_0().pl(indent).text_sm().child(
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
            .children(icon.map(|icon| Icon::new(icon).small().text_color(color)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(is_current || node == Node::Head, |this| {
                        this.font_semibold()
                    })
                    .child(item.label.clone()),
            ),
    )
}

/// ツリーの行が表すブランチ・タグ。HEAD なら今のブランチ。
fn ref_for_node(loaded: &Loaded, node: &Node) -> Option<Ref> {
    let snapshot = loaded.snapshot();
    match node {
        Node::Head => snapshot
            .head()
            .branch()
            .and_then(|name| snapshot.local_branch(name))
            .cloned(),
        Node::Ref { kind, name } => snapshot
            .refs()
            .iter()
            .find(|r| r.kind() == *kind && r.name() == name)
            .cloned(),
        Node::Folder => None,
    }
}

/// コミットの横に添える、ブランチ・タグの名前。
fn ref_label(r: &Ref, current: Option<&str>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let is_current = r.kind() == RefKind::LocalBranch && current == Some(r.name());
    let (icon, color) = match r.kind() {
        RefKind::LocalBranch if is_current => (IconName::Tag, theme.warning),
        RefKind::LocalBranch => (IconName::GitBranch, theme.success),
        RefKind::RemoteBranch => (IconName::GitBranch, theme.info),
        RefKind::Tag => (IconName::Tag, theme.muted_foreground),
    };
    h_flex()
        .flex_shrink_0()
        .max_w(px(180.))
        .gap_0p5()
        .text_xs()
        .text_color(color)
        .child(Icon::new(icon).xsmall())
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(is_current, gpui_kit::component::StyledExt::font_semibold)
                .child(r.name().to_owned()),
        )
        .into_any_element()
}

fn change_color(kind: ChangeKind, cx: &App) -> gpui_kit::Hsla {
    let theme = cx.theme();
    match kind {
        ChangeKind::Added | ChangeKind::Copied => theme.success,
        ChangeKind::Deleted | ChangeKind::Unmerged => theme.danger,
        ChangeKind::Untracked => theme.muted_foreground,
        ChangeKind::Renamed | ChangeKind::Other => theme.info,
        ChangeKind::Modified => theme.link,
    }
}

/// 枠の中央に出すお知らせ。
fn message(text: impl Into<SharedString>, color: gpui_kit::Hsla) -> impl IntoElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .p_4()
        .text_sm()
        .text_color(color)
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, MouseButton, TestAppContext,
        WindowBounds, WindowOptions, point, px, size,
    };

    use super::{GitLog, GitLogEvent, LogPaneSizes};
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{ChangeKind, Comparison, HistoryTarget, Repository, Revisions};
    use crate::git_state::GitState;

    /// `dir` のリポジトリを読み込んだ `GitLog` のウィンドウを開く。
    async fn open(
        cx: &mut TestAppContext,
        dir: &std::path::Path,
    ) -> (AnyWindowHandle, Entity<GitLog>) {
        cx.update(gpui_kit::init);
        cx.update(super::init);
        let repository = Repository::discover(dir).unwrap();
        let (handle, log) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(1200.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |window, cx| {
                        let state = cx.new(|cx| GitState::new(repository, cx));
                        cx.new(|cx| GitLog::new(state, LogPaneSizes::default(), window, cx))
                    },
                )
            })
            .await
            .expect("open test window");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
        (handle, log)
    }

    fn selected(cx: &mut TestAppContext, log: &Entity<GitLog>) -> Option<String> {
        cx.update(|cx| log.read(cx).selected.clone())
    }

    fn oid_of(cx: &mut TestAppContext, log: &Entity<GitLog>, subject: &str) -> String {
        cx.update(|cx| {
            let loaded = log.read(cx).loaded();
            loaded
                .snapshot()
                .commits()
                .iter()
                .find(|commit| commit.subject() == subject)
                .map(|commit| commit.oid().to_owned())
                .unwrap()
        })
    }

    #[gpui_kit::test]
    async fn shows_a_row_for_each_commit(cx: &mut TestAppContext) {
        let dir = init();
        commit(dir.path(), "a.txt", "Second");
        let (handle, _log) = open(cx, dir.path()).await;

        cx.update_window(handle, |_, window, _| {
            assert!(window.try_find_by_label("Initial commit").is_some());
            assert!(window.try_find_by_label("Second").is_some());
            assert!(window.try_find_by_label("Missing").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn clicking_a_row_shows_its_changes_and_message(cx: &mut TestAppContext) {
        let dir = init();
        commit(dir.path(), "a.txt", "Second");
        let (handle, log) = open(cx, dir.path()).await;
        let oid = oid_of(cx, &log, "Second");

        cx.update_window(handle, |_, window, cx| {
            window.click(oid.clone(), cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(selected(cx, &log), Some(oid.clone()));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(oid.clone()).selected(), Some(true));
        })
        .unwrap();
        cx.update(|cx| {
            let log = log.read(cx);
            let super::Details::Loaded(details) = &log.details else {
                panic!("details not loaded");
            };
            assert_eq!(details.oid(), oid);
            assert_eq!(details.message().trim(), "Second");
            assert_eq!(details.changes().len(), 1);
            assert_eq!(details.changes()[0].path(), "a.txt");
        });
    }

    #[gpui_kit::test]
    async fn typing_in_the_text_filter_narrows_the_rows(cx: &mut TestAppContext) {
        let dir = init();
        commit(dir.path(), "a.txt", "Second");
        commit(dir.path(), "b.txt", "Third");
        let (handle, log) = open(cx, dir.path()).await;
        let filter = cx.update(|cx| log.read(cx).text_filter.clone());

        cx.update_window(handle, |_, window, cx| {
            filter.update(cx, |filter, cx| filter.focus(window, cx));
            window.input("Second", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find_by_label("Second").is_some());
            assert!(window.try_find_by_label("Third").is_none());
            assert!(window.try_find_by_label("Initial commit").is_none());
        })
        .unwrap();
        assert_eq!(cx.update(|cx| log.read(cx).visible.len()), 1);
    }

    #[gpui_kit::test]
    async fn the_down_key_moves_the_selection_to_the_next_commit(cx: &mut TestAppContext) {
        let dir = init();
        commit(dir.path(), "a.txt", "Second");
        commit(dir.path(), "b.txt", "Third");
        let (handle, log) = open(cx, dir.path()).await;
        let third = oid_of(cx, &log, "Third");
        let second = oid_of(cx, &log, "Second");
        let initial = oid_of(cx, &log, "Initial commit");

        // 新しい順に Third, Second, Initial commit。
        cx.update_window(handle, |_, window, cx| window.click(third.clone(), cx))
            .unwrap();
        assert_eq!(selected(cx, &log), Some(third));

        cx.update_window(handle, |_, window, cx| window.press("down", cx))
            .unwrap();
        assert_eq!(selected(cx, &log), Some(second.clone()));

        cx.update_window(handle, |_, window, cx| window.press("down", cx))
            .unwrap();
        assert_eq!(selected(cx, &log), Some(initial.clone()));

        // 末尾では動かない。
        cx.update_window(handle, |_, window, cx| window.press("down", cx))
            .unwrap();
        assert_eq!(selected(cx, &log), Some(initial));

        cx.update_window(handle, |_, window, cx| window.press("up", cx))
            .unwrap();
        assert_eq!(selected(cx, &log), Some(second));
    }

    /// `README.md` をステージした後にさらに書き換えた、追跡していないファイルもあるリポジトリ。
    fn changed_repo() -> tempfile::TempDir {
        let dir = init();
        std::fs::write(dir.path().join("README.md"), "staged\n").unwrap();
        git(dir.path(), &["add", "README.md"]);
        std::fs::write(dir.path().join("README.md"), "work\n").unwrap();
        std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
        dir
    }

    /// `log` が出した比較を集める。
    fn comparisons(cx: &mut TestAppContext, log: &Entity<GitLog>) -> Rc<RefCell<Vec<Comparison>>> {
        let events = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(log, move |_, event: &GitLogEvent, _| match event {
                GitLogEvent::Compare(comparison) => events.borrow_mut().push(comparison.clone()),
                GitLogEvent::PanesResized(_) => {}
            })
            .detach();
        });
        events
    }

    fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
        let id = ElementId::Name(id.to_owned().into());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn has(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> bool {
        let id = ElementId::Name(id.to_owned().into());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    fn target(comparison: &Comparison) -> (&Revisions, ChangeKind, &str) {
        (
            comparison.revisions(),
            comparison.file().kind(),
            comparison.file().path(),
        )
    }

    #[gpui_kit::test]
    async fn uncommitted_changes_are_listed_at_first(cx: &mut TestAppContext) {
        let dir = changed_repo();
        let (handle, log) = open(cx, dir.path()).await;

        assert_eq!(selected(cx, &log), None);
        assert!(has(cx, handle, "change:staged:README.md"));
        assert!(has(cx, handle, "change:unstaged:README.md"));
        assert!(has(cx, handle, "change:unstaged:new.txt"));
        assert!(!has(cx, handle, "change:staged:new.txt"));
    }

    #[gpui_kit::test]
    async fn clicking_a_changed_file_asks_to_compare_that_side(cx: &mut TestAppContext) {
        let dir = changed_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);

        click(cx, handle, "change:staged:README.md");
        click(cx, handle, "change:unstaged:README.md");
        click(cx, handle, "change:unstaged:new.txt");

        let events = events.borrow();
        assert_eq!(
            events.iter().map(target).collect::<Vec<_>>(),
            [
                (&Revisions::Staged, ChangeKind::Modified, "README.md"),
                (&Revisions::Unstaged, ChangeKind::Modified, "README.md"),
                (&Revisions::Unstaged, ChangeKind::Untracked, "new.txt"),
            ]
        );
    }

    #[gpui_kit::test]
    async fn the_context_menu_of_a_staged_file_asks_to_compare_it(cx: &mut TestAppContext) {
        let dir = changed_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.right_click(ElementId::Name("change:staged:README.md".into()), cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let item = window.find_by_label("変更前と比較").bounds().center();
            window.pointer_down(item, MouseButton::Left, cx);
            window.pointer_up(item, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(
            events.borrow().iter().map(target).collect::<Vec<_>>(),
            [(&Revisions::Staged, ChangeKind::Modified, "README.md")]
        );
    }

    #[gpui_kit::test]
    async fn the_working_changes_row_returns_from_a_commit(cx: &mut TestAppContext) {
        let dir = changed_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);
        let oid = oid_of(cx, &log, "Initial commit");

        click(cx, handle, &oid);
        assert!(has(cx, handle, "change:commit:README.md"));
        assert!(!has(cx, handle, "change:staged:README.md"));
        click(cx, handle, "change:commit:README.md");

        click(cx, handle, "working-changes");
        assert_eq!(selected(cx, &log), None);
        assert!(has(cx, handle, "change:staged:README.md"));
        assert!(!has(cx, handle, "change:commit:README.md"));

        let events = events.borrow();
        assert_eq!(
            events.iter().map(target).collect::<Vec<_>>(),
            [(
                &Revisions::Commit { oid, parent: None },
                ChangeKind::Added,
                "README.md"
            )]
        );
    }

    /// `old.txt` を作り、無関係な変更を挟んで `new.txt` に名前を変え、書き換えたリポジトリ。
    fn history_repo() -> tempfile::TempDir {
        let dir = init();
        commit(dir.path(), "old.txt", "Add old");
        commit(dir.path(), "other.txt", "Unrelated");
        git(dir.path(), &["mv", "old.txt", "new.txt"]);
        git(dir.path(), &["commit", "-q", "-m", "Rename to new"]);
        commit(dir.path(), "new.txt", "Change new");
        dir
    }

    fn show_history(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        log: &Entity<GitLog>,
        path: &str,
        is_dir: bool,
    ) {
        let target = HistoryTarget::new(path, is_dir);
        cx.update(|cx| log.update(cx, |log, cx| log.show_history(target, cx)));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    /// 並んでいるコミットの件名。
    fn shown_subjects(cx: &mut TestAppContext, log: &Entity<GitLog>) -> Vec<String> {
        cx.read(|cx| {
            let log = log.read(cx);
            log.visible
                .iter()
                .map(|ix| log.commits()[*ix].subject().to_owned())
                .collect()
        })
    }

    /// 右の一覧のファイルの行の ID。
    fn change_ids(cx: &mut TestAppContext, log: &Entity<GitLog>) -> Vec<String> {
        cx.read(|cx| {
            log.read(cx)
                .change_rows
                .iter()
                .filter_map(|row| match row {
                    super::ChangeRow::File { id, .. } => Some(id.to_string()),
                    super::ChangeRow::Heading(_) => None,
                })
                .collect()
        })
    }

    /// フォーカスをログの一覧に置いて、`key` を押す。
    fn press_in_log(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        log: &Entity<GitLog>,
        key: &str,
    ) {
        cx.update_window(handle, |_, window, cx| {
            let focus = log.read(cx).focus_handle.clone();
            focus.focus(window, cx);
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn history_lists_only_the_commits_of_the_file_and_selects_the_newest(
        cx: &mut TestAppContext,
    ) {
        let dir = history_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let newest = oid_of(cx, &log, "Change new");

        show_history(cx, handle, &log, "new.txt", false);

        assert_eq!(
            shown_subjects(cx, &log),
            ["Change new", "Rename to new", "Add old"]
        );
        assert_eq!(selected(cx, &log), Some(newest));
        assert!(has(cx, handle, "close-history"));
        assert!(!has(cx, handle, "working-changes"));
        // ほかに変わったファイルがなければ、同じ一覧を繰り返さない。
        assert_eq!(change_ids(cx, &log), ["change:history:new.txt"]);
    }

    #[gpui_kit::test]
    async fn history_puts_the_target_first_and_keeps_the_other_changes(cx: &mut TestAppContext) {
        let dir = init();
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "b\n").unwrap();
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "Both"]);
        let (handle, log) = open(cx, dir.path()).await;

        show_history(cx, handle, &log, "b.txt", false);

        assert_eq!(
            change_ids(cx, &log),
            [
                "change:history:b.txt",
                "change:commit:a.txt",
                "change:commit:b.txt"
            ]
        );
    }

    #[gpui_kit::test]
    async fn enter_in_the_history_compares_the_file_by_its_path_of_that_time(
        cx: &mut TestAppContext,
    ) {
        let dir = history_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);
        show_history(cx, handle, &log, "new.txt", false);

        press_in_log(cx, handle, &log, "down");
        press_in_log(cx, handle, &log, "enter");
        press_in_log(cx, handle, &log, "down");
        press_in_log(cx, handle, &log, "enter");

        let events = events.borrow();
        let compared: Vec<_> = events
            .iter()
            .map(|comparison| (comparison.file().old_path(), comparison.file().path()))
            .collect();
        assert_eq!(compared, [(Some("old.txt"), "new.txt"), (None, "old.txt")]);
        assert!(events.iter().all(|comparison| matches!(
            comparison.revisions(),
            Revisions::Commit {
                parent: Some(_),
                ..
            }
        )));
    }

    #[gpui_kit::test]
    async fn enter_does_not_compare_in_the_history_of_a_directory(cx: &mut TestAppContext) {
        let dir = init();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        commit(dir.path(), "d/a.txt", "Add a");
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);
        show_history(cx, handle, &log, "d", true);
        assert_eq!(shown_subjects(cx, &log), ["Add a"]);

        press_in_log(cx, handle, &log, "enter");

        assert!(events.borrow().is_empty());
        // 代わりに、右の一覧から選んで比べられる。
        click(cx, handle, "change:history:d/a.txt");
        assert_eq!(events.borrow()[0].file().path(), "d/a.txt");
    }

    #[gpui_kit::test]
    async fn closing_the_history_returns_to_the_log_keeping_the_selected_commit(
        cx: &mut TestAppContext,
    ) {
        let dir = history_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let renamed = oid_of(cx, &log, "Rename to new");
        show_history(cx, handle, &log, "new.txt", false);
        click(cx, handle, &renamed);

        click(cx, handle, "close-history");

        assert_eq!(shown_subjects(cx, &log).len(), 5);
        assert_eq!(selected(cx, &log), Some(renamed));
        assert!(has(cx, handle, "working-changes"));
        assert!(!has(cx, handle, "close-history"));
        assert_eq!(change_ids(cx, &log), ["change:commit:new.txt"]);
    }

    #[gpui_kit::test]
    async fn showing_another_history_drops_the_result_of_the_previous_one(cx: &mut TestAppContext) {
        let dir = history_repo();
        let (handle, log) = open(cx, dir.path()).await;

        // 前の読み込みが終わる前に、別のパスを開く。
        cx.update(|cx| {
            log.update(cx, |log, cx| {
                log.show_history(HistoryTarget::new("new.txt", false), cx);
                log.show_history(HistoryTarget::new("other.txt", false), cx);
            });
        });
        cx.run_until_parked();
        assert_eq!(shown_subjects(cx, &log), ["Unrelated"]);

        // 読み終えた後に開き直しても、前の行や選択は残らない。
        show_history(cx, handle, &log, "README.md", false);
        assert_eq!(shown_subjects(cx, &log), ["Initial commit"]);
        let initial = cx.read(|cx| log.read(cx).commits()[0].oid().to_owned());
        assert_eq!(selected(cx, &log), Some(initial));
        assert_eq!(change_ids(cx, &log), ["change:history:README.md"]);
    }

    #[gpui_kit::test]
    async fn refreshing_after_a_new_commit_updates_the_history(cx: &mut TestAppContext) {
        let dir = history_repo();
        let (handle, log) = open(cx, dir.path()).await;
        show_history(cx, handle, &log, "new.txt", false);
        let selected_before = selected(cx, &log);

        commit(dir.path(), "new.txt", "Change again");
        cx.update(|cx| {
            let state = log.read(cx).state.clone();
            state.update(cx, GitState::refresh);
        });
        cx.run_until_parked();

        assert_eq!(
            shown_subjects(cx, &log),
            ["Change again", "Change new", "Rename to new", "Add old"]
        );
        // 読み直しでは、選んでいたコミットを動かさない。
        assert_eq!(selected(cx, &log), selected_before);
    }

    #[gpui_kit::test]
    async fn the_text_filter_narrows_the_history_too(cx: &mut TestAppContext) {
        let dir = history_repo();
        let (handle, log) = open(cx, dir.path()).await;
        show_history(cx, handle, &log, "new.txt", false);
        let filter = cx.read(|cx| log.read(cx).text_filter.clone());

        cx.update_window(handle, |_, window, cx| {
            filter.update(cx, |filter, cx| filter.focus(window, cx));
            window.input("rename", cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(shown_subjects(cx, &log), ["Rename to new"]);
    }
}

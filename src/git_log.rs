//! Git のツールウィンドウ。左にブランチとタグの一覧、中央にグラフ付きのログ、
//! 右に選んだコミットの変更ファイルと詳細を並べる。ログの上の行を選ぶと、右にコミットしていない
//! 変更を並べる。
//!
//! ブランチ・タグ・コミットは、ダブルクリックでチェックアウトする。ほかの操作は
//! 右クリックメニューから行う。

mod branch_list;
mod branch_rows;
pub mod change_list;
pub mod change_rows;
mod commit_filter;
mod graph_cell;

use std::ops::Range;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::resizable::{
    ResizablePanel, ResizableState, h_resizable, resizable_panel,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Pixels, Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, UniformListScrollHandle, WeakEntity,
    Window, actions, div, prelude::FluentBuilder as _, px, uniform_list,
};

use crate::git::{
    ChangedFile, Commit, CommitDetails, Comparison, HistoryTarget, LogScope, PathHistory, Ref,
    RefKind, Revisions, relative_time,
};
use crate::git_menus;
use crate::git_state::{GitState, LOG_PAGE, Loaded};
use crate::localization::{self, plural, tr, tr_format};
use branch_list::{BranchList, BranchListEvent};
use change_list::{ChangeList, ChangeListEvent, Section, SectionKind};
use commit_filter::{CommitFilter, Period, top_authors};

actions!(
    git_log,
    [
        SelectPrevious,
        SelectNext,
        /// 選んでいる行を、ダブルクリックしたときと同じように開く。
        Activate,
        /// フォーカスのある一覧の検索欄へ移る。
        FocusSearch,
    ]
);

pub const CONTEXT: &str = "GitLog";

/// 絞り込んでいるときに、続きから一度に探すコミットの数。合うものが少なくても、
/// 何度も「さらに読み込む」を押さずに済むようにする。
const SEARCH_PAGE: usize = 10 * LOG_PAGE;

/// 絞り込みのメニューに並べる作者の数。約 20 を超えると、メニューが途中で切れる。
const AUTHORS_IN_MENU: usize = 15;

/// ログの 1 行の高さ。
pub const ROW_HEIGHT: f32 = 24.;

pub enum GitLogEvent {
    /// 変更の一覧で選んだファイルの新旧を比べる。
    Compare(Comparison),
    /// リポジトリの最上位からのパスのファイルを、エディタで開く。
    Open(String),
    /// コミットから HEAD までを、対話的にリベースする。
    Rebase(String),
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
            branches: px(240.),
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
    branches: Entity<BranchList>,
    text_filter: Entity<InputState>,
    /// `text_filter` の語も含む、絞り込みの条件。
    filter: CommitFilter,
    /// `Some` なら、ログの代わりに出す。
    history: Option<History>,
    /// 出している行の、ログ（か履歴）での位置。絞り込んでいなければすべて。
    visible: Vec<usize>,
    selected: Option<String>,
    details: Details,
    details_task: Option<Task<()>>,
    changes: Entity<ChangeList>,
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
        let branches = cx.new(|cx| BranchList::new(state.clone(), window, cx));
        let changes = cx.new(|cx| ChangeList::new(state.clone(), window, cx));
        let text_filter = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(&mut input, filter_label, window, cx);
            input
        });
        let subscriptions = vec![
            cx.observe(&state, |this, _, cx| this.sync(false, cx)),
            cx.subscribe(&text_filter, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.filter.set_text(&input.read(cx).value());
                    this.sync(true, cx);
                }
            }),
            cx.subscribe(
                &branches,
                |this, _, event: &BranchListEvent, cx| match event {
                    BranchListEvent::Reveal(oid) => this.reveal(oid.clone(), cx),
                    BranchListEvent::ShowOnly(scope) => this.show_only(scope.clone(), cx),
                },
            ),
            cx.subscribe(
                &changes,
                |this, _, event: &ChangeListEvent, cx| match event {
                    ChangeListEvent::Compare(comparison) => {
                        cx.emit(GitLogEvent::Compare(comparison.clone()));
                    }
                    ChangeListEvent::Open(path) => cx.emit(GitLogEvent::Open(path.clone())),
                    ChangeListEvent::ShowHistory(target) => this.show_history(target.clone(), cx),
                },
            ),
        ];
        let mut this = Self {
            state,
            pane_sizes,
            panes: cx.new(|_| ResizableState::default()),
            shown: None,
            branches,
            text_filter,
            filter: CommitFilter::default(),
            history: None,
            visible: Vec::new(),
            selected: None,
            details: Details::WorkingChanges,
            details_task: None,
            changes,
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
        // コミットが増えたか、ブランチを切り替えた。
        if let Some(history) = &self.history
            && history.head.as_deref() != loaded.snapshot().head().oid()
        {
            let (target, limit) = (history.target.clone(), history.limit);
            self.load_history(target, limit, cx);
        }

        self.shown = Some(loaded);
        let now = unix_now();
        self.visible = self
            .commits()
            .iter()
            .enumerate()
            .filter(|(_, commit)| self.filter.matches(commit, now))
            .map(|(ix, _)| ix)
            .collect();
        // 選んでいたコミットが消えたら、詳細も消す。並んでいなくても、左の一覧から選べる
        // ブランチ・タグの指すコミットは残す。
        if let Some(selected) = &self.selected
            && self.loaded().refs_at(selected).next().is_none()
            && !self.commits().iter().any(|commit| commit.oid() == selected)
        {
            self.selected = None;
            self.details = if self.history.is_some() {
                Details::Nothing
            } else {
                Details::WorkingChanges
            };
        }
        self.update_changes(cx);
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

    /// 選んでいるコミット。
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// 右の、変わったファイルの一覧。
    pub fn changes(&self) -> &Entity<ChangeList> {
        &self.changes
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
                    this.show_changes(cx);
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

    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // 絞り込みの入力欄などで打った Enter では開かない。
        if self.focus_handle.is_focused(window) {
            self.open_selected(window, cx);
        } else {
            cx.propagate();
        }
    }

    /// 選んでいるコミットを開く。履歴ではそのファイルの比較を出し、ログではチェックアウトする。
    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.is_some() {
            self.compare_history(cx);
        } else if let Some(oid) = self.selected.clone() {
            git_menus::check_out_commit(&self.state, &oid, window, cx);
        }
    }

    /// 履歴で選んでいるコミットの、対象のファイルの比較を開く。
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

    fn loaded(&self) -> Arc<Loaded> {
        self.shown.clone().unwrap_or_default()
    }

    /// 右に出しているものの、変更されたファイル。
    fn change_sections(&self) -> Vec<Section> {
        let mut sections = Vec::new();
        let mut section = |kind, revisions: &Revisions, files: &[ChangedFile]| {
            sections.push(Section {
                kind,
                revisions: revisions.clone(),
                files: files.to_vec(),
            });
        };
        match &self.details {
            Details::WorkingChanges => {
                let loaded = self.loaded();
                let changes = loaded.snapshot().changes();
                section(SectionKind::Staged, &Revisions::Staged, changes.staged());
                section(
                    SectionKind::Unstaged,
                    &Revisions::Unstaged,
                    changes.unstaged(),
                );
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
                    let kind = if history.target.is_dir() {
                        SectionKind::HistoryDirectory
                    } else {
                        SectionKind::HistoryFile
                    };
                    let files = commits.files(details.oid());
                    section(kind, &revisions, files);
                    // ほかに変わったファイルがなければ、同じ一覧を繰り返さない。
                    others = details.changes().len() > files.len();
                }
                if others {
                    section(SectionKind::Commit, &revisions, details.changes());
                }
            }
            Details::Nothing | Details::Loading | Details::Failed(_) => {}
        }
        sections
    }

    /// 右に出しているものは変えずに、読み直した変更を一覧に出す。
    fn update_changes(&mut self, cx: &mut Context<Self>) {
        let sections = self.change_sections();
        self.changes
            .update(cx, |changes, cx| changes.update_sections(sections, cx));
    }

    /// コミットの代わりに、コミットしていない変更を右に出す。
    fn select_working_changes(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.details = Details::WorkingChanges;
        self.details_task = None;
        self.show_changes(cx);
        cx.notify();
    }

    /// 右に出すものを切り替えた後に、一覧を先頭から出す。
    fn show_changes(&mut self, cx: &mut Context<Self>) {
        let sections = self.change_sections();
        self.changes
            .update(cx, |changes, cx| changes.show(sections, cx));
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
                this.show_changes(cx);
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

    /// 左で選んだブランチ・タグの指すコミットへ移る。絞り込みで行がなくても、詳細は出す。
    fn reveal(&mut self, oid: String, cx: &mut Context<Self>) {
        self.select(oid, cx);
        if let Some(row) = self.selected_row() {
            self.scroll_handle
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    /// ログを `scope` に絞る。履歴を出していれば閉じる。
    fn show_only(&mut self, scope: LogScope, cx: &mut Context<Self>) {
        if self.history.is_some() {
            self.close_history(cx);
        }
        self.state
            .update(cx, |state, cx| state.set_log_scope(scope, cx));
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.text_filter
            .update(cx, |filter, cx| filter.focus(window, cx));
    }

    fn render_log(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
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
        let row_count = self.visible.len() + usize::from(more);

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
            .child(self.render_filter_button(cx))
            .child(
                Button::new("refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .tooltip(tr!("再読み込み", "Refresh", "새로 고침"))
                    .loading(loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, GitState::refresh);
                    })),
            );

        let body: AnyElement = if let Some(error) = load_error {
            message(error, cx.theme().danger).into_any_element()
        } else if self.visible.is_empty() {
            v_flex()
                .size_full()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(message(self.empty_message(loading), muted)),
                )
                .when(more, |this| this.child(self.render_load_more(cx)))
                .into_any_element()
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
            .children(self.render_filter_bar(cx))
            .child(match &self.history {
                Some(history) => Self::render_history_bar(&history.target, cx),
                None => self.render_working_changes_row(cx).into_any_element(),
            })
            .child(div().flex_1().min_h_0().child(body))
    }

    fn set_author(&mut self, author: Option<String>, cx: &mut Context<Self>) {
        self.filter.set_author(author);
        self.filter_changed(cx);
    }

    fn set_period(&mut self, period: Option<Period>, cx: &mut Context<Self>) {
        self.filter.set_period(period);
        self.filter_changed(cx);
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.sync(true, cx);
    }

    /// ログの範囲。履歴はいつも今のブランチのものなので、`All` とする。
    fn scope<'a>(&self, cx: &'a App) -> &'a LogScope {
        if self.history.is_some() {
            &LogScope::All
        } else {
            self.state.read(cx).log_scope()
        }
    }

    /// 範囲・期間・作者を選ぶメニューのボタン。
    fn render_filter_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = *self.scope(cx) != LogScope::All
            || self.filter.author().is_some()
            || self.filter.period().is_some();
        let this = cx.entity();
        Button::new("filter")
            .ghost()
            .small()
            .icon(IconName::ListFilter)
            .tooltip(tr!("絞り込み", "Filter", "필터"))
            .selected(active)
            .dropdown_menu(move |menu, window, cx| filter_menu(menu, &this, window, cx))
    }

    /// 選んでいる範囲・作者・期間と、それぞれをやめるボタン。何も選んでいなければ `None`。
    fn render_filter_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chip = |id: &'static str, label: String| {
            Button::new(id)
                .secondary()
                .xsmall()
                .icon(gpui_kit::component::IconName::Close)
                .label(label)
                .tooltip(tr!(
                    "この絞り込みを解除",
                    "Clear this filter",
                    "이 필터 해제"
                ))
        };
        let mut chips = Vec::new();
        let scope = match self.scope(cx) {
            LogScope::All => None,
            LogScope::Head => Some(current_branch_label().to_owned()),
            LogScope::Ref { name, .. } => Some(name.clone()),
        };
        if let Some(label) = scope {
            chips.push(
                chip("clear-scope", label)
                    .on_click(cx.listener(|this, _, _, cx| this.show_only(LogScope::All, cx))),
            );
        }
        if let Some(author) = self.filter.author() {
            chips.push(
                chip("clear-author", author.to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.set_author(None, cx))),
            );
        }
        if let Some(period) = self.filter.period() {
            chips.push(
                chip("clear-period", period.label().to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.set_period(None, cx))),
            );
        }
        if chips.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .flex_none()
                .flex_wrap()
                .px_1()
                .pb_1()
                .gap_1()
                .children(chips)
                .into_any_element(),
        )
    }

    /// 並べるコミットがないときのお知らせ。
    fn empty_message(&self, loading: bool) -> &'static str {
        let loading = self
            .history
            .as_ref()
            .map_or(loading, |history| history.loaded.is_none());
        if self.commits().is_empty() && loading {
            tr!("読み込んでいます…", "Loading…", "불러오는 중…")
        } else if !self.filter.is_empty() {
            tr!(
                "一致するコミットはありません",
                "No matching commits",
                "일치하는 커밋이 없습니다"
            )
        } else if self.history.is_some() {
            tr!(
                "今のブランチに、これを変えたコミットはありません",
                "No commits on the current branch changed this",
                "현재 브랜치에 이 항목을 변경한 커밋이 없습니다"
            )
        } else {
            tr!(
                "コミットはまだありません",
                "No commits yet",
                "아직 커밋이 없습니다"
            )
        }
    }

    /// 何の履歴を出しているかと、ログに戻るボタン。
    fn render_history_bar(target: &HistoryTarget, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let path = target.path();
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
            .child(div().flex_1().min_w_0().truncate().child(tr_format!(
                "{path} の履歴",
                "History of {path}",
                "{path}의 기록"
            )))
            .child(
                Button::new("close-history")
                    .ghost()
                    .xsmall()
                    .icon(gpui_kit::component::IconName::Close)
                    .tooltip(tr!(
                        "すべてのコミットに戻る",
                        "Back to all commits",
                        "모든 커밋으로 돌아가기"
                    ))
                    .on_click(cx.listener(|this, _, _, cx| this.close_history(cx))),
            )
            .into_any_element()
    }

    /// ログの上に固定した、コミットしていない変更の行。
    fn render_working_changes_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let loaded = self.loaded();
        let changes = loaded.snapshot().changes();
        let selected = matches!(self.details, Details::WorkingChanges);
        let label = tr!(
            "コミットしていない変更",
            "Uncommitted changes",
            "커밋하지 않은 변경 사항"
        );
        let summary = match (changes.staged().len(), changes.unstaged().len()) {
            (0, 0) => tr!("なし", "None", "없음").to_owned(),
            (staged, unstaged) => tr_format!(
                "ステージ済み {staged}、未ステージ {unstaged}",
                "{staged} staged, {unstaged} unstaged",
                "스테이지됨 {staged}, 스테이지되지 않음 {unstaged}"
            ),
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
            .accessibility_label(label)
            .aria_selected(selected)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_none().child(label))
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

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let loaded = self.loaded();
        // 間のコミットを抜くと、線がつながらない。
        let show_graph = self.history.is_none() && self.filter.is_empty();
        let now = unix_now();
        range
            .map(|row| match self.visible.get(row) {
                Some(&ix) => self.render_row(&loaded, ix, show_graph, now, cx),
                None => self.render_load_more(cx),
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
        let labels = render_ref_chips(&self.state, loaded, commit.oid(), "log", cx);
        let menu_state = self.state.clone();
        let menu_oid = oid.clone();
        let author = commit.author().to_owned();
        let this = cx.entity().downgrade();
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
                        .gap_1()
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
                    this.open_selected(window, cx);
                }
            }))
            .context_menu(move |menu, window, cx| {
                let this = this.clone();
                let author = author.clone();
                let is_busy = menu_state.read(cx).running().is_some();
                git_menus::commit_menu(menu, &menu_state, &menu_oid, window, cx)
                    .separator()
                    .item(rebase_item(this.clone(), menu_oid.clone()).disabled(is_busy))
                    .item(
                        PopupMenuItem::new(only_by_label(&author)).on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| {
                                this.set_author(Some(author.clone()), cx);
                            })
                            .ok();
                        }),
                    )
            })
            .into_any_element()
    }

    /// 続きを読むボタン。絞り込んでいるときは、どこまで探したかも分かるようにする。
    fn render_load_more(&self, cx: &mut Context<Self>) -> AnyElement {
        let (count, label) = if self.filter.is_empty() {
            (
                LOG_PAGE,
                tr!("さらに読み込む", "Load more", "더 불러오기").to_owned(),
            )
        } else {
            let searched = self.commits().len();
            let commits = plural(searched, "commit", "commits");
            let label = tr_format!(
                "新しい {searched} 件から探しました。続きを探す",
                "Searched the latest {searched} {commits}. Search more",
                "최근 커밋 {searched}개를 검색했습니다. 더 검색"
            );
            (SEARCH_PAGE, label)
        };
        h_flex()
            .id("load-more")
            .h(px(ROW_HEIGHT))
            .justify_center()
            .child(
                Button::new("load-more-button")
                    .ghost()
                    .xsmall()
                    .label(label)
                    .loading(self.state.read(cx).is_loading())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(history) = &this.history {
                            let (target, limit) = (history.target.clone(), history.limit);
                            this.load_history(target, limit + count, cx);
                        } else {
                            this.state
                                .update(cx, |state, cx| state.load_more(count, cx));
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let details = match &self.details {
            Details::WorkingChanges => return self.changes.clone().into_any_element(),
            Details::Nothing => return div().into_any_element(),
            Details::Loading => {
                return message(tr!("読み込んでいます…", "Loading…", "불러오는 중…"), muted)
                    .into_any_element();
            }
            Details::Failed(error) => {
                return message(error.clone(), cx.theme().danger).into_any_element();
            }
            Details::Loaded(details) => details,
        };
        let loaded = self.loaded();
        let labels = render_ref_chips(&self.state, &loaded, details.oid(), "details", cx);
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
                        let (committer, date) = (details.committer(), details.commit_date());
                        this.child(tr_format!(
                            "コミット: {committer}  {date}",
                            "Committed by {committer}  {date}",
                            "커밋: {committer}  {date}"
                        ))
                    }),
            )
            .when(!labels.is_empty(), |this| {
                this.child(h_flex().flex_wrap().gap_1().children(labels))
            });

        v_flex()
            .size_full()
            .child(div().flex_1().min_h_0().child(self.changes.clone()))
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
            .on_action(cx.listener(Self::activate))
            .on_action(cx.listener(Self::focus_search))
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
                            .size_range(px(160.)..px(480.))
                            .child(
                                div()
                                    .size_full()
                                    .border_r_1()
                                    .border_color(border)
                                    .child(self.branches.clone()),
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

/// ログを絞り込むメニュー。範囲と期間はそのまま並べ、作者はサブメニューから選ぶ。
fn filter_menu(
    menu: PopupMenu,
    log: &Entity<GitLog>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let this = log.read(cx);
    let selected_author = this.filter.author().map(str::to_owned);
    let period = this.filter.period();
    let mut authors = top_authors(this.commits(), AUTHORS_IN_MENU);
    // 選んだ後に範囲を変えて並ばなくなっても、選んでいることが分かるようにする。
    if let Some(author) = &selected_author
        && !authors.contains(author)
    {
        authors.insert(0, author.clone());
    }

    let mut menu = menu;
    if this.history.is_none() {
        let scope = this.scope(cx).clone();
        let mut scopes = vec![
            (
                tr!("すべてのブランチ", "All branches", "모든 브랜치").to_owned(),
                LogScope::All,
            ),
            (current_branch_label().to_owned(), LogScope::Head),
        ];
        if let LogScope::Ref { name, .. } = &scope {
            scopes.push((name.clone(), scope.clone()));
        }
        menu = menu.label(tr!("範囲", "Scope", "범위"));
        for (label, choice) in scopes {
            menu = menu.item(filter_item(log, &label, scope == choice, move |log, cx| {
                log.show_only(choice.clone(), cx);
            }));
        }
        menu = menu.separator();
    }
    menu = menu.label(tr!("期間", "Date", "기간")).item(filter_item(
        log,
        tr!("すべての期間", "Any time", "전체 기간"),
        period.is_none(),
        |log, cx| log.set_period(None, cx),
    ));
    for choice in Period::ALL {
        menu = menu.item(filter_item(
            log,
            choice.label(),
            period == Some(choice),
            move |log, cx| log.set_period(Some(choice), cx),
        ));
    }

    let log = log.clone();
    menu.separator().submenu(
        tr!("作者", "Author", "작성자"),
        window,
        cx,
        move |menu, _, _| {
            let all = filter_item(
                &log,
                tr!("すべての作者", "All authors", "모든 작성자"),
                selected_author.is_none(),
                |log, cx| {
                    log.set_author(None, cx);
                },
            );
            authors.iter().fold(menu.item(all), |menu, author| {
                let choice = author.clone();
                menu.item(filter_item(
                    &log,
                    author,
                    selected_author.as_ref() == Some(author),
                    move |log, cx| log.set_author(Some(choice.clone()), cx),
                ))
            })
        },
    )
}

/// コミット `oid` から HEAD までの、対話的なリベースを始める項目。
fn rebase_item(log: WeakEntity<GitLog>, oid: String) -> PopupMenuItem {
    PopupMenuItem::new(tr!(
        "ここから対話的にリベース…",
        "Interactive rebase from here…",
        "여기서부터 대화형 리베이스…"
    ))
    .icon(IconName::ListTree)
    .on_click(move |_, _, cx| {
        log.update(cx, |_, cx| cx.emit(GitLogEvent::Rebase(oid.clone())))
            .ok();
    })
}

fn only_by_label(author: &str) -> String {
    tr_format!(
        "「{author}」のコミットだけを表示",
        "Show only commits by “{author}”",
        "‘{author}’의 커밋만 보기"
    )
}

/// ログの範囲の [`LogScope::Head`] の名前。
fn current_branch_label() -> &'static str {
    tr!("現在のブランチ", "Current branch", "현재 브랜치")
}

/// 選ぶと `choose` を呼ぶ、絞り込みのメニューの項目。
fn filter_item(
    log: &Entity<GitLog>,
    label: &str,
    checked: bool,
    choose: impl Fn(&mut GitLog, &mut Context<GitLog>) + 'static,
) -> PopupMenuItem {
    let log = log.clone();
    PopupMenuItem::new(label.to_owned())
        .checked(checked)
        .on_click(move |_, _, cx| log.update(cx, |log, cx| choose(log, cx)))
}

/// コミットの横に添える、ブランチ・タグの名前。
struct RefChip<'a> {
    r: &'a Ref,
    current: bool,
    /// 上流も同じコミットを指している。上流の名前は繰り返さず、印だけを出す。
    synced: bool,
}

/// 同じコミットを指す `refs` を、今のブランチ・ローカル・リモート・タグの順に並べる。
fn ref_chips<'a>(refs: &[&'a Ref], current: Option<&str>) -> Vec<RefChip<'a>> {
    let has_remote = |name: &str| {
        refs.iter()
            .any(|r| r.kind() == RefKind::RemoteBranch && r.name() == name)
    };
    let is_upstream = |r: &Ref| {
        r.kind() == RefKind::RemoteBranch
            && refs.iter().any(|local| {
                local.kind() == RefKind::LocalBranch && local.upstream() == Some(r.name())
            })
    };
    let mut chips: Vec<RefChip> = refs
        .iter()
        .copied()
        .filter(|r| !is_upstream(r))
        .map(|r| RefChip {
            r,
            current: r.kind() == RefKind::LocalBranch && current == Some(r.name()),
            synced: r.kind() == RefKind::LocalBranch && r.upstream().is_some_and(has_remote),
        })
        .collect();
    chips.sort_by_key(|chip| (!chip.current, chip.r.kind()));
    chips
}

/// コミット `oid` に付いたブランチ・タグ。ダブルクリックで、それをチェックアウトする。
/// `place` は、同じものを別の場所にも出すときに `ElementId` を分ける名前。
fn render_ref_chips(
    state: &Entity<GitState>,
    loaded: &Loaded,
    oid: &str,
    place: &str,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let refs: Vec<&Ref> = loaded.refs_at(oid).collect();
    ref_chips(&refs, loaded.snapshot().head().branch())
        .into_iter()
        .map(|chip| {
            let icon = match chip.r.kind() {
                RefKind::LocalBranch => IconName::GitBranch,
                RefKind::RemoteBranch => IconName::Cloud,
                RefKind::Tag => IconName::Tag,
            };
            let (background, foreground) = if chip.current {
                (theme.primary, theme.primary_foreground)
            } else {
                (theme.secondary, theme.secondary_foreground)
            };
            let state = state.clone();
            let r = chip.r.clone();
            h_flex()
                .id(ElementId::Name(
                    format!("{place}:{:?}:{}", chip.r.kind(), chip.r.name()).into(),
                ))
                .test_support()
                .flex_shrink_0()
                .max_w(px(180.))
                .px_1()
                .gap_1()
                .rounded_sm()
                .bg(background)
                .text_xs()
                .text_color(foreground)
                .child(Icon::new(icon).xsmall())
                .child(div().min_w_0().truncate().child(chip.r.name().to_owned()))
                .when(chip.synced, |this| {
                    this.child(Icon::new(IconName::Cloud).xsmall())
                })
                .on_click(move |event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        // 行のダブルクリックとして、二重に扱わせない。
                        cx.stop_propagation();
                        git_menus::check_out_ref(&state, &r, window, cx);
                    }
                })
                .into_any_element()
        })
        .collect()
}

fn filter_label() -> &'static str {
    tr!(
        "件名・作者・ハッシュを検索",
        "Search subject, author, or hash",
        "제목, 작성자, 해시 검색"
    )
}

/// 今の UNIX 時刻（秒）。
fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

/// 枠の中央に出すお知らせ。
pub fn message(text: impl Into<SharedString>, color: gpui_kit::Hsla) -> impl IntoElement {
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

    use gpui_kit::component::WindowExt as _;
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
        cx.update(crate::keymap::init);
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
                GitLogEvent::Open(_) | GitLogEvent::Rebase(_) | GitLogEvent::PanesResized(_) => {}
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

    fn double_click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
        let id = ElementId::Name(id.to_owned().into());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.double_click(id, cx);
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
    async fn double_clicking_a_changed_file_asks_to_compare_that_side(cx: &mut TestAppContext) {
        let dir = changed_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);

        double_click(cx, handle, "change:staged:README.md");
        double_click(cx, handle, "change:unstaged:README.md");
        double_click(cx, handle, "change:unstaged:new.txt");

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

    /// `id` の行の右クリックメニューに「GitHub で開く」があれば選び、開いた URL を返す。
    fn open_on_github(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        id: &str,
    ) -> Option<String> {
        let id = ElementId::Name(id.to_owned().into());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.right_click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
        let shown = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                // メニューが開いていること。
                assert!(
                    ["新しいブランチ…", "「main」から新しいブランチ…"]
                        .iter()
                        .any(|label| window.try_find_by_label(label).is_some())
                );
                let item = window.try_find_by_label("GitHub で開く")?.bounds().center();
                window.pointer_down(item, MouseButton::Left, cx);
                window.pointer_up(item, MouseButton::Left, cx);
                Some(())
            })
            .unwrap();
        cx.run_until_parked();
        shown.and_then(|()| cx.opened_url())
    }

    #[gpui_kit::test]
    async fn commits_and_branches_open_on_github(cx: &mut TestAppContext) {
        let dir = init();
        let url = "https://token@github.com/owner/repo.git";
        git(dir.path(), &["remote", "add", "origin", url]);
        let (handle, log) = open(cx, dir.path()).await;
        let oid = oid_of(cx, &log, "Initial commit");

        assert_eq!(
            open_on_github(cx, handle, &oid),
            Some(format!("https://github.com/owner/repo/commit/{oid}"))
        );
        assert_eq!(
            open_on_github(cx, handle, "ref:local:main").as_deref(),
            Some("https://github.com/owner/repo/tree/main")
        );
    }

    #[gpui_kit::test]
    async fn a_repository_that_is_not_on_github_has_no_item_to_open_it(cx: &mut TestAppContext) {
        let dir = init();
        let url = "https://gitlab.com/owner/repo.git";
        git(dir.path(), &["remote", "add", "origin", url]);
        let (handle, log) = open(cx, dir.path()).await;
        let oid = oid_of(cx, &log, "Initial commit");

        assert_eq!(open_on_github(cx, handle, &oid), None);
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
        double_click(cx, handle, "change:commit:README.md");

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
        cx.read(|cx| log.read(cx).changes.read(cx).file_ids())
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
        double_click(cx, handle, "change:history:d/a.txt");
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

    /// `HEAD` のブランチ名。離れていれば `HEAD`。
    fn head_branch(dir: &std::path::Path) -> String {
        git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
            .trim()
            .to_owned()
    }

    /// `main` の手前のコミットから分かれた `topic` があるリポジトリ。
    fn forked_repo() -> tempfile::TempDir {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "topic"]);
        commit(dir.path(), "topic.txt", "On topic");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "main.txt", "On main");
        dir
    }

    fn has_dialog(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
        cx.update_window(handle, |_, window, cx| window.has_active_dialog(cx))
            .unwrap()
    }

    /// 読み上げの名前が `label` の要素の中央を、左ボタンで押す。
    fn click_label(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let item = window.find_by_label(label).bounds().center();
            window.pointer_down(item, MouseButton::Left, cx);
            window.pointer_up(item, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn type_text(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input(text, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn is_selected(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) -> bool {
        let id = ElementId::Name(id.to_owned().into());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.find(id).selected() == Some(true)
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn clicking_a_branch_selects_its_commit_without_checking_it_out(cx: &mut TestAppContext) {
        let dir = forked_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let topic = oid_of(cx, &log, "On topic");

        click(cx, handle, "ref:local:topic");

        assert_eq!(selected(cx, &log), Some(topic));
        assert!(is_selected(cx, handle, "ref:local:topic"));
        assert_eq!(head_branch(dir.path()), "main");
        assert!(!has_dialog(cx, handle));
    }

    #[gpui_kit::test]
    async fn double_clicking_a_branch_checks_it_out(cx: &mut TestAppContext) {
        let dir = forked_repo();
        let (handle, _log) = open(cx, dir.path()).await;

        double_click(cx, handle, "ref:local:topic");

        assert_eq!(head_branch(dir.path()), "topic");
        assert!(!has_dialog(cx, handle));
    }

    #[gpui_kit::test]
    async fn double_clicking_the_commit_of_a_branch_switches_to_the_branch(
        cx: &mut TestAppContext,
    ) {
        let dir = forked_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let topic = oid_of(cx, &log, "On topic");

        double_click(cx, handle, &topic);

        assert_eq!(head_branch(dir.path()), "topic");
        assert!(!has_dialog(cx, handle));
    }

    #[gpui_kit::test]
    async fn double_clicking_a_commit_without_a_branch_asks_before_leaving_the_branch(
        cx: &mut TestAppContext,
    ) {
        let dir = forked_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let initial = oid_of(cx, &log, "Initial commit");

        double_click(cx, handle, &initial);

        assert!(has_dialog(cx, handle));
        assert_eq!(head_branch(dir.path()), "main");

        click_label(cx, handle, "チェックアウト");

        assert_eq!(head_branch(dir.path()), "HEAD");
        assert_eq!(git(dir.path(), &["rev-parse", "HEAD"]).trim(), initial);
    }

    /// 追跡している `a.txt`・`b.txt`・`c.txt` を書き換えたリポジトリ。
    fn modified_repo() -> tempfile::TempDir {
        let dir = init();
        for file in ["a.txt", "b.txt", "c.txt"] {
            commit(dir.path(), file, file);
        }
        for file in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.path().join(file), "work\n").unwrap();
        }
        dir
    }

    fn staged_files(dir: &std::path::Path) -> Vec<String> {
        git(dir, &["diff", "--cached", "--name-only"])
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[gpui_kit::test]
    async fn a_changed_file_is_compared_by_enter_but_not_by_a_single_click(
        cx: &mut TestAppContext,
    ) {
        let dir = modified_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);

        click(cx, handle, "change:unstaged:b.txt");
        assert!(is_selected(cx, handle, "change:unstaged:b.txt"));
        assert!(events.borrow().is_empty());

        press(cx, handle, "enter");

        assert_eq!(
            events.borrow().iter().map(target).collect::<Vec<_>>(),
            [(&Revisions::Unstaged, ChangeKind::Modified, "b.txt")]
        );
    }

    #[gpui_kit::test]
    async fn space_stages_the_file_and_selects_the_next_unstaged_one(cx: &mut TestAppContext) {
        let dir = modified_repo();
        let (handle, _log) = open(cx, dir.path()).await;
        click(cx, handle, "change:unstaged:b.txt");

        press(cx, handle, "space");

        assert_eq!(staged_files(dir.path()), ["b.txt"]);
        assert!(is_selected(cx, handle, "change:unstaged:c.txt"));

        // 続けて押せる。末尾を移した後は、残った末尾を選ぶ。
        press(cx, handle, "space");

        assert_eq!(staged_files(dir.path()), ["b.txt", "c.txt"]);
        assert!(is_selected(cx, handle, "change:unstaged:a.txt"));
    }

    #[gpui_kit::test]
    async fn keys_typed_in_the_file_search_neither_stage_nor_compare(cx: &mut TestAppContext) {
        let dir = modified_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let events = comparisons(cx, &log);
        click(cx, handle, "change:unstaged:b.txt");
        let find = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };

        press(cx, handle, find);
        press(cx, handle, "space");
        press(cx, handle, "enter");

        assert_eq!(staged_files(dir.path()), [] as [String; 0]);
        assert!(events.borrow().is_empty());
        // 打った先は、ファイルの検索欄。
        type_text(cx, handle, "c.txt");
        assert_eq!(change_ids(cx, &log), ["change:unstaged:c.txt"]);
    }

    #[gpui_kit::test]
    async fn searching_file_names_narrows_the_changed_files(cx: &mut TestAppContext) {
        let dir = changed_repo();
        let (handle, log) = open(cx, dir.path()).await;
        click(cx, handle, "change:unstaged:new.txt");
        press(
            cx,
            handle,
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            },
        );

        type_text(cx, handle, "readme");

        assert_eq!(
            change_ids(cx, &log),
            ["change:staged:README.md", "change:unstaged:README.md"]
        );
        assert!(!has(cx, handle, "change:unstaged:new.txt"));
    }

    /// 2000 年の Alice のコミットの上に、今の Tester のコミットがあるリポジトリ。
    fn authors_repo() -> tempfile::TempDir {
        let dir = init();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["commit", "-q", "--allow-empty", "-m", "By Alice"])
            .env("GIT_AUTHOR_NAME", "Alice")
            .env("GIT_AUTHOR_EMAIL", "alice@example.com")
            .env("GIT_AUTHOR_DATE", "946684800 +0000")
            .env("GIT_COMMITTER_NAME", "Alice")
            .env("GIT_COMMITTER_EMAIL", "alice@example.com")
            .env("GIT_COMMITTER_DATE", "946684800 +0000")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .expect("run git");
        assert!(status.success());
        commit(dir.path(), "a.txt", "Latest");
        dir
    }

    /// 絞り込みのメニューを開いて、`label` の項目を選ぶ。
    fn choose_filter(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
        click(cx, handle, "filter");
        click_label(cx, handle, label);
    }

    #[gpui_kit::test]
    async fn filtering_by_author_can_be_cleared_by_its_chip(cx: &mut TestAppContext) {
        let dir = authors_repo();
        let (handle, log) = open(cx, dir.path()).await;
        let alice = oid_of(cx, &log, "By Alice");
        assert!(!has(cx, handle, "clear-author"));

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.right_click(ElementId::Name(alice.clone().into()), cx);
        })
        .unwrap();
        cx.run_until_parked();
        click_label(cx, handle, "「Alice」のコミットだけを表示");

        assert_eq!(shown_subjects(cx, &log), ["By Alice"]);

        click(cx, handle, "clear-author");

        assert_eq!(shown_subjects(cx, &log).len(), 3);
        assert!(!has(cx, handle, "clear-author"));
    }

    #[gpui_kit::test]
    async fn filtering_by_period_can_be_cleared_by_its_chip(cx: &mut TestAppContext) {
        let dir = authors_repo();
        let (handle, log) = open(cx, dir.path()).await;

        choose_filter(cx, handle, "過去 24 時間");

        let shown = shown_subjects(cx, &log);
        assert!(shown.contains(&"Latest".to_owned()), "{shown:?}");
        assert!(!shown.contains(&"By Alice".to_owned()), "{shown:?}");

        click(cx, handle, "clear-period");

        assert_eq!(shown_subjects(cx, &log).len(), 3);
        assert!(!has(cx, handle, "clear-period"));
    }

    #[gpui_kit::test]
    async fn narrowing_to_the_current_branch_can_be_cleared_by_its_chip(cx: &mut TestAppContext) {
        let dir = forked_repo();
        let (handle, log) = open(cx, dir.path()).await;
        assert!(!has(cx, handle, "clear-scope"));

        choose_filter(cx, handle, "現在のブランチ");

        assert_eq!(shown_subjects(cx, &log), ["On main", "Initial commit"]);

        click(cx, handle, "clear-scope");

        assert_eq!(shown_subjects(cx, &log).len(), 3);
        assert!(!has(cx, handle, "clear-scope"));
    }

    /// コミットに並べる名前の、`(名前, 現在のブランチか, 上流も同じか)`。
    fn chips_of(dir: &std::path::Path) -> Vec<(String, bool, bool)> {
        let repository = Repository::discover(dir).unwrap();
        let snapshot = repository.snapshot(10).unwrap();
        let head = snapshot.head().oid();
        let refs: Vec<_> = snapshot
            .refs()
            .iter()
            .filter(|r| Some(r.oid()) == head)
            .collect();
        super::ref_chips(&refs, snapshot.head().branch())
            .into_iter()
            .map(|chip| (chip.r.name().to_owned(), chip.current, chip.synced))
            .collect()
    }

    fn chip(name: &str, current: bool, synced: bool) -> (String, bool, bool) {
        (name.to_owned(), current, synced)
    }

    #[test]
    fn ref_chips_fold_the_upstream_and_order_current_local_remote_and_tag() {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
        let dir = init();
        let path = dir.path();
        git(
            path,
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        git(path, &["push", "-q", "-u", "origin", "main"]);
        git(path, &["tag", "v1"]);
        git(path, &["branch", "aaa"]);
        git(path, &["update-ref", "refs/remotes/origin/other", "main"]);

        assert_eq!(
            chips_of(path),
            [
                chip("main", true, true),
                chip("aaa", false, false),
                chip("origin/other", false, false),
                chip("v1", false, false),
            ]
        );

        // 上流が別のコミットにあれば、印を付けない。
        commit(path, "a.txt", "Ahead");
        assert_eq!(chips_of(path), [chip("main", true, false)]);
    }
}

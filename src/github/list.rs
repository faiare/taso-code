//! issue・プルリクエストの一覧のツールウィンドウ。
//!
//! 条件はすべて GitHub の検索に任せ、1 ページずつ読む。読むのは、見えている間の操作と、対象か中身が
//! 変わったときだけ。

mod filter;
mod filter_menu;
mod response;
mod row;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
    VirtualListScrollHandle, h_flex, v_flex, v_virtual_list,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, ElementId, Entity,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyContext, MouseButton,
    ParentElement as _, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    div, prelude::FluentBuilder as _, px, size,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::client::{self, Failure};
use super::{
    CONTEXT, FocusSearch, Github, GithubEvent, ItemId, ItemKind, LIST, Refresh, RepositoryId,
    guidance,
};
use crate::git::GithubRemote;
use crate::git_log::{Activate, SelectNext, SelectPrevious};
use crate::git_state::GitState;
use crate::localization::{self, plural, tr, tr_format};
use crate::selected_row;
use filter::Filter;
use response::{Item, ItemPage, PAGE_SIZE};

/// GitHub の検索が返す件数の上限。
const SEARCH_LIMIT: usize = 1_000;

/// 作ったものが検索に出るまでの、読み直しの間隔と回数。
const CATCH_UP_INTERVAL: Duration = Duration::from_secs(2);
const CATCH_UP_LIMIT: usize = 3;

pub struct ItemList {
    kind: ItemKind,
    github: Entity<Github>,
    /// 選べるリモート。
    remotes: Vec<GithubRemote>,
    /// 見えている間だけ読み込む。
    visible: bool,
    filter: Filter,
    search: Entity<InputState>,
    /// これまでに読んだ人（検索で使う名前）とラベル。絞り込みの候補にする。
    known_people: BTreeSet<String>,
    known_labels: BTreeSet<String>,
    /// GitHub での今の名前。検索は、改名する前の名前では何も見つけない。
    renamed: Option<RepositoryId>,
    /// 今のページまでに使った、続きを読むためのしるし。最初のページなら空。
    cursors: Vec<String>,
    /// 最後に読めたページ。読み直す間も出しておく。
    page: Option<ItemPage>,
    failure: Option<Failure>,
    /// 読み込み。替えると、前の読み込みの答えは捨てられる。
    loading: Option<Task<()>>,
    /// 作ったばかりで、まだ検索に出ていないかもしれないものの番号と、残りの読み直しの回数。
    awaited: Option<(u64, usize)>,
    /// `awaited` を読み直すまでの待ち。
    catching_up: Option<Task<()>>,
    /// 選んでいるものの番号。
    selected: Option<u64>,
    scroll_handle: VirtualListScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl ItemList {
    pub fn new(
        kind: ItemKind,
        github: Entity<Github>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(&mut input, search_label, window, cx);
            input
        });
        let git = github.read(cx).git().clone();
        let subscriptions = [
            cx.subscribe_in(&github, window, Self::github_event),
            cx.observe(&git, |this, _, cx| this.follow_remotes(cx)),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
                this.search_event(event, cx);
            }),
        ];
        Self {
            kind,
            remotes: github.read(cx).remotes(cx).to_vec(),
            github,
            visible: false,
            filter: Filter::default(),
            search,
            known_people: BTreeSet::new(),
            known_labels: BTreeSet::new(),
            renamed: None,
            cursors: Vec::new(),
            page: None,
            failure: None,
            loading: None,
            awaited: None,
            catching_up: None,
            selected: None,
            scroll_handle: VirtualListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// 見えるようになったら読み直す。
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        self.load(cx);
        cx.notify();
    }

    fn github_event(
        &mut self,
        _: &Entity<Github>,
        event: &GithubEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            GithubEvent::RepositoryChanged => {
                // 人やラベルは、リポジトリごとに違う。
                self.filter = Filter::default();
                self.search
                    .update(cx, |search, cx| search.set_value("", window, cx));
                self.known_people.clear();
                self.known_labels.clear();
                self.renamed = None;
                self.page = None;
                self.failure = None;
                self.loading = None;
                self.awaited = None;
                self.catching_up = None;
                self.selected = None;
                self.load_first(cx);
            }
            // 続けて `Changed` も届くので、読み直しはそちらに任せる。
            GithubEvent::Created(id)
                if id.kind == self.kind
                    && Some(&id.repository) == self.github.read(cx).repository() =>
            {
                self.awaited = Some((id.number, CATCH_UP_LIMIT));
            }
            GithubEvent::Changed(id)
                if id.kind == self.kind
                    && Some(&id.repository) == self.github.read(cx).repository() =>
            {
                self.load(cx);
            }
            // ほかは、画面を開く頼みなど。
            _ => {}
        }
    }

    /// リモートの一覧に合わせる。対象が変わったら `RepositoryChanged` も届く。
    fn follow_remotes(&mut self, cx: &mut Context<Self>) {
        let github = self.github.read(cx);
        let remotes = github.remotes(cx);
        // 対象がない間は、リモートを読み終えたかどうかで案内が変わる。
        if remotes != self.remotes || github.repository().is_none() {
            self.remotes = remotes.to_vec();
            cx.notify();
        }
    }

    /// 打つたびには尋ねず、Enter か、欄を空にしたときに探す。
    fn search_event(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        let text = self.search.read(cx).value();
        let submitted = match event {
            InputEvent::PressEnter { .. } => true,
            InputEvent::Change => text.is_empty(),
            InputEvent::Focus | InputEvent::Blur => false,
        };
        if submitted {
            self.change_filter(|filter| text.trim().clone_into(&mut filter.text), cx);
        }
    }

    /// 条件を変え、変わったら最初のページから読む。
    fn change_filter(&mut self, change: impl FnOnce(&mut Filter), cx: &mut Context<Self>) {
        let before = self.filter.clone();
        change(&mut self.filter);
        if self.filter != before {
            self.load_first(cx);
            cx.notify();
        }
    }

    fn load_first(&mut self, cx: &mut Context<Self>) {
        self.cursors.clear();
        self.scroll_to_top();
        self.load(cx);
    }

    fn scroll_to_top(&self) {
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn next_page(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_none()
            && let Some(next) = self.page.as_ref().and_then(|page| page.next.clone())
        {
            self.cursors.push(next);
            self.scroll_to_top();
            self.load(cx);
        }
    }

    fn previous_page(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_none() && self.cursors.pop().is_some() {
            self.scroll_to_top();
            self.load(cx);
        }
    }

    /// 今のページを読む。前の読み込みの答えは待たない。見えていなければ、見えたときに読む。
    fn load(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        let Some(target) = self
            .renamed
            .clone()
            .or_else(|| self.github.read(cx).repository().cloned())
        else {
            return;
        };
        let (kind, filter) = (self.kind, self.filter.clone());
        let after = self.cursors.last().cloned();
        let trust = self.github.read(cx).trust().clone();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let read = async |repository: &RepositoryId| {
                let search = filter.search(kind, repository);
                let request = response::request(kind, repository, &search, after.as_deref());
                let data = cx.update(|cx| client::send(request, &trust, cx)).await?;
                response::read(data, Timestamp::now(), &TimeZone::system())
            };
            let mut page = read(&target).await;
            let renamed = page
                .as_ref()
                .ok()
                .and_then(|page| page.repository.clone())
                .filter(|now| !is_same(now, &target));
            if let Some(now) = &renamed {
                page = read(now).await;
            }
            this.update(cx, |this, cx| {
                this.loading = None;
                if renamed.is_some() {
                    this.renamed = renamed;
                }
                this.show(page, cx);
                this.catch_up(cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// GitHub の検索には、作ったものが数秒遅れて出る。まだ出ていなければ、少し待って読み直す。
    /// 絞り込みに合わずに出ないこともあるので、回数を限る。
    fn catch_up(&mut self, cx: &mut Context<Self>) {
        self.catching_up = None;
        let Some((number, left)) = self.awaited.take() else {
            return;
        };
        let shown = self
            .page
            .as_ref()
            .is_some_and(|page| page.items.iter().any(|item| item.number == number));
        if shown || left == 0 || self.failure.is_some() || !self.cursors.is_empty() {
            return;
        }
        self.awaited = Some((number, left - 1));
        self.catching_up = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CATCH_UP_INTERVAL).await;
            this.update(cx, Self::load).ok();
        }));
    }

    fn show(&mut self, page: client::Result<ItemPage>, cx: &mut Context<Self>) {
        match page {
            Ok(page) => {
                for item in &page.items {
                    let author = item.author.iter().map(|author| author.search_name.clone());
                    let assignees = item.assignees.iter().map(ToString::to_string);
                    self.known_people.extend(author.chain(assignees));
                    self.known_labels
                        .extend(item.labels.iter().map(|label| label.name.to_string()));
                }
                self.selected = self
                    .selected
                    .filter(|number| page.items.iter().any(|item| item.number == *number));
                self.page = Some(page);
                self.failure = None;
            }
            Err(failure) => self.failure = Some(failure),
        }
        cx.notify();
    }

    /// 読み直す。対象がなければ、リモートを読み直す。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let github = self.github.read(cx);
        if github.repository().is_some() {
            self.load(cx);
        } else {
            let git = github.git().clone();
            git.update(cx, GitState::refresh);
        }
    }

    fn items(&self) -> &[Item] {
        self.page.as_ref().map_or(&[], |page| &page.items)
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected?;
        self.items().iter().position(|item| item.number == selected)
    }

    fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        // 案内を出している間は、行が見えない。
        if self.failure.is_some() {
            return;
        }
        if let Some(item) = self.items().get(row) {
            self.selected = Some(item.number);
            self.scroll_handle
                .scroll_to_item(row, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected_row().map_or(0, |row| row.saturating_sub(1));
        self.select_row(row, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.items().len().saturating_sub(1);
        let row = self.selected_row().map_or(0, |row| (row + 1).min(last));
        self.select_row(row, cx);
    }

    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // 検索欄やボタンで打った Enter では開かない。
        if !self.focus_handle.is_focused(window) || self.failure.is_some() {
            cx.propagate();
        } else if let Some(number) = self.selected {
            self.open(number, cx);
        }
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_blocked(cx) {
            return;
        }
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    fn id(&self, number: u64, cx: &App) -> Option<ItemId> {
        Some(ItemId {
            repository: self.github.read(cx).repository()?.clone(),
            kind: self.kind,
            number,
        })
    }

    fn open(&self, number: u64, cx: &mut Context<Self>) {
        if let Some(id) = self.id(number, cx) {
            self.github
                .update(cx, |_, cx| cx.emit(GithubEvent::Open(id)));
        }
    }

    /// 条件や対象を変えても使えない状態か。案内だけを出す。
    fn is_blocked(&self, cx: &App) -> bool {
        self.github.read(cx).repository().is_none()
            || matches!(
                self.failure,
                Some(Failure::NotInstalled | Failure::NotAuthenticated)
            )
    }

    /// 検索欄と、絞り込み・読み直し・新規作成のボタン。
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let this = cx.entity();
        let filtering = self.filter
            != Filter {
                text: self.filter.text.clone(),
                ..Filter::default()
            };
        let kind = self.kind;
        h_flex()
            .flex_none()
            .p_1()
            .gap_0p5()
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.search)
                        .id("github-search")
                        .small()
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .child(
                Button::new("github-filter")
                    .ghost()
                    .small()
                    .icon(IconName::ListFilter)
                    .tooltip(tr!("絞り込み", "Filter", "필터"))
                    .selected(filtering)
                    .dropdown_menu(move |menu, window, cx| {
                        filter_menu::menu(menu, &this, window, cx)
                    }),
            )
            .child(
                Button::new("github-refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .tooltip(tr!("読み直す", "Refresh", "새로 고침"))
                    .loading(self.loading.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(
                Button::new("github-create")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .tooltip(match kind {
                        ItemKind::Issue => tr!("issue を作成…", "New issue…", "이슈 만들기…"),
                        ItemKind::PullRequest => tr!(
                            "プルリクエストを作成…",
                            "New pull request…",
                            "풀 리퀘스트 만들기…"
                        ),
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.github
                            .update(cx, |_, cx| cx.emit(GithubEvent::Create(kind)));
                    })),
            )
    }

    /// 対象のリモートを選ぶボタン。選べるものが 1 つなら出さない。
    fn render_remotes(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        if self.remotes.len() < 2 {
            return None;
        }
        let shown = self.github.read(cx).remote(cx)?.clone();
        let label = remote_label(&shown);
        let (github, remotes) = (self.github.clone(), self.remotes.clone());
        Some(
            div().flex_none().w_full().px_1().pb_1().child(
                Button::new("github-remote")
                    .outline()
                    .xsmall()
                    .w_full()
                    .label(label)
                    .dropdown_caret(true)
                    .tooltip(tr!("対象のリモート", "Remote to show", "대상 원격"))
                    .dropdown_menu(move |menu, _, _| {
                        remotes.iter().fold(menu, |menu, remote| {
                            let (github, name) = (github.clone(), remote.name().to_owned());
                            menu.item(
                                PopupMenuItem::new(remote_label(remote))
                                    .checked(*remote == shown)
                                    .on_click(move |_, _, cx| {
                                        github.update(cx, |github, cx| {
                                            github.choose_remote(name.clone(), cx);
                                        });
                                    }),
                            )
                        })
                    }),
            ),
        )
    }

    fn render_chips(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let chips = filter_menu::chips(self, cx);
        (!chips.is_empty()).then(|| {
            h_flex()
                .flex_none()
                .flex_wrap()
                .px_1()
                .pb_1()
                .gap_1()
                .children(chips)
        })
    }

    fn render_rows(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.focus_handle.is_focused(window);
        range
            .filter_map(|row| {
                let item = self.items().get(row)?;
                Some(self.render_row(row, item, focused, cx))
            })
            .collect()
    }

    fn render_row(
        &self,
        row: usize,
        item: &Item,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let number = item.number;
        let selected = self.selected == Some(number);
        let description = SharedString::from(row::description(item, self.kind, cx));
        let tooltip = description.clone();
        let this = cx.entity().downgrade();
        let url = self.id(number, cx).map(|id| id.url());
        ListItem::new(ElementId::Name(format!("github-item:{number}").into()))
            .h(row::height(item))
            .w_full()
            .py_0()
            .px_2()
            .rounded_none()
            .text_sm()
            .when(selected, |item| selected_row::highlight(item, focused, cx))
            .role(Role::ListItem)
            .accessibility_label(description)
            .aria_selected(selected)
            .child(row::content(item, self.kind, cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.select_row(row, cx)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus_handle.focus(window, cx);
                this.select_row(row, cx);
                if event.click_count() == 2 {
                    this.open(number, cx);
                }
            }))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                let menu = menu.item(PopupMenuItem::new(tr!("開く", "Open", "열기")).on_click(
                    move |_, _, cx| {
                        this.update(cx, |this, cx| this.open(number, cx)).ok();
                    },
                ));
                let Some(url) = url.clone() else {
                    return menu;
                };
                let copied = url.clone();
                menu.separator()
                    .item(
                        PopupMenuItem::new(tr!(
                            "GitHub で開く",
                            "Open on GitHub",
                            "GitHub에서 열기"
                        ))
                        .icon(IconName::ExternalLink)
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .item(
                        PopupMenuItem::new(tr!("URL をコピー", "Copy URL", "URL 복사"))
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            }),
                    )
            })
            .into_any_element()
    }

    fn render_items(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(failure) = &self.failure {
            return self
                .with_refresh(guidance::failure(failure, cx), cx)
                .into_any_element();
        }
        let Some(page) = &self.page else {
            return loading(cx).into_any_element();
        };
        if page.items.is_empty() {
            return guidance::message(self.empty_message(), cx).into_any_element();
        }
        let sizes = page
            .items
            .iter()
            .map(|item| size(px(0.), row::height(item)))
            .collect();
        div()
            .id("github-items")
            .role(Role::List)
            .size_full()
            .child(
                v_virtual_list(
                    cx.entity(),
                    "github-rows",
                    Rc::new(sizes),
                    |this, range, window, cx| this.render_rows(range, window, cx),
                )
                .track_scroll(&self.scroll_handle),
            )
            .vertical_scrollbar(&self.scroll_handle)
            .into_any_element()
    }

    fn with_refresh(&self, guidance: gpui_kit::Div, cx: &Context<Self>) -> gpui_kit::Div {
        // 読み直している間は、押しても変わらないことが分かるようにする。
        if self.loading.is_some() {
            guidance.child(tr!("読み込んでいます…", "Loading…", "불러오는 중…"))
        } else {
            guidance.child(guidance::refresh_button(
                cx.listener(|this, _, _, cx| this.refresh(cx)),
            ))
        }
    }

    fn empty_message(&self) -> &'static str {
        if self.filter != Filter::default() {
            return tr!(
                "一致するものはありません",
                "No matches",
                "일치하는 항목이 없습니다"
            );
        }
        match self.kind {
            ItemKind::Issue => tr!(
                "未解決の issue はありません",
                "No open issues",
                "열린 이슈가 없습니다"
            ),
            ItemKind::PullRequest => tr!(
                "未解決のプルリクエストはありません",
                "No open pull requests",
                "열린 풀 리퀘스트가 없습니다"
            ),
        }
    }

    /// 件数と、ページを送るボタン。
    fn render_footer(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let page = self.page.as_ref().filter(|_| self.failure.is_none())?;
        let theme = cx.theme();
        let count = page.count;
        let first = self.cursors.len() * PAGE_SIZE;
        let label = if page.items.is_empty() {
            let items = plural(count, "item", "items");
            tr_format!("{count} 件", "{count} {items}", "{count}개")
        } else {
            let (from, to) = (first + 1, first + page.items.len());
            tr_format!(
                "{count} 件中 {from}–{to}",
                "{from}–{to} of {count}",
                "{count}개 중 {from}–{to}"
            )
        };
        let loading = self.loading.is_some();
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .border_t_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    h_flex()
                        .w_full()
                        .p_1()
                        .gap_1()
                        .child(
                            Button::new("github-previous-page")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronLeft)
                                .tooltip(tr!("前のページ", "Previous page", "이전 페이지"))
                                .disabled(loading || self.cursors.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| this.previous_page(cx))),
                        )
                        .child(
                            div()
                                .id("github-count")
                                .role(Role::Status)
                                .test_support()
                                .aria_label(label.clone())
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_center()
                                .child(label),
                        )
                        .child(
                            Button::new("github-next-page")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronRight)
                                .tooltip(tr!("次のページ", "Next page", "다음 페이지"))
                                .disabled(loading || page.next.is_none())
                                .on_click(cx.listener(|this, _, _, cx| this.next_page(cx))),
                        ),
                )
                .when(count > SEARCH_LIMIT, |this| {
                    let text = tr!(
                        "見られるのは最初の 1,000 件までです。条件を絞り込んでください",
                        "Only the first 1,000 can be shown. Narrow the filter",
                        "처음 1,000개까지만 볼 수 있습니다. 조건을 좁히십시오"
                    );
                    this.child(
                        div()
                            .id("github-limit")
                            .role(Role::Status)
                            .test_support()
                            .aria_label(text)
                            .w_full()
                            .px_2()
                            .pb_1()
                            .child(text),
                    )
                }),
        )
    }
}

impl Focusable for ItemList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ItemList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut context = KeyContext::default();
        context.add(CONTEXT);
        context.add(LIST);
        let frame = v_flex()
            .key_context(context)
            .track_focus(&self.focus_handle)
            .size_full()
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::activate))
            .on_action(cx.listener(Self::focus_search));
        if self.is_blocked(cx) {
            let github = self.github.read(cx);
            return frame.child(match &self.failure {
                Some(failure) => self.with_refresh(guidance::failure(failure, cx), cx),
                None if github.git().read(cx).is_loading() => loading(cx),
                None => self.with_refresh(guidance::no_repository(cx), cx),
            });
        }
        frame
            .child(self.render_toolbar(cx))
            .children(self.render_remotes(cx))
            .children(self.render_chips(cx))
            .child(div().flex_1().min_h_0().child(self.render_items(cx)))
            .children(self.render_footer(cx))
    }
}

fn loading(cx: &App) -> gpui_kit::Div {
    guidance::message(tr!("読み込んでいます…", "Loading…", "불러오는 중…"), cx)
}

fn search_label() -> &'static str {
    tr!(
        "題と本文を検索（Enter）",
        "Search title and body (Enter)",
        "제목과 본문 검색(Enter)"
    )
}

/// リモートの名前と、そのリポジトリ。
fn remote_label(remote: &GithubRemote) -> String {
    format!("{}: {}", remote.name(), remote.repository())
}

/// 名前の大文字と小文字は、GitHub では区別されない。
fn is_same(a: &RepositoryId, b: &RepositoryId) -> bool {
    a.owner.eq_ignore_ascii_case(&b.owner) && a.name.eq_ignore_ascii_case(&b.name)
}

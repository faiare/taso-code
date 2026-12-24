//! Git のツールウィンドウの左に出す、ブランチとタグの一覧。
//!
//! ローカル・リモート・タグを切り替えて、1 種類ずつ平らに並べる。

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window, div, prelude::FluentBuilder as _, px,
    uniform_list,
};

use super::branch_rows::{self, BranchRow, split_name};
use super::{Activate, FocusSearch, ROW_HEIGHT, SelectNext, SelectPrevious, message, unix_now};
use crate::git::{LogScope, Ref, RefKind, compact_age, short_rev};
use crate::git_menus;
use crate::git_state::{GitState, Loaded};
use crate::localization::{self, tr, tr_format};

/// 切り替える種類。並べる順。
const KINDS: [RefKind; 3] = [RefKind::LocalBranch, RefKind::RemoteBranch, RefKind::Tag];

pub enum BranchListEvent {
    /// 選んだ行の指すコミットを見せる。
    Reveal(String),
    /// ログをこの範囲に絞る。
    ShowOnly(LogScope),
}

impl EventEmitter<BranchListEvent> for BranchList {}

/// 選んでいる行。読み直しても追えるように、名前で覚える。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Selection {
    Detached,
    Ref(RefKind, String),
}

pub struct BranchList {
    state: Entity<GitState>,
    /// 最後に行を作ったときの読み込み結果。変わったら作り直す。
    shown: Arc<Loaded>,
    kind: RefKind,
    filter: Entity<InputState>,
    rows: Vec<BranchRow>,
    selected: Option<Selection>,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl BranchList {
    pub fn new(state: Entity<GitState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(&mut input, filter_label, window, cx);
            input
        });
        let subscriptions = [
            cx.observe(&state, |this, state, cx| {
                let loaded = state.read(cx).loaded();
                if !Arc::ptr_eq(&this.shown, loaded) {
                    this.shown = loaded.clone();
                    this.rebuild(cx);
                }
            }),
            cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild(cx);
                    this.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
                }
            }),
        ];
        let mut this = Self {
            shown: state.read(cx).loaded().clone(),
            state,
            kind: RefKind::LocalBranch,
            filter,
            rows: Vec::new(),
            selected: None,
            scroll_handle: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value();
        self.rows = branch_rows::rows(self.shown.snapshot(), self.kind, &filter);
        cx.notify();
    }

    fn show_kind(&mut self, kind: RefKind, cx: &mut Context<Self>) {
        self.kind = kind;
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.rebuild(cx);
    }

    fn ref_at(&self, row: usize) -> Option<&Ref> {
        match self.rows.get(row)? {
            BranchRow::Ref { ix, .. } => self.shown.snapshot().refs().get(*ix),
            BranchRow::Detached { .. } => None,
        }
    }

    fn selection_at(&self, row: usize) -> Option<Selection> {
        match self.rows.get(row)? {
            BranchRow::Detached { .. } => Some(Selection::Detached),
            BranchRow::Ref { .. } => self
                .ref_at(row)
                .map(|r| Selection::Ref(r.kind(), r.name().to_owned())),
        }
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        (0..self.rows.len()).find(|row| self.selection_at(*row).as_ref() == Some(selected))
    }

    fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let oid = match self.rows.get(row) {
            Some(BranchRow::Detached { oid }) => oid.clone(),
            Some(BranchRow::Ref { ix, .. }) => self.shown.snapshot().refs()[*ix].oid().to_owned(),
            None => return,
        };
        self.selected = self.selection_at(row);
        self.scroll_handle
            .scroll_to_item(row, ScrollStrategy::Nearest);
        cx.emit(BranchListEvent::Reveal(oid));
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected_row().map_or(0, |row| row.saturating_sub(1));
        self.select_row(row, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.rows.len().saturating_sub(1);
        let row = self.selected_row().map_or(0, |row| (row + 1).min(last));
        self.select_row(row, cx);
    }

    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // 検索欄で打った Enter では、チェックアウトしない。
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
        } else if let Some(row) = self.selected_row() {
            self.check_out(row, window, cx);
        }
    }

    fn check_out(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.ref_at(row).cloned() {
            git_menus::check_out_ref(&self.state, &r, window, cx);
        }
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.focus(window, cx));
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = unix_now();
        let selected = self.selected_row();
        range
            .filter_map(|row| match self.rows.get(row)? {
                BranchRow::Detached { oid } => {
                    Some(self.render_detached(row, oid, selected == Some(row), cx))
                }
                BranchRow::Ref { current, .. } => {
                    let r = self.ref_at(row)?;
                    Some(self.render_ref(row, r, *current, selected == Some(row), now, cx))
                }
            })
            .collect()
    }

    /// 選択とフォーカスを受ける、行の枠。
    fn row(
        &self,
        row: usize,
        id: String,
        label: String,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> ListItem {
        let focus_handle = self.focus_handle.clone();
        ListItem::new(ElementId::Name(id.into()))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_2()
            .pr_2()
            .rounded_none()
            .text_sm()
            .selected(selected)
            .role(Role::ListItem)
            .accessibility_label(label)
            .aria_selected(selected)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.select_row(row, cx)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                focus_handle.focus(window, cx);
                if event.click_count() == 2 {
                    this.check_out(row, window, cx);
                } else {
                    this.select_row(row, cx);
                }
            }))
    }

    fn render_detached(
        &self,
        row: usize,
        oid: &str,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rev = short_rev(oid);
        let label = tr_format!(
            "ブランチなし（{rev}）",
            "Detached HEAD ({rev})",
            "분리된 HEAD({rev})"
        );
        self.row(row, "detached".to_owned(), label.clone(), selected, cx)
            .child(
                h_flex()
                    .min_w_0()
                    .gap_1p5()
                    .child(current_marker(true, cx))
                    .child(div().min_w_0().truncate().font_semibold().child(label)),
            )
            .into_any_element()
    }

    fn render_ref(
        &self,
        row: usize,
        r: &Ref,
        current: bool,
        selected: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (prefix, name) = split_name(r.name());
        let track = track_label(r);
        let full_name = r.name();
        let label = if current {
            tr_format!(
                "{full_name}、現在のブランチ",
                "{full_name}, current branch",
                "{full_name}, 현재 브랜치"
            )
        } else {
            full_name.to_owned()
        };
        let tooltip = tooltip_text(r, current);
        let state = self.state.clone();
        let this = cx.entity().downgrade();
        let menu_ref = r.clone();
        let show_only = if r.kind() == RefKind::Tag {
            tr!(
                "このタグまでのログだけを表示",
                "Show only the log up to this tag",
                "이 태그까지의 로그만 보기"
            )
        } else {
            tr!(
                "このブランチのログだけを表示",
                "Show only this branch's log",
                "이 브랜치의 로그만 보기"
            )
        };
        self.row(row, row_id(r), label, selected, cx)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(current_marker(current, cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .when(current, gpui_kit::component::StyledExt::font_semibold)
                            // 狭いときは、名前より先に接頭辞を縮める。
                            .when(!prefix.is_empty(), |this| {
                                this.child(
                                    div()
                                        .flex_shrink(1_000.)
                                        .min_w_0()
                                        .truncate()
                                        .text_color(muted)
                                        .child(prefix.to_owned()),
                                )
                            })
                            .child(div().min_w_0().truncate().child(name.to_owned())),
                    )
                    .when(!track.is_empty(), |this| {
                        this.child(div().flex_none().text_xs().child(track))
                    })
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .child(compact_age(now, r.timestamp())),
                    ),
            )
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .context_menu(move |menu, _, cx| {
                let this = this.clone();
                let scope = menu_ref.scope();
                let menu = menu
                    .item(PopupMenuItem::new(show_only).on_click(move |_, _, cx| {
                        this.update(cx, |_, cx| {
                            cx.emit(BranchListEvent::ShowOnly(scope.clone()));
                        })
                        .ok();
                    }))
                    .separator();
                git_menus::ref_menu(menu, &state, &menu_ref, cx)
            })
            .into_any_element()
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filter = self.filter.read(cx).value();
        let filtering = !filter.trim().is_empty();
        let snapshot = self.shown.snapshot();
        TabBar::new("branch-kinds")
            .segmented()
            .xsmall()
            .w_full()
            .selected_index(
                KINDS
                    .iter()
                    .position(|kind| *kind == self.kind)
                    .unwrap_or(0),
            )
            .children(KINDS.map(|kind| {
                let label = kind_label(kind);
                // 検索中は、ほかの種類にも見つかったかが分かるように数を添える。
                let label = if filtering {
                    format!("{label} {}", branch_rows::count(snapshot, kind, &filter))
                } else {
                    label.to_owned()
                };
                Tab::new().flex_1().label(label)
            }))
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.show_kind(KINDS[*ix], cx);
            }))
    }

    fn empty_message(&self, cx: &App) -> &'static str {
        if self.filter.read(cx).value().trim().is_empty() {
            match self.kind {
                RefKind::LocalBranch => tr!(
                    "ブランチはまだありません",
                    "No branches yet",
                    "아직 브랜치가 없습니다"
                ),
                RefKind::RemoteBranch => tr!(
                    "リモートのブランチはありません",
                    "No remote branches",
                    "원격 브랜치가 없습니다"
                ),
                RefKind::Tag => tr!("タグはありません", "No tags", "태그가 없습니다"),
            }
        } else {
            tr!(
                "一致するものはありません",
                "No matches",
                "일치하는 항목이 없습니다"
            )
        }
    }
}

impl Focusable for BranchList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for BranchList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let list = if self.rows.is_empty() {
            message(self.empty_message(cx), muted).into_any_element()
        } else {
            div()
                .id("branches")
                .role(Role::List)
                .track_focus(&self.focus_handle)
                .size_full()
                .child(
                    uniform_list(
                        "branch-rows",
                        self.rows.len(),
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
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::activate))
            .on_action(cx.listener(Self::focus_search))
            .child(
                div().p_1().child(
                    Input::new(&self.filter)
                        .small()
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .child(div().px_1().pb_1().child(self.render_tabs(cx)))
            .child(div().flex_1().min_h_0().child(list))
    }
}

fn filter_label() -> &'static str {
    tr!(
        "ブランチ・タグを検索",
        "Search branches and tags",
        "브랜치 및 태그 검색"
    )
}

fn kind_label(kind: RefKind) -> &'static str {
    match kind {
        RefKind::LocalBranch => tr!("ローカル", "Local", "로컬"),
        RefKind::RemoteBranch => tr!("リモート", "Remote", "원격"),
        RefKind::Tag => tr!("タグ", "Tags", "태그"),
    }
}

/// 行の `ElementId`。
fn row_id(r: &Ref) -> String {
    let kind = match r.kind() {
        RefKind::LocalBranch => "local",
        RefKind::RemoteBranch => "remote",
        RefKind::Tag => "tag",
    };
    format!("ref:{kind}:{}", r.name())
}

/// 今いるブランチに付ける点。ほかの行でも、名前の位置を揃えるために場所を取る。
fn current_marker(current: bool, cx: &App) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(6.))
        .rounded_full()
        .when(current, |this| this.bg(cx.theme().primary))
}

/// 上流との差。差がなければ空。
fn track_label(r: &Ref) -> SharedString {
    match (r.ahead(), r.behind()) {
        (0, 0) => String::new(),
        (ahead, 0) => format!("↑{ahead}"),
        (0, behind) => format!("↓{behind}"),
        (ahead, behind) => format!("↑{ahead} ↓{behind}"),
    }
    .into()
}

/// 行に収まらない名前と、上流。
fn tooltip_text(r: &Ref, current: bool) -> SharedString {
    let mut lines = vec![r.name().to_owned()];
    if let Some(upstream) = r.upstream() {
        lines.push(tr_format!(
            "上流: {upstream}",
            "Upstream: {upstream}",
            "업스트림: {upstream}"
        ));
    }
    if !current {
        lines.push(
            tr!(
                "ダブルクリックでチェックアウト",
                "Double-click to check out",
                "두 번 클릭하여 체크아웃"
            )
            .to_owned(),
        );
    }
    lines.join("\n").into()
}

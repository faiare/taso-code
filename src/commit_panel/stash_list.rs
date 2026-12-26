//! スタッシュの一覧と、選んだスタッシュに入っているファイル。

use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, Role,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    UniformListScrollHandle, Window, div, px, relative, uniform_list,
};

use crate::git::{Comparison, Operation, Stash, StashFiles, relative_time};
use crate::git_dialogs::{self, Confirmation};
use crate::git_log::change_list::{ChangeList, ChangeListEvent, Section, SectionKind};
use crate::git_log::change_rows::ChangeLayout;
use crate::git_log::{ROW_HEIGHT, SelectNext, SelectPrevious, message};
use crate::git_state::GitState;
use crate::localization::{tr, tr_format};

pub struct StashList {
    state: Entity<GitState>,
    /// 画面に出しているか。出すまでは読まない。
    active: bool,
    /// 最後に読み始めたときの、[`GitState::full_reloads`]。
    read_at: Option<u64>,
    /// 読み終えるまでは `None`。読み直している間は、前のものを出しておく。
    stashes: Option<Result<Vec<Stash>, SharedString>>,
    selected: Option<String>,
    files: Entity<ChangeList>,
    reading: Option<Task<()>>,
    reading_files: Option<Task<()>>,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<ChangeListEvent> for StashList {}

impl StashList {
    pub fn new(state: Entity<GitState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let files = cx.new(|cx| ChangeList::new(state.clone(), window, cx));
        let subscriptions = [
            cx.observe(&state, |this, _, cx| {
                this.read_if_stale(cx);
                cx.notify();
            }),
            cx.subscribe(&files, |_, _, event: &ChangeListEvent, cx| {
                cx.emit(event.clone());
            }),
        ];
        Self {
            state,
            active: false,
            read_at: None,
            stashes: None,
            selected: None,
            files,
            reading: None,
            reading_files: None,
            scroll_handle: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        self.read_if_stale(cx);
    }

    pub fn set_layout(&mut self, layout: ChangeLayout, cx: &mut Context<Self>) {
        self.files
            .update(cx, |files, cx| files.set_layout(layout, cx));
    }

    /// 選んでいるスタッシュの、ファイルの一覧。
    pub fn files(&self) -> &Entity<ChangeList> {
        &self.files
    }

    fn read_if_stale(&mut self, cx: &mut Context<Self>) {
        let now = self.state.read(cx).full_reloads();
        if !self.active || self.read_at == Some(now) {
            return;
        }
        self.read_at = Some(now);
        let stashes = self.state.update(cx, |state, cx| state.stashes(cx));
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = stashes.await.map_err(|error| error.to_string().into());
            this.update(cx, |this, cx| {
                this.reading = None;
                this.stashes = Some(result);
                this.keep_selection(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn stashes(&self) -> &[Stash] {
        match &self.stashes {
            Some(Ok(stashes)) => stashes,
            Some(Err(_)) | None => &[],
        }
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        self.stashes()
            .iter()
            .position(|stash| stash.oid() == selected)
    }

    /// 選んでいたスタッシュがなくなっていたら、いちばん新しいものを選ぶ。
    fn keep_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected_row().is_some() {
            return;
        }
        self.selected = None;
        self.reading_files = None;
        if self.stashes().is_empty() {
            self.show_files(StashFiles::default(), cx);
        } else {
            self.select(0, cx);
        }
    }

    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(stash) = self.stashes().get(row).cloned() else {
            return;
        };
        self.scroll_handle
            .scroll_to_item(row, ScrollStrategy::Nearest);
        if self.selected.as_deref() == Some(stash.oid()) {
            return;
        }
        self.selected = Some(stash.oid().to_owned());
        let files = self
            .state
            .update(cx, |state, cx| state.stash_files(stash, cx));
        // 読んでいる間にほかのものを選んだら、前の読み込みは落とす。
        self.reading_files = Some(cx.spawn(async move |this, cx| {
            let result = files.await;
            this.update(cx, |this, cx| match result {
                Ok(files) => this.show_files(files, cx),
                Err(error) => {
                    this.show_files(StashFiles::default(), cx);
                    this.state.update(cx, |_, cx| {
                        cx.emit(crate::notifications::Notice::error(error.to_string()));
                    });
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn show_files(&mut self, files: StashFiles, cx: &mut Context<Self>) {
        let section = |kind, comparisons: Vec<Comparison>| {
            let revisions = comparisons.first()?.revisions().clone();
            Some(Section {
                kind,
                revisions,
                files: comparisons.iter().map(|it| it.file().clone()).collect(),
            })
        };
        let sections = [
            section(SectionKind::Stash, files.tracked),
            section(SectionKind::StashUntracked, files.untracked),
        ];
        self.files.update(cx, |list, cx| {
            list.show(sections.into_iter().flatten().collect(), cx);
        });
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected_row().map_or(0, |row| row.saturating_sub(1));
        self.select(row, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.stashes().len().saturating_sub(1);
        let row = self.selected_row().map_or(0, |row| (row + 1).min(last));
        self.select(row, cx);
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |now| i64::try_from(now.as_secs()).unwrap_or(i64::MAX));
        range
            .filter_map(|row| Some((row, self.stashes().get(row)?.clone())))
            .map(|(row, stash)| self.render_stash(row, &stash, now, cx))
            .collect()
    }

    fn render_stash(
        &self,
        row: usize,
        stash: &Stash,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.selected.as_deref() == Some(stash.oid());
        let (state, oid) = (self.state.clone(), stash.oid().to_owned());
        let title = stash.message().to_owned();
        ListItem::new(ElementId::Name(format!("stash:{oid}").into()))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .px_2()
            .rounded_none()
            .text_sm()
            .selected(selected)
            .role(Role::ListItem)
            .accessibility_label(title.clone())
            .aria_selected(selected)
            .child(
                h_flex()
                    .size_full()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(relative_time(now, stash.timestamp(), stash.date())),
                    ),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.select(row, cx)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_handle.focus(window, cx);
                this.select(row, cx);
            }))
            .context_menu(move |menu, _, cx| {
                let busy = state.read(cx).running().is_some();
                Action::ALL.into_iter().fold(menu, |menu, action| {
                    let (state, oid, title) = (state.clone(), oid.clone(), title.clone());
                    menu.item(PopupMenuItem::new(action.label()).disabled(busy).on_click(
                        move |_, window, cx| {
                            action.run(&state, &oid, &title, window, cx);
                        },
                    ))
                })
            })
            .into_any_element()
    }

    /// 選んでいるスタッシュの操作。
    fn render_actions(&self, cx: &App) -> impl IntoElement {
        let selected = self
            .selected_row()
            .and_then(|row| self.stashes().get(row))
            .cloned();
        let busy = self.state.read(cx).running().is_some();
        h_flex()
            .flex_none()
            .p_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(Action::ALL.map(|action| {
                let (state, selected) = (self.state.clone(), selected.clone());
                Button::new(action.id())
                    .ghost()
                    .xsmall()
                    .label(action.label())
                    .tooltip(action.tooltip())
                    .disabled(busy || selected.is_none())
                    .on_click(move |_, window, cx| {
                        if let Some(stash) = &selected {
                            action.run(&state, stash.oid(), stash.message(), window, cx);
                        }
                    })
            }))
    }
}

/// スタッシュの操作。
#[derive(Clone, Copy)]
enum Action {
    Apply,
    Pop,
    Drop,
}

impl Action {
    const ALL: [Self; 3] = [Self::Apply, Self::Pop, Self::Drop];

    fn id(self) -> &'static str {
        match self {
            Self::Apply => "stash-apply",
            Self::Pop => "stash-pop",
            Self::Drop => "stash-drop",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Apply => tr!("適用", "Apply", "적용"),
            Self::Pop => tr!("取り出し", "Pop", "꺼내기"),
            Self::Drop => tr!("削除…", "Delete…", "삭제…"),
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Self::Apply => tr!(
                "作業ツリーに戻し、スタッシュは残す",
                "Restore the changes and keep the stash",
                "작업 트리에 복원하고 스태시는 유지"
            ),
            Self::Pop => tr!(
                "作業ツリーに戻し、スタッシュを消す",
                "Restore the changes and delete the stash",
                "작업 트리에 복원하고 스태시는 삭제"
            ),
            Self::Drop => tr!(
                "作業ツリーに戻さずに、スタッシュを消す",
                "Delete the stash without restoring the changes",
                "작업 트리에 복원하지 않고 스태시 삭제"
            ),
        }
    }

    fn run(
        self,
        state: &Entity<GitState>,
        oid: &str,
        title: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let oid = oid.to_owned();
        let operation = match self {
            Self::Apply => Operation::StashApply { oid },
            Self::Pop => Operation::StashPop { oid },
            Self::Drop => {
                let title = title.to_owned();
                git_dialogs::confirm(
                    state.clone(),
                    move || Confirmation {
                        title: tr_format!(
                            "スタッシュ「{title}」を削除しますか？",
                            "Delete the stash “{title}”?",
                            "스태시 ‘{title}’을(를) 삭제하시겠습니까?"
                        ),
                        description: tr!(
                            "入っている変更は失われます。",
                            "The changes in it will be lost.",
                            "들어 있는 변경 사항을 잃게 됩니다."
                        )
                        .to_owned(),
                        ok_label: tr!("削除", "Delete", "삭제"),
                    },
                    Operation::StashDrop { oid },
                    window,
                    cx,
                );
                return;
            }
        };
        state.update(cx, |state, cx| state.run(operation, cx));
    }
}

impl Focusable for StashList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for StashList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let list = match &self.stashes {
            None => message(tr!("読み込んでいます…", "Loading…", "불러오는 중…"), muted)
                .into_any_element(),
            Some(Err(error)) => message(error.clone(), cx.theme().danger).into_any_element(),
            Some(Ok(stashes)) if stashes.is_empty() => message(
                tr!("スタッシュはありません", "No stashes", "스태시가 없습니다"),
                muted,
            )
            .into_any_element(),
            Some(Ok(stashes)) => div()
                .id("stashes")
                .role(Role::List)
                .size_full()
                .child(
                    uniform_list(
                        "stash-rows",
                        stashes.len(),
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            this.render_rows(range, cx)
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.scroll_handle),
                )
                .vertical_scrollbar(&self.scroll_handle)
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .child(self.render_actions(cx))
            .child(
                div()
                    .flex_none()
                    .h(relative(0.35))
                    .track_focus(&self.focus_handle)
                    .child(list),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.files.clone()),
            )
    }
}

//! Git のツールウィンドウの右に出す、変わったファイルの一覧。
//!
//! 選んだファイルは、ダブルクリックか Enter で新旧を比べる。コミットしていない変更なら、
//! Space でステージするかどうかを切り替える。

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, WeakEntity, Window, actions, div,
    prelude::FluentBuilder as _, px, uniform_list,
};

use super::{Activate, FocusSearch, ROW_HEIGHT, SelectNext, SelectPrevious, message};
use crate::git::{ChangeKind, ChangedFile, Comparison, HistoryTarget, Revisions};
use crate::git_menus;
use crate::git_state::GitState;
use crate::localization::{self, tr, tr_format};

actions!(git_changes, [ToggleStaged]);

pub const CONTEXT: &str = "GitChanges";

pub enum ChangeListEvent {
    /// 選んだファイルの新旧を比べる。
    Compare(Comparison),
    /// リポジトリの最上位からのパスのファイルを、エディタで開く。
    Open(String),
    ShowHistory(HistoryTarget),
}

impl EventEmitter<ChangeListEvent> for ChangeList {}

/// 見出しの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Staged,
    Unstaged,
    /// コミットの変更のうち、履歴を出しているファイルのもの。
    HistoryFile,
    /// コミットの変更のうち、履歴を出しているディレクトリの中のもの。
    HistoryDirectory,
    /// コミットのすべての変更。
    Commit,
}

impl SectionKind {
    /// 行の `ElementId` に使う名前。同じファイルが複数の見出しの下に並ぶことがある。
    fn key(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::HistoryFile | Self::HistoryDirectory => "history",
            Self::Commit => "commit",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Staged => tr!("ステージ済み", "Staged changes", "스테이지된 변경 사항"),
            Self::Unstaged => tr!(
                "ステージしていない変更",
                "Unstaged changes",
                "스테이지되지 않은 변경 사항"
            ),
            Self::HistoryFile => tr!(
                "このファイルの変更",
                "Changes to this file",
                "이 파일의 변경 사항"
            ),
            Self::HistoryDirectory => tr!(
                "このディレクトリの変更",
                "Changes in this directory",
                "이 디렉터리의 변경 사항"
            ),
            Self::Commit => tr!("変更されたファイル", "Changed files", "변경된 파일"),
        }
    }
}

/// 見出しと、その下に並べるファイル。
pub struct Section {
    pub kind: SectionKind,
    pub revisions: Revisions,
    pub files: Vec<ChangedFile>,
}

/// 一覧の 1 行。
enum ChangeRow {
    Heading {
        kind: SectionKind,
        /// 出しているファイルをまとめてステージする、またはステージを取り消す対象。
        comparisons: Vec<Comparison>,
    },
    File {
        id: SharedString,
        /// 上にある見出し。
        section: SectionKind,
        comparison: Comparison,
    },
}

pub struct ChangeList {
    state: Entity<GitState>,
    sections: Vec<Section>,
    filter: Entity<InputState>,
    rows: Vec<ChangeRow>,
    selected: Option<SharedString>,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
    _filter_changed: Subscription,
}

impl ChangeList {
    pub fn new(state: Entity<GitState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            localization::set_placeholder(&mut input, filter_label, window, cx);
            input
        });
        let filter_changed = cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.rebuild(cx);
            }
        });
        Self {
            state,
            sections: Vec::new(),
            filter,
            rows: Vec::new(),
            selected: None,
            scroll_handle: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
            _filter_changed: filter_changed,
        }
    }

    /// 別のものの変更に入れ替えて、先頭から出す。
    pub fn show(&mut self, sections: Vec<Section>, cx: &mut Context<Self>) {
        self.sections = sections;
        self.selected = None;
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.rebuild(cx);
    }

    /// 同じものの、読み直した変更に差し替える。
    pub fn update_sections(&mut self, sections: Vec<Section>, cx: &mut Context<Self>) {
        self.sections = sections;
        self.rebuild(cx);
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value().to_lowercase();
        let terms: Vec<&str> = filter.split_whitespace().collect();
        let place = self.selected_place();
        let mut rows = Vec::new();
        for section in &self.sections {
            let comparisons: Vec<Comparison> = section
                .files
                .iter()
                .filter(|file| {
                    let path = file.path().to_lowercase();
                    terms.iter().all(|term| path.contains(term))
                })
                .map(|file| Comparison::new(section.revisions.clone(), file.clone()))
                .collect();
            if comparisons.is_empty() {
                continue;
            }
            rows.push(ChangeRow::Heading {
                kind: section.kind,
                comparisons: comparisons.clone(),
            });
            rows.extend(comparisons.into_iter().map(|comparison| ChangeRow::File {
                id: format!("change:{}:{}", section.kind.key(), comparison.file().path()).into(),
                section: section.kind,
                comparison,
            }));
        }
        self.rows = rows;
        // 選んでいたファイルがなくなったら（ステージしたときなど）、同じ見出しの下でその位置に
        // 来たファイルを選び、続けて操作できるようにする。
        if let Some((section, ix)) = place
            && self.selected_row().is_none()
        {
            let files = self.files_in(section);
            self.selected = files.get(ix).or(files.last()).copied().cloned();
        }
        cx.notify();
    }

    fn file_at(&self, row: usize) -> Option<(&SharedString, &Comparison)> {
        match self.rows.get(row)? {
            ChangeRow::File { id, comparison, .. } => Some((id, comparison)),
            ChangeRow::Heading { .. } => None,
        }
    }

    /// 出しているファイルの行の id。
    #[cfg(test)]
    pub fn file_ids(&self) -> Vec<String> {
        (0..self.rows.len())
            .filter_map(|row| self.file_at(row))
            .map(|(id, _)| id.to_string())
            .collect()
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        (0..self.rows.len()).find(|row| self.file_at(*row).is_some_and(|(id, _)| id == selected))
    }

    /// 見出し `section` の下のファイルの行の id。
    fn files_in(&self, section: SectionKind) -> Vec<&SharedString> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                ChangeRow::File {
                    id, section: of, ..
                } if *of == section => Some(id),
                _ => None,
            })
            .collect()
    }

    /// 選んでいるファイルの見出しと、その下での位置。
    fn selected_place(&self) -> Option<(SectionKind, usize)> {
        let ChangeRow::File { id, section, .. } = self.rows.get(self.selected_row()?)? else {
            return None;
        };
        let ix = self.files_in(*section).iter().position(|of| *of == id)?;
        Some((*section, ix))
    }

    pub fn selected_comparison(&self) -> Option<&Comparison> {
        self.file_at(self.selected_row()?)
            .map(|(_, comparison)| comparison)
    }

    fn select(&mut self, id: SharedString, cx: &mut Context<Self>) {
        self.selected = Some(id);
        if let Some(row) = self.selected_row() {
            self.scroll_handle
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let end = self.selected_row().unwrap_or(self.rows.len());
        let previous = (0..end).rev().find_map(|row| self.file_at(row));
        if let Some(id) = previous.map(|(id, _)| id.clone()) {
            self.select(id, cx);
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.selected_row().map_or(0, |row| row + 1);
        let next = (start..self.rows.len()).find_map(|row| self.file_at(row));
        if let Some(id) = next.map(|(id, _)| id.clone()) {
            self.select(id, cx);
        }
    }

    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // 検索欄で打った Enter では、比較を開かない。
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
        } else if let Some(comparison) = self.selected_comparison().cloned() {
            cx.emit(ChangeListEvent::Compare(comparison));
        }
    }

    fn toggle_staged(&mut self, _: &ToggleStaged, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(comparison) = self.selected_comparison().cloned() {
            git_menus::toggle_staged(&self.state, &[comparison], cx);
        }
    }

    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.filter
            .update(cx, |filter, cx| filter.focus(window, cx));
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.rows[range]
            .iter()
            .map(|row| match row {
                ChangeRow::Heading { kind, comparisons } => {
                    self.render_heading(*kind, comparisons, cx)
                }
                ChangeRow::File { id, comparison, .. } => self.render_file(id, comparison, cx),
            })
            .collect()
    }

    /// 見出し。コミットしていない変更なら、下のファイルをまとめてステージする・取り消すボタンを付ける。
    fn render_heading(
        &self,
        kind: SectionKind,
        comparisons: &[Comparison],
        cx: &App,
    ) -> AnyElement {
        let (title, count) = (kind.title(), comparisons.len());
        h_flex()
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_2()
            .justify_between()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(tr_format!(
                "{title}（{count}）",
                "{title} ({count})",
                "{title}({count})"
            )))
            .children(stage_button(
                &self.state,
                "all",
                comparisons,
                [
                    tr!(
                        "表示中のファイルをすべてステージ",
                        "Stage all shown files",
                        "표시된 파일 모두 스테이지"
                    ),
                    tr!(
                        "表示中のファイルをすべてアンステージ",
                        "Unstage all shown files",
                        "표시된 파일 모두 스테이지 해제"
                    ),
                ],
                cx,
            ))
            .into_any_element()
    }

    fn render_file(
        &self,
        id: &SharedString,
        comparison: &Comparison,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let file = comparison.file();
        let (dir, name) = file.dir_and_name();
        let selected = self.selected.as_ref() == Some(id);
        let muted = cx.theme().muted_foreground;
        let this = cx.entity().downgrade();
        let state = self.state.clone();
        let (clicked, right_clicked) = (id.clone(), id.clone());
        let (opened, from_menu) = (comparison.clone(), comparison.clone());
        ListItem::new(ElementId::Name(id.clone()))
            .group("change")
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .px_2()
            .rounded_none()
            .text_sm()
            .selected(selected)
            .role(Role::ListItem)
            .accessibility_label(file.path().to_owned())
            .aria_selected(selected)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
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
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(match file.old_path() {
                                Some(old) => format!("{dir}  ← {old}"),
                                None => dir.to_owned(),
                            }),
                    )
                    // ふだんは隠しておく。同じ操作は、Space と右クリックメニューからもできる。
                    .children(
                        stage_button(
                            &self.state,
                            id,
                            std::slice::from_ref(comparison),
                            [tr!("ステージ（Space）", "Stage (Space)", "스테이지(Space)"), tr!("アンステージ（Space）", "Unstage (Space)", "스테이지 해제(Space)")],
                            cx,
                        )
                        .map(|button| {
                            div()
                                .flex_none()
                                .when(!selected, |this| {
                                    this.invisible()
                                        .group_hover("change", gpui_kit::Styled::visible)
                                })
                                .child(button)
                        }),
                    ),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.select(right_clicked.clone(), cx)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus_handle.focus(window, cx);
                this.select(clicked.clone(), cx);
                if event.click_count() == 2 {
                    cx.emit(ChangeListEvent::Compare(opened.clone()));
                }
            }))
            .context_menu(move |menu, _, cx| file_menu(menu, &this, &state, &from_menu, cx))
            .into_any_element()
    }
}

fn filter_label() -> &'static str {
    tr!("ファイルを検索", "Search files", "파일 검색")
}

/// `comparisons` をまとめてステージする、またはステージを取り消すボタン。コミットの変更なら `None`。
/// `tooltips` は、ステージするときと取り消すときの説明。
fn stage_button(
    state: &Entity<GitState>,
    id: &str,
    comparisons: &[Comparison],
    tooltips: [&'static str; 2],
    cx: &App,
) -> Option<Button> {
    let (key, icon, tooltip) = match comparisons.first()?.revisions() {
        Revisions::Unstaged => ("stage", IconName::Plus, tooltips[0]),
        Revisions::Staged => ("unstage", IconName::Minus, tooltips[1]),
        Revisions::Commit { .. } => return None,
    };
    let clicked = state.clone();
    let comparisons = comparisons.to_vec();
    Some(
        Button::new(ElementId::Name(format!("{key}:{id}").into()))
            .ghost()
            .xsmall()
            .icon(icon)
            .tooltip(tooltip)
            .disabled(state.read(cx).running().is_some())
            .on_click(move |_, _, cx| {
                // 行のクリックとしては扱わせない。
                cx.stop_propagation();
                git_menus::toggle_staged(&clicked, &comparisons, cx);
            }),
    )
}

/// ファイルの右クリックメニュー。
fn file_menu(
    menu: PopupMenu,
    this: &WeakEntity<ChangeList>,
    state: &Entity<GitState>,
    comparison: &Comparison,
    cx: &App,
) -> PopupMenu {
    let file = comparison.file();
    let emit = |label: &'static str, event: fn(&Comparison) -> ChangeListEvent| {
        let this = this.clone();
        let comparison = comparison.clone();
        PopupMenuItem::new(label).on_click(move |_, _, cx| {
            this.update(cx, |_, cx| cx.emit(event(&comparison))).ok();
        })
    };
    let menu = menu
        .item(emit(
            tr!("変更前と比較", "Show diff", "차이 보기"),
            |comparison| ChangeListEvent::Compare(comparison.clone()),
        ))
        .item(
            emit(
                tr!("ファイルを開く", "Open file", "파일 열기"),
                |comparison| ChangeListEvent::Open(comparison.file().path().to_owned()),
            )
            .disabled(file.kind() == ChangeKind::Deleted),
        )
        .item(
            emit(
                tr!("履歴を表示", "Show history", "기록 보기"),
                |comparison| {
                    ChangeListEvent::ShowHistory(HistoryTarget::new(
                        comparison.file().path(),
                        false,
                    ))
                },
            )
            .disabled(file.kind() == ChangeKind::Untracked),
        );
    git_menus::change_items(menu, state, comparison, cx)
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

impl Focusable for ChangeList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ChangeList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let list = if self.rows.is_empty() {
            let text = if self
                .sections
                .iter()
                .any(|section| !section.files.is_empty())
            {
                tr!(
                    "一致するファイルはありません",
                    "No matching files",
                    "일치하는 파일이 없습니다"
                )
            } else {
                tr!(
                    "変更されたファイルはありません",
                    "No changed files",
                    "변경된 파일이 없습니다"
                )
            };
            message(text, muted).into_any_element()
        } else {
            div()
                .id("changed-files")
                .role(Role::List)
                // 検索欄で打った空白を取らないよう、一覧だけの文脈にする。
                .key_context(CONTEXT)
                .track_focus(&self.focus_handle)
                .on_action(cx.listener(Self::toggle_staged))
                .size_full()
                .child(
                    uniform_list(
                        "changed-file-rows",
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
            .child(div().flex_1().min_h_0().child(list))
    }
}

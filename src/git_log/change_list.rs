//! Git のツールウィンドウの右に出す、変わったファイルの一覧。
//!
//! 選んだファイルは、ダブルクリックか Enter で新旧を比べる。コミットしていない変更なら、
//! Space でステージするかどうかを切り替える。コミットのツールウィンドウでも、チェックボックスを
//! 付けて使う。

use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, EventEmitter,
    FocusHandle, Focusable, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Pixels, Render, Role, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, UniformListScrollHandle, WeakEntity, Window, actions, div,
    prelude::FluentBuilder as _, px, uniform_list,
};

use super::change_rows::{self, ChangeLayout, ChangeRow};
use super::{Activate, FocusSearch, ROW_HEIGHT, SelectNext, SelectPrevious, message};
use crate::git::{ChangeKind, ChangedFile, Comparison, HistoryTarget, Revisions, Stage};
use crate::git_menus;
use crate::git_state::GitState;
use crate::localization::{self, tr, tr_format};

actions!(git_changes, [ToggleStaged]);

pub const CONTEXT: &str = "GitChanges";

#[derive(Clone)]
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
    /// 競合しているファイル。まとめてはステージさせない（解決済みになるため）。
    Conflicts,
    Untracked,
    /// スタッシュに入っている、追跡しているファイル。
    Stash,
    /// スタッシュに入っている、追跡していなかったファイル。
    StashUntracked,
    /// コミットの変更のうち、履歴を出しているファイルのもの。
    HistoryFile,
    /// コミットの変更のうち、履歴を出しているディレクトリの中のもの。
    HistoryDirectory,
    /// コミットのすべての変更。
    Commit,
}

impl SectionKind {
    /// 行の `ElementId` に使う名前。同じファイルが複数の見出しの下に並ぶことがある。
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::Conflicts => "conflicts",
            Self::Untracked => "untracked",
            Self::Stash => "stash",
            Self::StashUntracked => "stash-untracked",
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
            Self::Conflicts => tr!("競合", "Conflicts", "충돌"),
            Self::Untracked => tr!(
                "追跡していないファイル",
                "Untracked files",
                "추적되지 않는 파일"
            ),
            Self::Stash => tr!(
                "スタッシュした変更",
                "Stashed changes",
                "스태시한 변경 사항"
            ),
            Self::StashUntracked => tr!(
                "スタッシュした追跡していないファイル",
                "Stashed untracked files",
                "스태시한 추적되지 않는 파일"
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

pub struct ChangeList {
    state: Entity<GitState>,
    sections: Vec<Section>,
    filter: Entity<InputState>,
    layout: ChangeLayout,
    /// ステージするかどうかを、ボタンの代わりにチェックボックスで見せて切り替えるか。
    checkboxes: bool,
    /// 畳んだディレクトリの行の id。
    collapsed: HashSet<SharedString>,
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
            layout: ChangeLayout::default(),
            checkboxes: false,
            collapsed: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            scroll_handle: UniformListScrollHandle::default(),
            focus_handle: cx.focus_handle(),
            _filter_changed: filter_changed,
        }
    }

    /// ステージするかどうかを、行の先頭のチェックボックスで切り替えるようにしたもの。
    pub fn with_checkboxes(mut self) -> Self {
        self.checkboxes = true;
        self
    }

    pub fn set_layout(&mut self, layout: ChangeLayout, cx: &mut Context<Self>) {
        self.layout = layout;
        self.rebuild(cx);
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
        self.rows = change_rows::rows(&self.sections, &terms, self.layout, &self.collapsed);
        // 選んでいたファイルがなくなったら（ステージしたときなど）、同じ見出しの下でその位置に
        // 来たファイルを選び、続けて操作できるようにする。
        if let Some((section, ix)) = place
            && self.selected_row().is_none()
        {
            let files = self.rows_in(section);
            self.selected = files.get(ix).or(files.last()).copied().cloned();
        }
        cx.notify();
    }

    /// `row` 行目の id。見出しなら `None`。
    fn id_at(&self, row: usize) -> Option<&SharedString> {
        self.rows.get(row)?.selectable().map(|(id, _)| id)
    }

    /// 出しているファイルの行の id。
    #[cfg(test)]
    pub fn file_ids(&self) -> Vec<String> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                ChangeRow::File { id, .. } => Some(id.to_string()),
                ChangeRow::Heading { .. } | ChangeRow::Directory { .. } => None,
            })
            .collect()
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        (0..self.rows.len()).find(|row| self.id_at(*row) == Some(selected))
    }

    /// 見出し `section` の下の行の id。
    fn rows_in(&self, section: SectionKind) -> Vec<&SharedString> {
        self.rows
            .iter()
            .filter_map(ChangeRow::selectable)
            .filter(|(_, of)| *of == section)
            .map(|(id, _)| id)
            .collect()
    }

    /// 選んでいる行の見出しと、その下での位置。
    fn selected_place(&self) -> Option<(SectionKind, usize)> {
        let (id, section) = self.rows.get(self.selected_row()?)?.selectable()?;
        let ix = self.rows_in(section).iter().position(|of| *of == id)?;
        Some((section, ix))
    }

    /// 選んでいるファイル。
    pub fn selected_comparison(&self) -> Option<&Comparison> {
        match self.rows.get(self.selected_row()?)? {
            ChangeRow::File { comparison, .. } => Some(comparison),
            ChangeRow::Heading { .. } | ChangeRow::Directory { .. } => None,
        }
    }

    /// 選んでいるものの、リポジトリの最上位からの相対パスと、ディレクトリか。
    pub fn selected_path(&self) -> Option<(String, bool)> {
        match self.rows.get(self.selected_row()?)? {
            ChangeRow::File { comparison, .. } => {
                Some((comparison.file().path().to_owned(), false))
            }
            ChangeRow::Directory { path, .. } => {
                Some((path.trim_end_matches('/').to_owned(), true))
            }
            ChangeRow::Heading { .. } => None,
        }
    }

    /// `targets`（ファイルかディレクトリ）の中の、最初の変更を選んで、一覧にフォーカスを移す。まだ
    /// ステージしていないものを先に選ぶ。ステージは変えない。
    pub fn reveal(&mut self, targets: &[String], window: &mut Window, cx: &mut Context<Self>) {
        // 絞り込みで隠れていることがある。
        self.filter
            .update(cx, |filter, cx| filter.set_value("", window, cx));
        let find = |staged: bool| {
            self.sections
                .iter()
                .filter(|section| (section.kind == SectionKind::Staged) == staged)
                .find_map(|section| {
                    let file = section.files.iter().find(|file| file.is_in(targets))?;
                    Some((section.kind, file.path().to_owned()))
                })
        };
        if let Some((section, path)) = find(false).or_else(|| find(true)) {
            self.collapsed
                .retain(|id| !change_rows::is_directory_of(id, section, &path));
            self.rebuild(cx);
            self.select(change_rows::file_id(section, &path), cx);
        }
        self.focus_handle.focus(window, cx);
    }

    /// 見出し `section` の下の、ディレクトリ `path` の中のファイル。畳んでいても返す。
    fn files_under(&self, section: SectionKind, path: &str) -> Vec<Comparison> {
        self.rows
            .iter()
            .find_map(|row| match row {
                ChangeRow::Heading { kind, comparisons } if *kind == section => Some(comparisons),
                _ => None,
            })
            .into_iter()
            .flatten()
            .filter(|comparison| comparison.file().path().starts_with(path))
            .cloned()
            .collect()
    }

    fn toggle_directory(&mut self, id: &SharedString, cx: &mut Context<Self>) {
        if !self.collapsed.remove(id) {
            self.collapsed.insert(id.clone());
        }
        self.rebuild(cx);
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
        let previous = (0..end).rev().find_map(|row| self.id_at(row));
        if let Some(id) = previous.cloned() {
            self.select(id, cx);
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.selected_row().map_or(0, |row| row + 1);
        let next = (start..self.rows.len()).find_map(|row| self.id_at(row));
        if let Some(id) = next.cloned() {
            self.select(id, cx);
        }
    }

    fn activate(&mut self, _: &Activate, window: &mut Window, cx: &mut Context<Self>) {
        // 検索欄で打った Enter では、比較を開かない。
        if !self.focus_handle.is_focused(window) {
            cx.propagate();
            return;
        }
        match self.selected_row().and_then(|row| self.rows.get(row)) {
            Some(ChangeRow::File { comparison, .. }) => {
                cx.emit(ChangeListEvent::Compare(comparison.clone()));
            }
            Some(ChangeRow::Directory { id, .. }) => {
                let id = id.clone();
                self.toggle_directory(&id, cx);
            }
            Some(ChangeRow::Heading { .. }) | None => {}
        }
    }

    fn toggle_staged(&mut self, _: &ToggleStaged, _: &mut Window, cx: &mut Context<Self>) {
        let comparisons = match self.selected_row().and_then(|row| self.rows.get(row)) {
            Some(ChangeRow::File { comparison, .. }) => vec![comparison.clone()],
            Some(ChangeRow::Directory { section, path, .. })
                if *section != SectionKind::Conflicts =>
            {
                self.files_under(*section, path)
            }
            _ => return,
        };
        git_menus::toggle_staged(&self.state, &comparisons, cx);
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
                ChangeRow::Directory {
                    id,
                    section,
                    path,
                    name,
                    depth,
                    collapsed,
                } => self.render_directory(id, *section, path, name, *depth, *collapsed, cx),
                ChangeRow::File {
                    id,
                    comparison,
                    depth,
                    partial,
                    ..
                } => self.render_file(id, comparison, *depth, *partial, cx),
            })
            .collect()
    }

    /// 見出し。コミットしていない変更なら、下のファイルをまとめてステージする・取り消すボタンを付ける。
    fn render_heading(
        &self,
        kind: SectionKind,
        comparisons: &[Comparison],
        cx: &Context<Self>,
    ) -> AnyElement {
        let (title, count) = (kind.title(), comparisons.len());
        let skips_partial = git_menus::without_partly_staged(comparisons, &self.state, cx).len()
            < comparisons.len();
        let tooltips = [
            if skips_partial {
                tr!(
                    "一部だけステージしたファイルのほかをすべてステージ",
                    "Stage all shown files except partially staged ones",
                    "일부만 스테이지된 파일을 제외하고 모두 스테이지"
                )
            } else {
                tr!(
                    "表示中のファイルをすべてステージ",
                    "Stage all shown files",
                    "표시된 파일 모두 스테이지"
                )
            },
            tr!(
                "表示中のファイルをすべてアンステージ",
                "Unstage all shown files",
                "표시된 파일 모두 스테이지 해제"
            ),
        ];
        let checkbox = self
            .stages_in_bulk(kind)
            .then(|| self.checkbox(kind.key(), kind, String::new(), tooltips, cx));
        let button = (!self.checkboxes)
            .then(|| stage_button(&self.state, "all", comparisons, tooltips, cx))
            .flatten();
        h_flex()
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_2()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .children(checkbox)
            .child(div().flex_1().min_w_0().truncate().child(tr_format!(
                "{title}（{count}）",
                "{title} ({count})",
                "{title}({count})"
            )))
            .children(button)
            .into_any_element()
    }

    /// 見出しやディレクトリのチェックボックスで、下のファイルをまとめて切り替えられるか。
    fn stages_in_bulk(&self, section: SectionKind) -> bool {
        self.checkboxes
            && matches!(
                section,
                SectionKind::Staged | SectionKind::Unstaged | SectionKind::Untracked
            )
    }

    /// 見出し `section` の下の、パスが `path` で始まるファイルをステージするかどうかのチェックボックス。
    fn checkbox(
        &self,
        id: &str,
        section: SectionKind,
        path: String,
        tooltips: [&'static str; 2],
        cx: &Context<Self>,
    ) -> Checkbox {
        let staged = section == SectionKind::Staged;
        let tooltip = tooltips[usize::from(staged)];
        Checkbox::new(ElementId::Name(format!("check:{id}").into()))
            .small()
            .checked(staged)
            .tab_stop(false)
            .tooltip(tooltip)
            .accessibility_label(tooltip)
            .disabled(self.state.read(cx).running().is_some())
            .on_click(cx.listener(move |this, _, _, cx| {
                // 行のクリックとしては扱わせない。
                cx.stop_propagation();
                let comparisons = this.files_under(section, &path);
                git_menus::toggle_staged(&this.state, &comparisons, cx);
            }))
    }

    /// ファイルとディレクトリに共通の行。
    fn row(&self, id: &SharedString, label: String, depth: usize, cx: &Context<Self>) -> ListItem {
        let selected = self.selected.as_ref() == Some(id);
        let right_clicked = id.clone();
        ListItem::new(ElementId::Name(id.clone()))
            .group("change")
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl(indent(depth))
            .pr_2()
            .rounded_none()
            .text_sm()
            .selected(selected)
            .role(Role::ListItem)
            .accessibility_label(label)
            .aria_selected(selected)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| this.select(right_clicked.clone(), cx)),
            )
    }

    #[expect(clippy::too_many_arguments, reason = "行の項目をそのまま受ける")]
    fn render_directory(
        &self,
        id: &SharedString,
        section: SectionKind,
        path: &str,
        name: &SharedString,
        depth: usize,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let clicked = id.clone();
        let checkbox = self.stages_in_bulk(section).then(|| {
            let tooltips = [
                tr!(
                    "ディレクトリの中をステージ",
                    "Stage this directory",
                    "디렉터리 스테이지"
                ),
                tr!(
                    "ディレクトリの中をアンステージ",
                    "Unstage this directory",
                    "디렉터리 스테이지 해제"
                ),
            ];
            self.checkbox(id, section, path.to_owned(), tooltips, cx)
        });
        self.row(id, path.to_owned(), depth, cx)
            .aria_expanded(!collapsed)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        Icon::new(if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .xsmall(),
                    )
                    .children(checkbox)
                    .child(div().min_w_0().truncate().child(name.clone())),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_handle.focus(window, cx);
                this.select(clicked.clone(), cx);
                this.toggle_directory(&clicked, cx);
            }))
            .into_any_element()
    }

    /// 行の先頭のチェックボックス。競合しているファイルは、押し間違いで解決済みにしないよう、
    /// チェックボックスにしない。
    fn file_checkbox(
        &self,
        id: &SharedString,
        comparison: &Comparison,
        partial: bool,
        cx: &Context<Self>,
    ) -> Option<Checkbox> {
        let section = match comparison.revisions() {
            Revisions::Staged => SectionKind::Staged,
            Revisions::Unstaged => SectionKind::Unstaged,
            Revisions::Commit { .. } => return None,
        };
        if !self.checkboxes || comparison.file().kind() == ChangeKind::Unmerged {
            return None;
        }
        let comparison = comparison.clone();
        let tooltips = if partial {
            partial_tooltips()
        } else {
            stage_tooltips()
        };
        Some(
            self.checkbox(id, section, String::new(), tooltips, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    git_menus::toggle_staged(&this.state, std::slice::from_ref(&comparison), cx);
                })),
        )
    }

    fn render_file(
        &self,
        id: &SharedString,
        comparison: &Comparison,
        depth: usize,
        partial: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let file = comparison.file();
        let (dir, name) = file.dir_and_name();
        // ツリーでは、上の行で分かる。
        let dir = match self.layout {
            ChangeLayout::Groups => dir,
            ChangeLayout::Tree => "",
        };
        let selected = self.selected.as_ref() == Some(id);
        let muted = cx.theme().muted_foreground;
        let this = cx.entity().downgrade();
        let state = self.state.clone();
        let clicked = id.clone();
        let (opened, from_menu) = (comparison.clone(), comparison.clone());
        let checkbox = self.file_checkbox(id, comparison, partial, cx);
        let partial = (self.checkboxes && partial).then_some(Stage::Partial);
        let label = match partial {
            Some(mark) => format!("{}, {}", file.path(), mark.label()),
            None => file.path().to_owned(),
        };
        let button = checkbox
            .is_none()
            .then(|| {
                let tooltips = if file.kind() == ChangeKind::Unmerged {
                    [git_menus::resolved_label(); 2]
                } else {
                    stage_tooltips()
                };
                let comparison = std::slice::from_ref(comparison);
                stage_button(&self.state, id, comparison, tooltips, cx)
            })
            .flatten();
        self.row(id, label, depth, cx)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .children(checkbox)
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
                    .children(partial.map(|stage| {
                        div()
                            .id("partial")
                            .flex_none()
                            .text_color(muted)
                            .tooltip(move |window, cx| Tooltip::new(stage.label()).build(window, cx))
                            .text_xs()
                            .child(format!(
                                "{} {}",
                                stage.mark(),
                                tr!("一部", "Partial", "일부")
                            ))
                    }))
                    // ふだんは隠しておく。同じ操作は、Space と右クリックメニューからもできる。
                    .children(button.map(|button| {
                        div()
                            .flex_none()
                            .when(!selected, |this| {
                                this.invisible()
                                    .group_hover("change", gpui_kit::Styled::visible)
                            })
                            .child(button)
                    })),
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

/// ツリーで 1 段深くなるごとの字下げ。
const INDENT: f32 = 14.;

/// ツリーの深さ `depth` の行の、左の余白。
#[expect(clippy::cast_precision_loss, reason = "ディレクトリの深さは小さい")]
pub fn indent(depth: usize) -> Pixels {
    px(8. + INDENT * depth as f32)
}

/// 1 つのファイルをステージするときと、取り消すときの説明。
fn stage_tooltips() -> [&'static str; 2] {
    [
        tr!("ステージ（Space）", "Stage (Space)", "스테이지(Space)"),
        tr!(
            "アンステージ（Space）",
            "Unstage (Space)",
            "스테이지 해제(Space)"
        ),
    ]
}

/// 一部だけをステージしたファイルの、残りをステージするときと、ステージした分を取り消すときの説明。
fn partial_tooltips() -> [&'static str; 2] {
    [
        tr!(
            "残りの変更もステージ（Space）",
            "Stage the remaining changes too (Space)",
            "나머지 변경 사항도 스테이지(Space)"
        ),
        tr!(
            "ステージした分をアンステージ（Space）",
            "Unstage the staged part (Space)",
            "스테이지된 부분 스테이지 해제(Space)"
        ),
    ]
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
            if file.kind() == ChangeKind::Unmerged {
                tr!("競合を解決", "Resolve conflicts", "충돌 해결")
            } else {
                tr!("変更前と比較", "Show diff", "차이 보기")
            },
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

/// 変更の種類を表す色。
pub fn change_color(kind: ChangeKind, cx: &App) -> gpui_kit::Hsla {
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

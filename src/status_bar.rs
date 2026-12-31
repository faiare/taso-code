//! プロジェクトと単体のファイルのウィンドウの下端に出すステータスバー。
//!
//! 左に vim のモードと、前面のファイルのパンくず・言語サーバーのダウンロードと準備の様子、右に
//! 前面のエディタのカーソルの位置と選択の大きさ・ファイルの種類を出す。パンくずはクリックすると
//! ファイルツリーで見せ、種類はクリックすると選び直せる。

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::component::breadcrumb::{Breadcrumb, BreadcrumbItem};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::input::{EditorState, Position, Rope, RopeExt as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::status_bar::StatusBar as Bar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, IndexPath, Sizable as _, h_flex};
use gpui_kit::{
    Anchor, AppContext as _, Context, ElementId, Entity, EventEmitter, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled as _, Subscription, TestSupportExt as _,
    WeakEntity, Window, div, px, rems,
};

use crate::app_data::home_dir;
use crate::breadcrumbs::Breadcrumbs;
use crate::editor_tabs::EditorTabs;
use crate::file_types;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{Download, DownloadProgress, LanguageServers};
use crate::welcome::display_path;

pub enum StatusBarEvent {
    /// プロジェクトの中のパスを、ファイルツリーで見せる。
    ShowInTree(PathBuf),
}

impl EventEmitter<StatusBarEvent> for StatusBar {}

pub struct StatusBar {
    tabs: Entity<EditorTabs>,
    /// 前面のファイルと、そのパンくず。
    place: Option<(PathBuf, Breadcrumbs)>,
    editor: Option<ObservedEditor>,
    /// vim の組での、エディタのモード。
    vim: Option<SharedString>,
    /// 前面のエディタのファイルの種類。
    file_type: Option<FileType>,
    /// 種類の一覧を開いている間だけある、一覧の検索と選択。
    choosing_type: Option<Entity<CommandState>>,
    language_servers: Option<ObservedServers>,
    _front_tab: Subscription,
}

/// ファイルの種類（言語の名前）。
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileType {
    language: &'static str,
    /// ファイルの名前から自動で決まる種類。
    automatic: &'static str,
}

/// 前面のタブのエディタと、そのカーソルの動きの見張り。
struct ObservedEditor {
    state: Entity<EditorState>,
    shown: CursorStatus,
    _changes: Subscription,
}

/// ダウンロードと準備の様子を出す言語サーバーと、その見張り。
struct ObservedServers {
    servers: Entity<LanguageServers>,
    _changes: Subscription,
}

impl StatusBar {
    pub fn new(tabs: &Entity<EditorTabs>, cx: &mut Context<Self>) -> Self {
        let front_tab = cx.observe(tabs, |this, tabs, cx| {
            let vim = tabs.read(cx).vim_label(cx);
            if this.vim != vim {
                this.vim = vim;
                cx.notify();
            }
            let file_type = tabs.read(cx).active_file_type().map(FileType::from);
            if this.file_type != file_type {
                this.file_type = file_type;
                cx.notify();
            }
            this.follow_path(&tabs, cx);
            let state = tabs.read(cx).active_editor().cloned();
            this.follow(state, cx);
        });
        Self {
            tabs: tabs.clone(),
            place: None,
            editor: None,
            vim: None,
            file_type: None,
            choosing_type: None,
            language_servers: None,
            _front_tab: front_tab,
        }
    }

    /// 親の幅いっぱいに出し、変わらない間は前のフレームの描画を使い回す。
    ///
    /// カーソルの点滅のたびに、エディタと一緒に描き直さないため。使い回すビューの大きさは中身から
    /// 決まらないので、高さを決めておく。
    pub fn unless_changed(this: &Entity<Self>) -> impl IntoElement {
        this.clone()
            .cached(StyleRefinement::default().flex_none().w_full().h_6())
    }

    /// ダウンロードと準備の様子を出す言語サーバーを替える。制限モードでは `None`。
    pub fn set_language_servers(
        &mut self,
        servers: Option<Entity<LanguageServers>>,
        cx: &mut Context<Self>,
    ) {
        self.language_servers = servers.map(|servers| ObservedServers {
            _changes: cx.observe(&servers, |_, _, cx| cx.notify()),
            servers,
        });
        cx.notify();
    }

    /// パンくずを前面のファイルのものにする。
    fn follow_path(&mut self, tabs: &Entity<EditorTabs>, cx: &mut Context<Self>) {
        let tabs = tabs.read(cx);
        let path = tabs.active_path();
        if self.place.as_ref().map(|(path, _)| path.as_path()) == path {
            return;
        }
        self.place = path.map(|path| {
            let crumbs = Breadcrumbs::of(path, tabs.root(), cx);
            (path.to_path_buf(), crumbs)
        });
        cx.notify();
    }

    /// 位置を出すエディタを `state` に替える。
    fn follow(&mut self, state: Option<Entity<EditorState>>, cx: &mut Context<Self>) {
        if self.editor.as_ref().map(|editor| &editor.state) == state.as_ref() {
            return;
        }
        // 開いた一覧は、前のファイルのもの。
        self.choosing_type = None;
        self.editor = state.map(|state| ObservedEditor {
            shown: CursorStatus::of(state.read(cx)),
            _changes: cx.observe(&state, |this, state, cx| this.cursor_changed(&state, cx)),
            state,
        });
        cx.notify();
    }

    /// 種類の一覧を開くか、閉じる。
    fn show_types(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing_type = shown.then(|| {
            let state = cx.new(|cx| CommandState::new(window, cx));
            // 部品がフォーカスを移すのは、一覧を作る前（閉じたら、その前の所に戻る）。
            state.read(cx).focus_handle(cx).focus(window, cx);
            state
        });
        cx.notify();
    }

    /// 前面のファイルの種類と、それを選び直す一覧。
    fn render_file_type(&self, file_type: FileType, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let popover = Popover::new("file-type-popover")
            .anchor(Anchor::BottomRight)
            .p_0()
            .w(px(280.))
            .open(self.choosing_type.is_some())
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |this, cx| this.show_types(*open, window, cx))
                        .ok();
                }
            })
            .trigger(
                Button::new("file-type")
                    .ghost()
                    .xsmall()
                    .label(file_types::name(file_type.language))
                    .tooltip(tr!("ファイルの種類", "File type", "파일 유형")),
            );
        let Some(state) = self.choosing_type.clone() else {
            return popover;
        };
        popover.content(move |_, _, _| type_list(&state, file_type, this.clone()))
    }

    fn choose_type(
        &mut self,
        language: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_types(false, window, cx);
        self.tabs
            .update(cx, |tabs, cx| tabs.set_file_type(language, cx));
    }

    /// 表示が変わるときだけ描き直す。エディタは、カーソルの点滅でも変わったと知らせる。
    fn cursor_changed(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let status = CursorStatus::of(state.read(cx));
        if let Some(editor) = &mut self.editor
            && editor.shown != status
        {
            editor.shown = status;
            cx.notify();
        }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = Bar::new().size_full().py_0();
        if let Some(vim) = &self.vim {
            bar = bar.left(item("vim-mode", vim.clone()));
        }
        // 長いパスのときは、パンくずだけを縮める（ほかの項目は隠さない）。
        let mut middle = h_flex().flex_1().min_w_0().gap_2();
        if let Some((path, crumbs)) = &self.place {
            middle = middle.child(render_breadcrumbs(path, crumbs, cx));
        }
        if let Some(language) = &self.language_servers {
            let servers = language.servers.read(cx);
            for (ix, download) in servers.downloads().iter().enumerate() {
                middle = middle.child(item(("download", ix), download_label(download)));
            }
            let preparing = servers.preparing();
            if !preparing.is_empty() {
                let names = preparing.join(tr!("、", ", ", ", "));
                let servers = plural(preparing.len(), "server", "servers");
                middle = middle.child(item(
                    "preparing-servers",
                    tr_format!(
                        "言語サーバーを準備中（{names}）",
                        "Preparing language {servers} ({names})",
                        "언어 서버 준비 중({names})"
                    ),
                ));
            }
        }
        bar = bar.child(middle);
        if let Some(editor) = &self.editor {
            let CursorStatus {
                position,
                selection,
            } = editor.shown;
            if let Some(selection) = selection {
                bar = bar.right(item("selection-size", selection.label()));
            }
            let (line, column) = (position.line + 1, position.character + 1);
            bar = bar.right(item(
                "cursor-position",
                tr_format!(
                    "{line} 行、{column} 列",
                    "Ln {line}, Col {column}",
                    "줄 {line}, 열 {column}"
                ),
            ));
        }
        if let Some(file_type) = self.file_type {
            bar = bar.right(self.render_file_type(file_type, cx));
        }
        bar
    }
}

impl From<(&'static str, &'static str)> for FileType {
    fn from((language, automatic): (&'static str, &'static str)) -> Self {
        Self {
            language,
            automatic,
        }
    }
}

/// 検索できる、種類の一覧。自動の判定と違うものを選んでいれば、先頭に戻す項目を置く。
fn type_list(
    state: &Entity<CommandState>,
    current: FileType,
    bar: WeakEntity<StatusBar>,
) -> Command {
    let mut choices = Vec::new();
    let mut items = Vec::new();
    if current.language != current.automatic {
        let name = file_types::name(current.automatic);
        choices.push(None);
        items.push(CommandItem::new().label(tr_format!(
            "自動の判定に戻す（{name}）",
            "Detect automatically ({name})",
            "자동 감지로 되돌리기({name})"
        )));
    }
    for file_type in file_types::all() {
        choices.push(Some(file_type.language));
        items.push(
            CommandItem::new()
                .label(file_type.name)
                .keywords(file_type.keywords.iter().copied())
                .checked(file_type.language == current.language),
        );
    }
    Command::new(state)
        .items(items)
        .placeholder(tr!(
            "ファイルの種類を検索",
            "Search file types",
            "파일 유형 검색"
        ))
        .bordered(false)
        .max_h(rems(20.))
        .empty(|_, _, cx| {
            div()
                .py_4()
                .text_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!("見つかりません", "Nothing found", "찾을 수 없습니다"))
        })
        .on_confirm(move |index: IndexPath, window, cx| {
            if let Some(language) = choices.get(index.row).copied() {
                bar.update(cx, |bar, cx| bar.choose_type(language, window, cx))
                    .ok();
            }
        })
}

/// `path` のパンくず。入りきらなければ、上の階層から隠す。
fn render_breadcrumbs(
    path: &Path,
    crumbs: &Breadcrumbs,
    cx: &mut Context<StatusBar>,
) -> impl IntoElement {
    let crumbs = crumbs.crumbs();
    let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_ref()).collect();
    let label: SharedString = labels.join(" › ").into();
    let shown_path: SharedString = display_path(path, home_dir().as_deref()).into();
    let items = crumbs.into_iter().map(|crumb| {
        let item = BreadcrumbItem::new(crumb.label)
            .flex_none()
            .whitespace_nowrap();
        match crumb.in_project {
            Some(path) => item.on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(StatusBarEvent::ShowInTree(path.clone()));
            })),
            None => item,
        }
    });
    h_flex()
        .id("breadcrumbs")
        .test_support()
        .role(Role::Group)
        .aria_label(label)
        .min_w_0()
        .overflow_hidden()
        .justify_end()
        .tooltip(move |window, cx| Tooltip::new(shown_path.clone()).build(window, cx))
        .child(
            Breadcrumb::new()
                .flex_none()
                .gap_0p5()
                .text_xs()
                .children(items),
        )
}

/// バーに並べる、読むだけの項目。
fn item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> impl StatefulInteractiveElement + IntoElement {
    let label = label.into();
    div()
        .id(id)
        .flex_none()
        .whitespace_nowrap()
        .role(Role::Label)
        .test_support()
        .aria_label(label.clone())
        .child(label)
}

fn download_label(download: &Download) -> String {
    let name = download.name;
    match download.progress {
        DownloadProgress::Downloading(None) => tr_format!(
            "{name} をダウンロード中",
            "Downloading {name}",
            "{name} 다운로드 중"
        ),
        DownloadProgress::Downloading(Some(percent)) => {
            tr_format!(
                "{name} をダウンロード中 {percent}%",
                "Downloading {name} {percent}%",
                "{name} 다운로드 중 {percent}%"
            )
        }
        DownloadProgress::Installing => tr_format!(
            "{name} をインストール中",
            "Installing {name}",
            "{name} 설치 중"
        ),
    }
}

/// エディタのカーソルの位置と、選択の大きさ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CursorStatus {
    position: Position,
    selection: Option<SelectionSize>,
}

impl CursorStatus {
    fn of(editor: &EditorState) -> Self {
        let selections = editor.selections().into_iter().map(|(range, _)| range);
        Self {
            position: editor.cursor_position(),
            selection: SelectionSize::of(editor.text(), selections),
        }
    }
}

/// 選択している文字数（改行を含む）と行数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SelectionSize {
    chars: usize,
    lines: usize,
}

impl SelectionSize {
    /// `selections`（UTF-8 のバイトの範囲。重ならない）をまとめて数える。何も選んでいなければ `None`。
    ///
    /// 行の先頭で終わる選択では、その行を数えない（1 行を改行まで選ぶと 1 行）。
    /// 同じ行にある複数の選択は、1 行と数える。
    fn of(text: &Rope, selections: impl IntoIterator<Item = Range<usize>>) -> Option<Self> {
        let mut selections: Vec<_> = selections
            .into_iter()
            .filter(|range| !range.is_empty())
            .collect();
        if selections.is_empty() {
            return None;
        }
        selections.sort_unstable_by_key(|range| range.start);
        let mut size = Self { chars: 0, lines: 0 };
        // まだ数えていない最初の行。
        let mut uncounted = 0;
        for range in selections {
            size.chars += text.slice(range.clone()).len_chars();
            let first = text.offset_to_point(range.start).row.max(uncounted);
            let end = text.offset_to_point(range.end);
            let past = if end.column == 0 {
                end.row
            } else {
                end.row + 1
            };
            size.lines += past.saturating_sub(first);
            uncounted = uncounted.max(past);
        }
        Some(size)
    }

    fn label(self) -> String {
        let Self { chars, lines } = self;
        let characters = plural(chars, "char", "chars");
        let rows = plural(lines, "line", "lines");
        tr_format!(
            "{chars} 文字、{lines} 行を選択",
            "{chars} {characters}, {lines} {rows} selected",
            "{chars}자, {lines}줄 선택"
        )
    }
}

#[cfg(test)]
// 選択が 1 つだけの場合も、範囲の並びとして渡す。
#[expect(clippy::single_range_in_vec_init)]
mod tests {
    use std::cell::Cell;
    use std::fs;
    use std::ops::Range;
    use std::rc::Rc;

    use gpui_kit::component::input::{Position, Rope};
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{SelectionSize, StatusBar};
    use crate::editor_tabs::tests::{open_file, setup};

    fn size(text: &str, selections: &[Range<usize>]) -> Option<SelectionSize> {
        SelectionSize::of(&Rope::from(text), selections.iter().cloned())
    }

    #[test]
    fn nothing_selected_has_no_size() {
        assert_eq!(size("abc", &[]), None);
    }

    #[test]
    fn only_empty_ranges_have_no_size() {
        assert_eq!(size("ab\ncd", &[0..0, 3..3, 5..5]), None);
    }

    #[test]
    fn a_selection_within_a_line_counts_one_line() {
        assert_eq!(
            size("abcdef", &[1..4]),
            Some(SelectionSize { chars: 3, lines: 1 })
        );
    }

    #[test]
    fn characters_are_counted_instead_of_bytes() {
        let text = "日本語😀a";
        assert_eq!(
            size(text, &[0..text.len()]),
            Some(SelectionSize { chars: 5, lines: 1 })
        );
    }

    #[test]
    fn newlines_count_as_characters() {
        // "b\ncd\ne"
        assert_eq!(
            size("ab\ncd\nef", &[1..7]),
            Some(SelectionSize { chars: 6, lines: 3 })
        );
    }

    #[test]
    fn a_line_selected_with_its_newline_is_one_line() {
        assert_eq!(
            size("ab\ncd", &[0..3]),
            Some(SelectionSize { chars: 3, lines: 1 })
        );
    }

    #[test]
    fn a_line_where_the_selection_ends_at_its_start_is_not_counted() {
        assert_eq!(
            size("ab\ncd\nef", &[0..6]),
            Some(SelectionSize { chars: 6, lines: 2 })
        );
    }

    #[test]
    fn a_selected_newline_alone_is_one_line() {
        assert_eq!(
            size("ab\ncd", &[2..3]),
            Some(SelectionSize { chars: 1, lines: 1 })
        );
    }

    #[test]
    fn several_selections_on_one_line_count_it_once() {
        assert_eq!(
            size("abcdef", &[0..1, 2..3, 4..6]),
            Some(SelectionSize { chars: 4, lines: 1 })
        );
    }

    #[test]
    fn selections_on_separate_lines_add_up() {
        // 2 行目は選んでいないので数えない。
        assert_eq!(
            size("ab\ncd\nef", &[0..1, 6..8]),
            Some(SelectionSize { chars: 3, lines: 2 })
        );
    }

    #[test]
    fn a_line_shared_by_two_multiline_selections_is_counted_once() {
        // 1〜2 行目と、2〜3 行目。
        assert_eq!(
            size("abc\ndef\nghi", &[1..5, 6..9]),
            Some(SelectionSize { chars: 7, lines: 3 })
        );
    }

    #[test]
    fn the_order_of_the_selections_does_not_matter() {
        let text = "abc\ndef\nghi";

        assert_eq!(size(text, &[6..9, 1..5]), size(text, &[1..5, 6..9]));
        assert_eq!(
            size(text, &[10..11, 0..1, 5..6]),
            Some(SelectionSize { chars: 3, lines: 3 })
        );
    }

    #[test]
    fn empty_ranges_among_selections_are_ignored() {
        // 選択のないカーソルがある行は数えない。
        assert_eq!(
            size("ab\ncd\nef", &[7..7, 0..2, 4..4]),
            Some(SelectionSize { chars: 2, lines: 1 })
        );
    }

    #[test]
    fn the_selection_label_shows_characters_and_lines() {
        let size = SelectionSize {
            chars: 16,
            lines: 3,
        };

        assert_eq!(size.label(), "16 文字、3 行を選択");
    }

    #[gpui_kit::test]
    async fn only_a_change_of_the_cursor_redraws_the_bar(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.txt");
        fs::write(&path, "one\ntwo\n").unwrap();
        let (window, tabs) = setup(cx).await;
        let bar = cx.update(|cx| cx.new(|cx| StatusBar::new(&tabs, cx)));
        open_file(cx, window, &tabs, &path);
        cx.run_until_parked();
        let editor = cx
            .read(|cx| tabs.read(cx).active_editor().cloned())
            .expect("エディタ");
        let redraws = Rc::new(Cell::new(0));
        let count = redraws.clone();
        let _observer = cx.update(|cx| cx.observe(&bar, move |_, _| count.set(count.get() + 1)));

        // カーソルの点滅と同じ、中身の変わらない知らせ。
        editor.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(redraws.get(), 0);

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(1, 2), window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert!(redraws.get() > 0);
    }
}

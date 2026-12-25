//! プロジェクトと単体のファイルのウィンドウの下端に出すステータスバー。
//!
//! 左に vim のモードと、言語サーバーのダウンロードと準備の様子、右に前面のエディタのカーソルの
//! 位置と選択の大きさを出す。

use std::ops::Range;

use gpui_kit::component::input::{EditorState, Position, Rope, RopeExt as _};
use gpui_kit::component::status_bar::StatusBar as Bar;
use gpui_kit::{
    Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement, StyleRefinement, Styled as _, Subscription,
    TestSupportExt as _, Window, div,
};

use crate::editor_tabs::EditorTabs;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{Download, DownloadProgress, LanguageServers};

pub struct StatusBar {
    editor: Option<ObservedEditor>,
    /// vim の組での、エディタのモード。
    vim: Option<SharedString>,
    language_servers: Option<ObservedServers>,
    _front_tab: Subscription,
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
            let state = tabs.read(cx).active_editor().cloned();
            this.follow(state, cx);
        });
        Self {
            editor: None,
            vim: None,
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

    /// 位置を出すエディタを `state` に替える。
    fn follow(&mut self, state: Option<Entity<EditorState>>, cx: &mut Context<Self>) {
        if self.editor.as_ref().map(|editor| &editor.state) == state.as_ref() {
            return;
        }
        self.editor = state.map(|state| ObservedEditor {
            shown: CursorStatus::of(state.read(cx)),
            _changes: cx.observe(&state, |this, state, cx| this.cursor_changed(&state, cx)),
            state,
        });
        cx.notify();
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
        if let Some(language) = &self.language_servers {
            let servers = language.servers.read(cx);
            for (ix, download) in servers.downloads().iter().enumerate() {
                bar = bar.left(item(("download", ix), download_label(download)));
            }
            let preparing = servers.preparing();
            if !preparing.is_empty() {
                let names = preparing.join(tr!("、", ", ", ", "));
                let servers = plural(preparing.len(), "server", "servers");
                bar = bar.left(item(
                    "preparing-servers",
                    tr_format!(
                        "言語サーバーを準備中（{names}）",
                        "Preparing language {servers} ({names})",
                        "언어 서버 준비 중({names})"
                    ),
                ));
            }
        }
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
        bar
    }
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

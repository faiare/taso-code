//! エディタの下に出る vim の欄（`/`・`?` で検索する文字と、`:` のコマンドを尋ねる）と、一致した所の強調。

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{
    EditorState, Input, InputEvent, InputState, Position, RopeExt as _,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::{
    App, AppContext as _, Bounds, ContentMask, Context, Entity, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Role,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    canvas, div, fill, point,
};

use super::vim_input::{SharedVim, is_enabled};
use super::{EditorTabs, OpenFile};
use crate::editor_scroll::center_offset;
use crate::localization::tr;
use crate::vim::{Key, Message, Pattern};

/// 打っている間の検索にかける時間の上限。超えたら、確定するまで見せない。
const PREVIEW_LIMIT: Duration = Duration::from_millis(100);
/// 強調する所を探す、画面に入る本文の大きさの上限（とても長い行のため）と、強調する数の上限。
const MAX_SHOWN_BYTES: usize = 64 * 1024;
const MAX_SHOWN_MATCHES: usize = 1000;

/// 欄で尋ねているもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asking {
    Search { forward: bool },
    Command,
}

/// 検索する文字かコマンドを尋ねる欄。
pub(super) struct VimBar {
    /// 欄を開いたエディタ。
    editor: Entity<EditorState>,
    input: Entity<InputState>,
    asking: Asking,
    message: Option<Message>,
    /// 打っている間に見せている、一致する所。
    preview: Option<(Rc<Pattern>, Range<usize>)>,
    /// 開いたときのスクロールの位置。やめたら戻す。
    scroll: Point<Pixels>,
    /// さかのぼっている履歴の番号（0 なら、打ったもの）と、履歴を見る前に打ったもの。
    back: usize,
    typed: String,
    _events: Subscription,
}

impl EditorTabs {
    pub(super) fn open_vim_bar(
        &mut self,
        editor: Entity<EditorState>,
        asking: Asking,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let events =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit_vim_bar(window, cx),
                    InputEvent::Blur => this.close_vim_bar(false, window, cx),
                    InputEvent::Change => this.vim_bar_changed(window, cx),
                    InputEvent::Focus => {}
                },
            );
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            if !text.is_empty() {
                input.insert(text.to_owned(), window, cx);
            }
        });
        self.vim.bar = Some(VimBar {
            scroll: editor.read(cx).scroll_offset(),
            editor,
            input,
            asking,
            message: None,
            preview: None,
            back: 0,
            typed: String::new(),
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn is_vim_bar_focused(&self, window: &Window, cx: &App) -> bool {
        self.vim
            .bar
            .as_ref()
            .is_some_and(|bar| bar.input.focus_handle(cx).is_focused(window))
    }

    /// 欄で打ったキー。文字を打つキーなど、欄に任せるものは `false`。
    pub(super) fn press_in_vim_bar(
        &mut self,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(bar) = &self.vim.bar else {
            return false;
        };
        let input = bar.input.read(cx);
        if input.is_composing() {
            return false;
        }
        match key {
            Key::Escape | Key::Ctrl('[') => self.cancel_vim_bar(window, cx),
            Key::Backspace if input.value().is_empty() => self.cancel_vim_bar(window, cx),
            Key::Up => self.browse_vim_history(true, window, cx),
            Key::Down => self.browse_vim_history(false, window, cx),
            _ => return false,
        }
        true
    }

    /// 割り当てたキーで、欄に打つ。
    pub(super) fn type_in_vim_bar(
        &mut self,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (key, &self.vim.bar) {
            (Key::Enter, _) => self.submit_vim_bar(window, cx),
            (Key::Char(char), Some(bar)) => {
                let input = bar.input.clone();
                input.update(cx, |input, cx| input.insert(char.to_string(), window, cx));
            }
            _ => {
                self.press_in_vim_bar(key, window, cx);
            }
        }
    }

    /// 履歴をさかのぼるか、戻る。打ってあった文字で始まるものだけを出す。
    fn browse_vim_history(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shared = SharedVim::get(cx);
        let Some(bar) = &mut self.vim.bar else {
            return;
        };
        if bar.back == 0 {
            bar.typed = bar.input.read(cx).value().to_string();
        }
        let back = if older {
            bar.back + 1
        } else {
            bar.back.saturating_sub(1)
        };
        let shared = shared.borrow();
        let text = if back == 0 {
            Some(bar.typed.clone())
        } else {
            let history = match bar.asking {
                Asking::Search { .. } => &shared.searches,
                Asking::Command => &shared.commands,
            };
            let entry = history.get(&bar.typed, back);
            entry.map(str::to_owned)
        };
        drop(shared);
        let Some(text) = text else {
            return;
        };
        bar.back = back;
        let input = bar.input.clone();
        input.update(cx, |input, cx| input.set_value(text, window, cx));
        self.preview_vim_bar(window, cx);
    }

    fn vim_bar_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &mut self.vim.bar {
            bar.back = 0;
        }
        self.preview_vim_bar(window, cx);
    }

    /// 打っている途中の文字に一致する所を見せる。カーソルは動かさない。
    fn preview_vim_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.vim.bar else {
            return;
        };
        bar.message = None;
        let Asking::Search { forward } = bar.asking else {
            cx.notify();
            return;
        };
        let (editor, scroll) = (bar.editor.clone(), bar.scroll);
        let text = bar.input.read(cx).value();
        let preview = self
            .with_vim(&editor, window, cx, |vim, view, _| {
                vim.preview_search(&text, forward, view, PREVIEW_LIMIT)
            })
            .flatten();
        editor.update(cx, |editor, cx| match &preview {
            Some((_, found)) => reveal(editor, found.start, cx),
            None => editor.set_scroll_offset(scroll, cx),
        });
        if let Some(bar) = &mut self.vim.bar {
            bar.preview = preview;
        }
        cx.notify();
    }

    fn submit_vim_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &self.vim.bar else {
            return;
        };
        let (editor, asking) = (bar.editor.clone(), bar.asking);
        let text = bar.input.read(cx).value().to_string();
        let answer = self.with_vim(&editor, window, cx, |vim, view, shared| match asking {
            Asking::Search { forward } => vim.search(&text, forward, view, shared),
            Asking::Command => vim.command(&text, view, shared),
        });
        match answer {
            Some(Ok(outcome)) => {
                // コマンドは、タブを閉じたり、ほかのファイルを開いたりする。
                self.close_vim_bar(true, window, cx);
                self.run_vim(&editor, window, cx, |_, _, _| outcome);
            }
            Some(Err(_)) if text.is_empty() => self.cancel_vim_bar(window, cx),
            Some(Err(message)) => {
                if let Some(bar) = &mut self.vim.bar {
                    bar.message = Some(message);
                    cx.notify();
                }
            }
            None => self.close_vim_bar(true, window, cx),
        }
    }

    fn cancel_vim_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = &self.vim.bar {
            let scroll = bar.scroll;
            bar.editor
                .update(cx, |editor, cx| editor.set_scroll_offset(scroll, cx));
        }
        self.close_vim_bar(true, window, cx);
    }

    /// 欄を閉じる。`refocus` なら、エディタにフォーカスを戻す。
    fn close_vim_bar(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.vim.bar.take() else {
            return;
        };
        if let Some(file) = self.file_of(&bar.editor) {
            file.vim_mut().forget_command();
        }
        if refocus {
            bar.editor.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    /// 前面のエディタの下に出す欄。
    pub(super) fn render_vim_bar(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let active = self.active_file()?;
        let bar = self.vim.bar.as_ref()?;
        if bar.editor != active.state {
            return None;
        }
        let (mark, label) = match bar.asking {
            Asking::Search { forward } => (
                if forward { "/" } else { "?" },
                tr!("ファイルの中を検索", "Search in file", "파일에서 검색"),
            ),
            Asking::Command => (":", tr!("Vim のコマンド", "Vim command", "Vim 명령")),
        };
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_sm()
                .child(mark)
                .child(
                    div().flex_1().child(
                        Input::new(&bar.input)
                            .small()
                            .appearance(false)
                            .aria_label(label),
                    ),
                )
                .children(bar.message.as_ref().map(|message| {
                    let message = message.text();
                    div()
                        .id("vim-message")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(message.clone())
                        .text_color(cx.theme().danger)
                        .child(message)
                })),
        )
    }

    /// 検索に一致した所の強調。打っている間は、その途中の文字に一致する所。
    pub(super) fn render_vim_matches(
        &self,
        file: &OpenFile,
        cx: &App,
    ) -> Option<impl IntoElement + use<>> {
        if !is_enabled(cx) {
            return None;
        }
        let bar = self.vim.bar.as_ref().filter(|bar| bar.editor == file.state);
        let (pattern, current) =
            if let Some((pattern, found)) = bar.and_then(|bar| bar.preview.clone()) {
                (pattern, Some(found))
            } else {
                let shared = SharedVim::try_get(cx)?;
                let shared = shared.borrow();
                let search = shared.search.as_ref().filter(|_| shared.highlights)?;
                (search.pattern.clone(), None)
            };
        let state = file.state.clone();
        Some(
            canvas(
                |_, _, _| (),
                move |_, (), window, cx| {
                    let editor = state.read(cx);
                    let bounds = editor.input_bounds();
                    let left = bounds.left() + editor.line_number_width();
                    let mask = ContentMask {
                        bounds: Bounds::from_corners(
                            point(left, bounds.top()),
                            bounds.bottom_right(),
                        ),
                    };
                    let color = cx.theme().warning;
                    let quads: Vec<_> = shown_matches(editor, &pattern)
                        .into_iter()
                        .flat_map(|range| {
                            let is_current = current.as_ref() == Some(&range);
                            let color = color.opacity(if is_current { 0.6 } else { 0.25 });
                            rectangles(editor, &range)
                                .into_iter()
                                .map(move |bounds| fill(bounds, color))
                        })
                        .collect();
                    window.with_content_mask(Some(mask), |window| {
                        for quad in quads {
                            window.paint_quad(quad);
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

/// `offset` の行が見えていなければ、中央に寄せる。
fn reveal(editor: &mut EditorState, offset: usize, cx: &mut Context<EditorState>) {
    let row = editor.display_map().offset_to_display_row(offset, false);
    let is_shown = editor
        .visible_row_range()
        // 端の行は、切れていることがある。
        .is_some_and(|rows| rows.start < row && row + 2 < rows.end);
    if !is_shown {
        center_offset(editor, offset, cx);
    }
}

/// 画面に入っている本文の中で、一致する所。
fn shown_matches(editor: &EditorState, pattern: &Pattern) -> Vec<Range<usize>> {
    let Some(rows) = editor.visible_row_range().filter(|rows| !rows.is_empty()) else {
        return Vec::new();
    };
    let map = editor.display_map();
    let text = editor.text();
    let line = |row| u32::try_from(map.display_row_to_buffer_line(row)).unwrap_or(u32::MAX);
    let start = text.position_to_offset(&Position::new(line(rows.start), 0));
    let after = text.position_to_offset(&Position::new(line(rows.end - 1).saturating_add(1), 0));
    // 最後の行では、次の行の始まりが、その行の始まりに寄る。
    let end = if after <= start || rows.end >= map.display_row_count() {
        text.len()
    } else {
        after
    };
    // 描くたびに調べるので、確定の検索より短くする。
    let mut end = end.min(start + MAX_SHOWN_BYTES.min(pattern.reach / 8));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let shown = text.slice(start..end).to_string();
    pattern
        .matches(&shown, MAX_SHOWN_MATCHES)
        .into_iter()
        .map(|range| start + range.start..start + range.end)
        .collect()
}

/// `range` の文字を囲む四角。折り返しや改行をまたげば、行ごとに分ける。
fn rectangles(editor: &EditorState, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let Some(whole) = editor.range_to_bounds(range) else {
        return Vec::new();
    };
    let Some(height) = editor.line_height() else {
        return Vec::new();
    };
    if whole.size.height <= height * 1.5 {
        return vec![whole];
    }
    let text = editor.text().slice(range.clone()).to_string();
    let mut rows: Vec<Bounds<Pixels>> = Vec::new();
    for (ix, char) in text.char_indices().take(MAX_SHOWN_MATCHES) {
        let at = range.start + ix;
        let Some(bounds) = editor
            .range_to_bounds(&(at..at + char.len_utf8()))
            .filter(|bounds| bounds.size.height <= height * 1.5)
        else {
            continue;
        };
        match rows.last_mut() {
            Some(row) if row.top() == bounds.top() => *row = row.union(&bounds),
            _ => rows.push(bounds),
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::fs;

    use gpui_kit::component::input::EditorState;
    use gpui_kit::{AnyWindowHandle, Entity, EntityInputHandler as _, Pixels, TestAppContext, px};

    use super::{SharedVim, shown_matches};
    use crate::editor_scroll::whole_rows;
    use crate::editor_tabs::EditorTabs;
    use crate::editor_tabs::tests::{active_editor, open_file, press, render, setup, type_text};
    use crate::settings::{KeymapScheme, Settings};

    /// `text` のファイルを、vim のキーで開く。
    async fn open(
        cx: &mut TestAppContext,
        text: &str,
    ) -> (
        tempfile::TempDir,
        AnyWindowHandle,
        Entity<EditorTabs>,
        Entity<EditorState>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, text).unwrap();
        let (handle, tabs) = setup(cx).await;
        cx.update(|cx| {
            Settings::init_with_file(None, cx);
            Settings::set_keymap(KeymapScheme::Vim, cx);
        });
        open_file(cx, handle, &tabs, &path);
        render(cx, handle);
        let editor = active_editor(cx, &tabs);
        (dir, handle, tabs, editor)
    }

    fn typed(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Option<String> {
        cx.read(|cx| {
            let bar = tabs.read(cx).vim.bar.as_ref()?;
            Some(bar.input.read(cx).value().to_string())
        })
    }

    #[gpui_kit::test]
    async fn typing_shows_the_match_and_cancelling_goes_back(cx: &mut TestAppContext) {
        let mut text = String::new();
        for line in 1..=400 {
            writeln!(text, "line {line}").unwrap();
        }
        let (_dir, handle, _tabs, editor) = open(cx, &text).await;
        let state = |cx: &TestAppContext| {
            cx.read(|cx| {
                let editor = editor.read(cx);
                (editor.cursor(), editor.scroll_offset().y)
            })
        };
        assert_eq!(state(cx), (0, px(0.)));
        type_text(cx, handle, "/line 25");
        render(cx, handle);
        assert_eq!(state(cx), (0, px(0.)), "見えている所なら動かない");
        type_text(cx, handle, "0");
        render(cx, handle);
        let (cursor, scroll) = state(cx);
        assert_eq!(cursor, 0, "打っている間はカーソルを動かさない");
        assert!(scroll < Pixels::ZERO);

        press(cx, handle, "escape");
        render(cx, handle);
        assert_eq!(state(cx), (0, px(0.)));

        type_text(cx, handle, "/line 250");
        press(cx, handle, "enter");
        render(cx, handle);
        assert_eq!(state(cx).0, text.find("line 250").unwrap());
        let shown = cx.read(|cx| {
            let shared = SharedVim::try_get(cx).unwrap();
            let shared = shared.borrow();
            let search = shared.search.as_ref().unwrap();
            shown_matches(editor.read(cx), &search.pattern)
        });
        let start = text.find("line 250").unwrap();
        assert_eq!(shown, vec![start..start + 8]);
    }

    #[gpui_kit::test]
    async fn earlier_searches_are_recalled(cx: &mut TestAppContext) {
        let (_dir, handle, tabs, editor) = open(cx, "ab ac b\n").await;
        for search in ["/ab", "/ac", "/b"] {
            type_text(cx, handle, search);
            press(cx, handle, "enter");
        }
        type_text(cx, handle, "/a");
        press(cx, handle, "up");
        assert_eq!(typed(cx, &tabs).as_deref(), Some("ac"));
        press(cx, handle, "up");
        press(cx, handle, "up");
        assert_eq!(typed(cx, &tabs).as_deref(), Some("ab"));
        press(cx, handle, "down");
        press(cx, handle, "down");
        assert_eq!(typed(cx, &tabs).as_deref(), Some("a"));
        press(cx, handle, "up");
        press(cx, handle, "enter");
        assert_eq!(typed(cx, &tabs), None);
        assert_eq!(cx.read(|cx| editor.read(cx).cursor()), 3);

        // 何もない欄で Backspace を押せば閉じる。
        type_text(cx, handle, "/");
        press(cx, handle, "backspace");
        assert_eq!(typed(cx, &tabs), None);
    }

    #[gpui_kit::test]
    async fn the_screen_scrolls_around_the_cursor(cx: &mut TestAppContext) {
        let mut text = String::new();
        for line in 0..400 {
            writeln!(text, "{line}").unwrap();
        }
        let (_dir, handle, _tabs, editor) = open(cx, &text).await;
        let mut keys = |keys: &[&str]| {
            for key in keys {
                if key.starts_with("ctrl-") {
                    press(cx, handle, key);
                } else {
                    type_text(cx, handle, key);
                }
            }
            render(cx, handle);
            cx.read(|cx| {
                let editor = editor.read(cx);
                let rows = whole_rows(editor).unwrap();
                let line = editor.cursor_position().line as usize;
                (line, rows.start, rows.end - 1)
            })
        };
        let (_, _, page) = keys(&["gg"]);
        assert_eq!(keys(&["200Gzt"]), (199, 199, 199 + page));
        let (line, top, bottom) = keys(&["zb"]);
        assert_eq!((line, bottom), (199, 199));
        // 部品が上下に残す行の内側に置き、画面は動かさない。
        let (first, ..) = keys(&["H"]);
        let margin = first - top;
        assert!((1..=3).contains(&margin));
        let below = margin - 1;
        assert_eq!(keys(&["L"]), (bottom - below, top, bottom));
        let (line, ..) = keys(&["M"]);
        assert!(line.abs_diff(usize::midpoint(top, bottom)) <= 1);
        // カーソルが見えている間は動かさず、外れたら端に移す。
        assert_eq!(keys(&["ctrl-e"]), (line, top + 1, bottom + 1));
        keys(&["H"]);
        let (line, top, _) = keys(&["3", "ctrl-e"]);
        assert_eq!(line, top + margin);
        keys(&["L"]);
        let (line, _, bottom) = keys(&["ctrl-y"]);
        assert_eq!(line, bottom - below);
    }

    #[gpui_kit::test]
    async fn wrapped_rows_are_moved_by_gj(cx: &mut TestAppContext) {
        // 長い行に日本語があれば折り返す。
        let long = "あいうえお ".repeat(4000);
        let text = format!("{long}\nb\n");
        let (_dir, handle, _tabs, editor) = open(cx, &text).await;
        let at = |cx: &TestAppContext| cx.read(|cx| editor.read(cx).cursor());
        type_text(cx, handle, "wgj");
        let below = at(cx);
        assert!(below > 0 && below < long.len());
        type_text(cx, handle, "gk");
        assert_eq!(at(cx), "あいうえお ".len());
        type_text(cx, handle, "j");
        assert_eq!(at(cx), long.len() + 1);
    }

    /// 日本語入力の確定は、本文の全体を置き換えたことになる。
    #[gpui_kit::test]
    async fn marks_survive_an_input_method(cx: &mut TestAppContext) {
        let (_dir, handle, _tabs, editor) = open(cx, "ab\ncd\n").await;
        type_text(cx, handle, "jlmaggi");
        handle
            .update(cx, |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.replace_and_mark_text_in_range(None, "か", None, window, cx);
                    editor.replace_text_in_range(None, "化", window, cx);
                });
            })
            .unwrap();
        press(cx, handle, "escape");
        type_text(cx, handle, "`a");
        let (text, at) = cx.read(|cx| {
            let editor = editor.read(cx);
            (editor.text().to_string(), editor.cursor())
        });
        assert_eq!(text, "化ab\ncd\n");
        assert_eq!(&text[at..], "d\n");
        type_text(cx, handle, ".");
        let text = cx.read(|cx| editor.read(cx).text().to_string());
        assert_eq!(text, "化ab\nc化d\n");
    }
}

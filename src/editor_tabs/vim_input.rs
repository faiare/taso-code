//! vim の組を選んでいるときの、エディタのキー。何をするかは [`vim`](crate::vim) が決め、ここでは
//! キーを受けて、前面のエディタに反映する。
//!
//! キーは割り当てより先に受ける。割り当ての後では、Enter や Backspace を部品が先に使ってしまう。

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{
    Copy, Cut, EditorState, Input, InputEvent, InputState, Paste, Redo, Rope, RopeExt as _, Undo,
};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, ContentMask, Context, Entity, Focusable as _,
    Global, InputHandler, InteractiveElement, IntoElement, KeystrokeEvent, ParentElement as _,
    Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, UTF16Selection, Window, canvas, div, fill, font, px, size,
};

use super::commands::{apply, indent_unit};
use super::{EditorTabs, OpenFile};
use crate::languages::PLAIN_TEXT;
use crate::localization::tr;
use crate::settings::{KeymapScheme, Settings};
use crate::vim::column::{CELL, Widths};
use crate::vim::{Clipboard, Key, Mode, Outcome, Picked, Search, Selection, Shared, View, Vim};

/// 1 つのファイルの vim の状態。
#[derive(Default)]
pub(super) struct VimFile {
    vim: Vim,
    /// 最後に見た選択。違っていたら、vim のキーの外で変わっている。
    selections: Vec<Selection>,
    /// 取り消しを 1 度にまとめている挿入の途中か。
    inserting: bool,
}

/// レジスタなど、ウィンドウをまたいで使うもの。キーを打つたびに変わるので、グローバルの変化としては
/// 知らせない。
#[derive(Clone, Default)]
struct SharedVim(Rc<RefCell<Shared>>);

impl Global for SharedVim {}

/// ウィンドウごとに持つもの。
#[derive(Default)]
pub(super) struct VimWindow {
    bar: Option<SearchBar>,
}

/// `/` で検索する文字を尋ねる欄。
struct SearchBar {
    /// 検索するエディタ。
    editor: Entity<EditorState>,
    input: Entity<InputState>,
    forward: bool,
    not_found: bool,
    _events: Subscription,
}

fn is_enabled(cx: &App) -> bool {
    Settings::keymap(cx) == KeymapScheme::Vim
}

impl EditorTabs {
    /// キーと設定を見張る。
    pub(super) fn watch_vim(cx: &mut Context<Self>) -> [Subscription; 2] {
        let this = cx.entity().downgrade();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if is_enabled(cx) {
                let handled = this.update(cx, |this, cx| this.press_vim_key(event, window, cx));
                if handled.unwrap_or(false) {
                    cx.stop_propagation();
                }
            }
        });
        let mut was_enabled = is_enabled(cx);
        let settings = cx.observe_global::<Settings>(move |this, cx| {
            let enabled = is_enabled(cx);
            if enabled != was_enabled {
                was_enabled = enabled;
                this.reset_vim(cx);
            }
        });
        [keys, settings]
    }

    /// 組を切り替えたら、どのファイルも初めの状態に戻す。
    fn reset_vim(&mut self, cx: &mut Context<Self>) {
        self.vim.bar = None;
        for tab in self.tabs.iter_mut() {
            if let Some(file) = tab.file_mut() {
                let vim = std::mem::take(&mut file.vim);
                if vim.inserting {
                    file.state.update(cx, |state, _| state.end_undo_group());
                }
            }
        }
        cx.notify();
    }

    /// ステータスバーに出す、前面のエディタのモード。
    pub fn vim_label(&self, cx: &App) -> Option<SharedString> {
        let file = self.active_file().filter(|_| is_enabled(cx))?;
        Some(file.vim.vim.label().into())
    }

    /// vim のキーとして使ったら `true`。
    fn press_vim_key(
        &mut self,
        event: &KeystrokeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // `⌘K ⌘I` のような、続けて打つキーの途中。
        if window.has_pending_keystrokes() {
            return false;
        }
        let Some(key) = key_of(event) else {
            return false;
        };
        if let Some(bar) = &self.vim.bar
            && bar.input.focus_handle(cx).is_focused(window)
        {
            if key != Key::Escape || bar.input.read(cx).is_composing() {
                return false;
            }
            self.close_search(true, window, cx);
            return true;
        }
        let Some(file) = self.editable_file(window, cx) else {
            return false;
        };
        let state = file.state.clone();
        self.see_selection(&state, cx);
        let is_insert = self
            .file_of(&state)
            .is_some_and(|file| file.vim.vim.mode() == Mode::Insert);
        // 挿入の間に打つ文字は、本文を写さずにそのまま渡す。
        if is_insert && !matches!(key, Key::Escape | Key::Ctrl('[')) {
            return false;
        }
        if is_insert {
            state.update(cx, EditorState::dismiss_lsp_overlays);
        }
        self.run_vim(&state, window, cx, |vim, view, shared| {
            vim.press(key, view, shared)
        })
    }

    /// 標準のキーでの写す・切り取る・貼り付けを、vim のモードに合わせる。
    pub(super) fn on_vim_clipboard<E: InteractiveElement>(element: E, cx: &Context<Self>) -> E {
        element
            .capture_action(cx.listener(|this, _: &Copy, window, cx| {
                this.use_vim_clipboard(Clipboard::Copy, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Cut, window, cx| {
                this.use_vim_clipboard(Clipboard::Cut, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                this.use_vim_clipboard(Clipboard::Paste, window, cx);
            }))
    }

    fn use_vim_clipboard(&mut self, using: Clipboard, window: &mut Window, cx: &mut Context<Self>) {
        if !is_enabled(cx) {
            return;
        }
        let Some(state) = self
            .editable_file(window, cx)
            .map(|file| file.state.clone())
        else {
            return;
        };
        self.see_selection(&state, cx);
        if self.run_vim(&state, window, cx, |vim, view, shared| {
            vim.use_clipboard(using, view, shared)
        }) {
            cx.stop_propagation();
        }
    }

    /// `run` に渡したエディタの状態から決まったことを行う。何もしないキーなら `false`。
    fn run_vim(
        &mut self,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Vim, &View, &mut Shared) -> Outcome,
    ) -> bool {
        let Some(file) = self.file_of(state) else {
            return false;
        };
        let label = file.vim.vim.label();
        let shared = cx.default_global::<SharedVim>().0.clone();
        let mut shared = shared.borrow_mut();
        shared.registers.is_synced = Settings::vim_clipboard(cx);
        let outcome = {
            let editor = state.read(cx);
            let text = editor.text().to_string();
            let map = editor.display_map();
            let is_hidden = |line| map.is_buffer_line_hidden(line);
            let selections = editor.selections();
            run(
                &mut file.vim.vim,
                &View {
                    text: &text,
                    selections: &selections,
                    cursor: editor.cursor(),
                    rank: 0,
                    page: editor.visible_row_range().map_or(1, |rows| rows.len()),
                    unit: &indent_unit(file.tab_size),
                    widths: Widths {
                        tab: file.tab_size.tab_size,
                        wide: wide_width(window, cx),
                    },
                    language: if file.light {
                        PLAIN_TEXT
                    } else {
                        file.language
                    },
                    is_hidden: (!map.folded_ranges().is_empty()).then_some(&is_hidden),
                    clipboard: &|| cx.read_from_clipboard()?.text(),
                },
                &mut shared,
            )
        };
        if let Some(text) = shared.registers.take_outgoing() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        }
        drop(shared);
        let is_insert = file.vim.vim.mode() == Mode::Insert;
        let (starts, ends) = (
            is_insert && !file.vim.inserting,
            !is_insert && file.vim.inserting,
        );
        file.vim.inserting = is_insert;
        let label_changed = label != file.vim.vim.label();

        let handled = outcome != Outcome::Pass;
        let mut search = None;
        state.update(cx, |state, cx| {
            if starts {
                collapse(state, cx);
                state.begin_undo_group();
            }
            match outcome {
                Outcome::Pass | Outcome::Nothing => {}
                Outcome::Select(selections) => state.set_selections(selections, cx),
                Outcome::Change(change) => {
                    collapse(state, cx);
                    apply(state, change, window, cx);
                }
                Outcome::Undo(times) => {
                    for _ in 0..times {
                        window.dispatch_action(Box::new(Undo), cx);
                    }
                }
                Outcome::Redo(times) => {
                    for _ in 0..times {
                        window.dispatch_action(Box::new(Redo), cx);
                    }
                }
                Outcome::AskSearch { forward } => search = Some(forward),
            }
            if ends {
                state.end_undo_group();
            }
            cx.notify();
        });
        let shown = state.read(cx).selections();
        if let Some(file) = self.file_of(state) {
            file.vim.selections = shown;
        }
        if let Some(forward) = search {
            self.ask_search(state.clone(), forward, window, cx);
        }
        if label_changed {
            cx.notify();
        }
        handled
    }

    /// マウスや移動など、vim のキーの外で選択が変わっていれば、モードを合わせる。
    pub(super) fn see_selection(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if !is_enabled(cx) {
            return;
        }
        let editor = state.read(cx);
        let selections = editor.selections();
        let picked: Vec<Picked> = selections
            .iter()
            .map(|(range, reversed)| Picked {
                first: range.start,
                last: last_char(editor.text(), range),
                reversed: *reversed,
                is_empty: range.is_empty(),
            })
            .collect();
        let Some(file) = self.file_of(state) else {
            return;
        };
        if file.vim.selections == selections {
            return;
        }
        file.vim.selections = selections;
        let label = file.vim.vim.label();
        file.vim.vim.selection_changed(&picked);
        if label != file.vim.vim.label() {
            cx.notify();
        }
    }

    fn ask_search(
        &mut self,
        editor: Entity<EditorState>,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let events =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.run_search(window, cx),
                    InputEvent::Blur => this.close_search(false, window, cx),
                    InputEvent::Change => {
                        if let Some(bar) = &mut this.vim.bar {
                            bar.not_found = false;
                            cx.notify();
                        }
                    }
                    InputEvent::Focus => {}
                },
            );
        input.update(cx, |input, cx| input.focus(window, cx));
        self.vim.bar = Some(SearchBar {
            editor,
            input,
            forward,
            not_found: false,
            _events: events,
        });
        cx.notify();
    }

    fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &self.vim.bar else {
            return;
        };
        let editor = bar.editor.clone();
        let text = bar.input.read(cx).value().to_string();
        if text.is_empty() {
            self.close_search(true, window, cx);
            return;
        }
        let search = Search::new(text, bar.forward);
        let mut found = false;
        self.run_vim(&editor, window, cx, |vim, view, shared| {
            let outcome = vim.search(search, view, shared);
            found = outcome.is_some();
            outcome.unwrap_or(Outcome::Nothing)
        });
        if found {
            self.close_search(true, window, cx);
        } else if let Some(bar) = &mut self.vim.bar {
            bar.not_found = true;
            cx.notify();
        }
    }

    /// 検索の欄を閉じる。`refocus` なら、エディタにフォーカスを戻す。
    fn close_search(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.vim.bar.take() else {
            return;
        };
        if let Some(file) = self.file_of(&bar.editor) {
            file.vim.vim.forget_command();
        }
        if refocus {
            bar.editor.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    /// 前面のエディタの下に出す、検索の欄。
    pub(super) fn render_vim_search(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let active = self.active_file()?;
        let bar = self.vim.bar.as_ref()?;
        if bar.editor != active.state {
            return None;
        }
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_sm()
                .child(if bar.forward { "/" } else { "?" })
                .child(
                    div().flex_1().child(
                        Input::new(&bar.input)
                            .small()
                            .appearance(false)
                            .aria_label(tr!(
                                "ファイルの中を検索",
                                "Search in file",
                                "파일에서 검색"
                            )),
                    ),
                )
                .children(bar.not_found.then(|| {
                    let message = tr!("見つかりません", "Not found", "찾을 수 없음");
                    div()
                        .id("vim-search-not-found")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(message)
                        .text_color(cx.theme().danger)
                        .child(message)
                })),
        )
    }
}

impl OpenFile {
    /// 文字を入れないモードの間、エディタの上に重ねるもの。カーソルのある文字を塗り、日本語入力などが
    /// キーを先に取らないようにする。
    pub(super) fn render_vim_cursor(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        if !is_enabled(cx) || self.vim.vim.mode() == Mode::Insert {
            return None;
        }
        let heads = self.vim.vim.heads();
        let state = self.state.clone();
        Some(
            canvas(
                |_, _, _| (),
                move |_, (), window, cx| {
                    let focus = state.focus_handle(cx);
                    window.handle_input(&focus, NoTextInput, cx);
                    if !focus.is_focused(window) {
                        return;
                    }
                    let editor = state.read(cx);
                    // 部品が選択を変えた直後は、vim の側の状態がまだ古い。
                    let blocks: Vec<_> = editor
                        .selections()
                        .iter()
                        .enumerate()
                        .map(|(ix, (range, reversed))| match heads.get(ix) {
                            Some(Some(head)) => *head,
                            _ if *reversed => range.start,
                            _ => range.end,
                        })
                        .filter_map(|head| cursor_block(editor, head))
                        .collect();
                    let color = cx.theme().foreground.opacity(0.4);
                    let mask = ContentMask {
                        bounds: editor.input_bounds(),
                    };
                    window.with_content_mask(Some(mask), |window| {
                        for block in blocks {
                            window.paint_quad(fill(block, color));
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
    }
}

/// `head` の文字を囲む四角。画面の外なら `None`。
fn cursor_block(editor: &EditorState, head: usize) -> Option<Bounds<Pixels>> {
    let text = editor.text();
    let head = head.min(text.len());
    let char = text
        .char_at(head)
        .filter(|char| !char.is_control() || *char == '\t');
    let next = head + char.map_or(0, char::len_utf8);
    let start = editor.range_to_bounds(&(head..head))?;
    let height = start.size.height;
    // 行の終わりや、折り返しの境目では、半角 1 文字ほどの幅にする。
    let width = editor
        .range_to_bounds(&(head..next))
        .filter(|bounds| bounds.size.height <= height && bounds.size.width > px(1.))
        .map_or(height * 0.4, |bounds| bounds.size.width);
    let gutter = editor.input_bounds().left() + editor.line_number_width();
    (start.left() >= gutter).then(|| Bounds::new(start.origin, size(width, height)))
}

/// 全角 1 文字の幅。フォントによっては、半角のちょうど 2 倍ではない。
fn wide_width(window: &Window, cx: &App) -> usize {
    let theme = cx.theme();
    let text = window.text_system();
    let font = text.resolve_font(&font(theme.mono_font_family.clone()));
    let width = |char| f32::from(text.layout_width(font, theme.mono_font_size, char));
    let ratio = width('あ') / width('a');
    if !(1. ..=3.).contains(&ratio) {
        return 2 * CELL;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "比の範囲は確かめた"
    )]
    let wide = (ratio * CELL as f32).round() as usize;
    wide
}

/// 選択の最後の文字の先頭。選んでいなければ、カーソルの位置。
fn last_char(text: &Rope, range: &Range<usize>) -> usize {
    let mut last = range.end.saturating_sub(1).max(range.start);
    while last > range.start && !text.is_char_boundary(last) {
        last -= 1;
    }
    last
}

/// 取り消したときに選択が戻らないよう、カーソルだけにする。
fn collapse(state: &mut EditorState, cx: &mut Context<EditorState>) {
    let cursors = state.selections().into_iter();
    let cursors = cursors.map(|(range, _)| (range.start..range.start, false));
    state.set_selections(cursors.collect(), cx);
}

/// vim が扱うキー。⌘ や ⌥ との組み合わせと、⇧ と矢印での選択は、ふだんの割り当てに任せる。
fn key_of(event: &KeystrokeEvent) -> Option<Key> {
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    if modifiers.platform {
        return None;
    }
    if modifiers.alt {
        // ドイツ語などの配列では、⌥ で `[` や `{` を打つ。英語や日本語の配列の ⌥ では ASCII の記号は
        // 出ないので、割り当てと取り違えない。
        let mut chars = stroke.key_char.as_deref()?.chars();
        return match (chars.next(), chars.next(), modifiers.control) {
            (Some(char), None, false)
                if char.is_ascii_punctuation() && stroke.key != *char.encode_utf8(&mut [0; 4]) =>
            {
                Some(Key::Char(char))
            }
            _ => None,
        };
    }
    if modifiers.control {
        let mut chars = stroke.key.chars();
        return match (chars.next(), chars.next(), modifiers.shift) {
            (Some(char), None, false) => Some(Key::Ctrl(char)),
            _ => None,
        };
    }
    let named = match stroke.key.as_str() {
        "escape" => Some(Key::Escape),
        "enter" => Some(Key::Enter),
        "backspace" => Some(Key::Backspace),
        "delete" => Some(Key::Delete),
        "left" => Some(Key::Left),
        "right" => Some(Key::Right),
        "up" => Some(Key::Up),
        "down" => Some(Key::Down),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" => Some(Key::PageUp),
        "pagedown" => Some(Key::PageDown),
        "space" => Some(Key::Char(' ')),
        "tab" => Some(Key::Char('\t')),
        _ => None,
    };
    if named.is_some() {
        return named.filter(|key| !modifiers.shift || matches!(key, Key::Char(_)));
    }
    let typed = stroke.key_char.as_deref().unwrap_or(&stroke.key);
    let mut chars = typed.chars();
    match (chars.next(), chars.next()) {
        (Some(char), None) => Some(Key::Char(if modifiers.shift && stroke.key_char.is_none() {
            char.to_ascii_uppercase()
        } else {
            char
        })),
        _ => None,
    }
}

/// 文字を受けない入力先。エディタの後に登録すると、こちらが使われる。
struct NoTextInput;

impl InputHandler for NoTextInput {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        None
    }

    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        None
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {}

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        None
    }

    fn character_index_for_point(
        &mut self,
        _: gpui_kit::Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&mut self, _: &mut Window, _: &mut App) -> bool {
        false
    }
}

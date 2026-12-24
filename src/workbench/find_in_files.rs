//! ファイルの中身の検索。

use std::path::Path;

use gpui_kit::{App, Context, Entity, Focusable as _, Window};
use lsp_types::Position;

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::lsp::Encoding;
use crate::text_search::{OpenMatch, TextSearch};
use crate::windows::FindInFiles;

impl Workbench {
    /// 検索のツールウィンドウの中にフォーカスがあるか。
    pub(super) fn text_search_contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.text_search
            .focus_handle(cx)
            .contains_focused(window, cx)
    }

    /// ⌘⇧F。検索のツールウィンドウを開いて、入力欄にフォーカスを移す。エディタで選んでいる文が
    /// あれば、それを探す。
    pub(super) fn find_in_files(
        &mut self,
        _: &FindInFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.show_text_search(window, cx) {
            return;
        }
        // 検索の入力欄にいるときは、打った文を残す。
        let selected = self
            .editor
            .read(cx)
            .active_editor()
            .filter(|editor| editor.focus_handle(cx).contains_focused(window, cx))
            .map(|editor| editor.read(cx).selected_value());
        // 行をまたぐ文は探せない。
        let text = selected
            .as_ref()
            .and_then(|text| text.lines().next())
            .filter(|line| !line.trim().is_empty());
        self.text_search
            .update(cx, |search, cx| search.open(text, window, cx));
    }

    /// 検索のツールウィンドウを開いて、`dir` の中だけを探す。
    pub(super) fn find_in_directory(
        &mut self,
        dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_text_search(window, cx) {
            self.text_search
                .update(cx, |search, cx| search.open_in(dir, window, cx));
        }
    }

    /// 検索のツールウィンドウを開き、検索できるかを返す。
    fn show_text_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.layout.is_open(ToolWindow::Search);
        if !self.trusted {
            // 使えない理由を見せるだけなので、フォーカスは移さない。
            if !open {
                self.toggle_tool(ToolWindow::Search, window, cx);
            }
            return false;
        }
        if !open {
            self.layout.toggle(ToolWindow::Search);
            cx.notify();
        }
        true
    }

    pub(super) fn open_match(
        &mut self,
        _: &Entity<TextSearch>,
        found: &OpenMatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = Position::new(found.line, found.column);
        self.jump_to(&found.path, position, Encoding::Utf8, window, cx);
    }
}

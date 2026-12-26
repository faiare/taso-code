//! 補完で `()` まで入れた直後に、続けて打った `(` を読み飛ばす。
//!
//! 閉じ括弧は部品が読み飛ばす。開き括弧は、いつものように名前の後に打っても二重にならないよう、
//! ここで受ける。

use gpui_kit::component::input::{EditorState, InputEditsEvent};
use gpui_kit::{App, Context, KeyDownEvent, Window};
use lsp_types::CompletionTextEdit;

use super::{EditorTabs, OpenFile};

impl OpenFile {
    /// 本文が変わった。補完の確定で `()` が入ったなら、カーソルの位置を覚える。
    pub(super) fn note_completed_call(&mut self, event: &InputEditsEvent, cx: &App) {
        let editor = self.state.read(cx);
        self.completed_call = is_accepted_call(editor, event).then(|| editor.cursor());
    }
}

/// `event` が、`(` までか `()` までを入れる候補を確定した編集か。
fn is_accepted_call(editor: &EditorState, event: &InputEditsEvent) -> bool {
    event.edits().iter().any(|(edit, after)| {
        // 1 文字ずつ打つ間は、候補と比べない。
        if edit.new_end_byte - edit.start_byte < 2 {
            return false;
        }
        let inserted = after.slice(edit.start_byte..edit.new_end_byte);
        let items = &editor.completion_menu_state().items;
        items.iter().any(|item| match &item.text_edit {
            Some(CompletionTextEdit::Edit(edit)) => {
                edit.new_text.ends_with(['(', ')']) && inserted == edit.new_text.as_str()
            }
            _ => false,
        })
    })
}

impl EditorTabs {
    pub(super) fn skip_typed_parenthesis(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self
            .editable_file(window, cx)
            .map(|file| file.state.clone())
        else {
            return;
        };
        let at = self
            .file_of(&state)
            .and_then(|file| file.completed_call.take());
        let stroke = &event.keystroke;
        if stroke.key_char.as_deref() != Some("(") || stroke.modifiers.platform {
            return;
        }
        let editor = state.read(cx);
        let Some(at) = at.filter(|at| editor.selections() == [(*at..*at, false)]) else {
            return;
        };
        let text = editor.text();
        let before: Vec<char> = text.chars_at(at).reversed().take(2).collect();
        let inside = match before[..] {
            [')', '('] => at - 1,
            ['(', _] if text.chars_at(at).next() == Some(')') => at,
            _ => return,
        };
        cx.stop_propagation();
        if inside != at {
            state.update(cx, |state, cx| state.set_selected_range(inside..inside, cx));
        }
    }
}

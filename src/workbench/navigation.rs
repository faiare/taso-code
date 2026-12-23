//! 行へ移動。

use gpui_kit::{AppContext as _, Context, SharedString, Window};

use super::Workbench;
use crate::editor_tabs::{GoToLine, parse_position};
use crate::name_dialog::{self, NamePrompt};

impl Workbench {
    /// 行の番号（`行:列` でもよい）を尋ねて、前面のエディタのその位置へ移る。
    pub(super) fn go_to_line(&mut self, _: &GoToLine, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.read(cx).active_editor() else {
            return;
        };
        let cursor = editor.read(cx).cursor_position();
        let initial = format!("{}:{}", cursor.line + 1, cursor.character + 1);
        let tabs = self.editor.clone();
        name_dialog::open(
            NamePrompt {
                title: "行へ移動（行:列）".into(),
                selected: Some(0..initial.len()),
                initial,
                ok_label: "移動",
                checkbox: None,
            },
            move |answer, _, window, cx| {
                let position = parse_position(answer)
                    .ok_or_else(|| SharedString::from("行の番号を入れてください"))?;
                cx.update_entity(&tabs, |tabs, cx| tabs.go_to(position, window, cx));
                Ok(())
            },
            window,
            cx,
        );
    }
}

//! 行へ移動。

use gpui_kit::{App, AppContext as _, Entity, SharedString, Window};

use super::{EditorTabs, parse_position};
use crate::localization::tr;
use crate::name_dialog::{self, NamePrompt};

/// 行の番号（`行:列` でもよい）を尋ねて、`tabs` の前面のエディタのその位置へ移る。
pub fn prompt_for_line(tabs: &Entity<EditorTabs>, window: &mut Window, cx: &mut App) {
    let Some(editor) = tabs.read(cx).active_editor() else {
        return;
    };
    let cursor = editor.read(cx).cursor_position();
    let initial = format!("{}:{}", cursor.line + 1, cursor.character + 1);
    let tabs = tabs.clone();
    name_dialog::open(
        NamePrompt {
            title: tr!("行へ移動（行:列）", "Go to line:column", "줄:열로 이동").into(),
            selected: Some(0..initial.len()),
            initial,
            ok_label: tr!("移動", "Go", "이동"),
            checkbox: None,
            blank: None,
        },
        move |answer, _, window, cx| {
            let position = parse_position(answer).ok_or_else(|| {
                SharedString::from(tr!(
                    "行の番号を入れてください",
                    "Enter a line number",
                    "줄 번호를 입력하세요"
                ))
            })?;
            cx.update_entity(&tabs, |tabs, cx| tabs.go_to(position, window, cx));
            Ok(())
        },
        window,
        cx,
    );
}

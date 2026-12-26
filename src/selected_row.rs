//! 一覧で選んでいる行の強調。キーがその一覧に届くかどうかを、見た目で分ける。

use gpui_kit::component::list::ListItem;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Theme};
use gpui_kit::{App, Hsla, Styled as _};

/// `item` を選んでいる行として描く。`focused` なら（キーがこの一覧に届くなら）テーマの選択の色と
/// 枠で、フォーカスが別の所にあるなら目立たない色で塗る。
pub fn highlight(item: ListItem, focused: bool, cx: &App) -> ListItem {
    if focused {
        item.selected(true).secondary_selected(true)
    } else {
        // `confirmed` は、チェックのアイコンを渡さなければ、ホバーの色で塗り替えなくなるだけ。
        item.confirmed(true).bg(unfocused_background(cx.theme()))
    }
}

/// フォーカスが別の所にあるときの、選んでいる行の背景。
pub fn unfocused_background(theme: &Theme) -> Hsla {
    theme.secondary
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::unfocused_background;
    use crate::appearance::contrast::blend;
    use crate::appearance::{each_scheme, to_u32};

    #[gpui_kit::test]
    fn an_unfocused_selection_differs_from_a_focused_one_and_other_rows(cx: &mut TestAppContext) {
        let mut failures = Vec::new();
        each_scheme(cx, |scheme, theme| {
            let shown = |color| to_u32(blend(theme.background, color));
            let selected = shown(unfocused_background(theme));
            for (name, other) in [
                ("focused", theme.list_active),
                ("hover", theme.list_hover),
                ("normal", theme.background),
            ] {
                if selected == shown(other) {
                    failures.push(format!("{scheme} {name}"));
                }
            }
        });
        assert!(failures.is_empty(), "{failures:#?}");
    }
}

//! 一覧で選んでいる行の強調。キーがその一覧に届くかどうかを、見た目で分ける。

use gpui_kit::component::list::ListItem;
use gpui_kit::component::{ActiveTheme as _, Selectable as _};
use gpui_kit::{App, Hsla, Styled as _};

/// `item` を選んでいる行として描く。`focused` なら（キーがこの一覧に届くなら）テーマの選択の色と
/// 枠で、フォーカスが別の所にあるなら目立たない色で塗る。
pub fn highlight(item: ListItem, focused: bool, cx: &App) -> ListItem {
    if focused {
        item.selected(true).secondary_selected(true)
    } else {
        // `confirmed` は、チェックのアイコンを渡さなければ、ホバーの色で塗り替えなくなるだけ。
        item.confirmed(true).bg(unfocused_background(cx))
    }
}

/// フォーカスが別の所にあるときの、選んでいる行の背景。
pub fn unfocused_background(cx: &App) -> Hsla {
    cx.theme().secondary
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};

    use super::unfocused_background;

    #[gpui_kit::test]
    fn an_unfocused_selection_differs_from_a_focused_one_and_other_rows(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            cx.update(|cx| {
                Theme::change(mode, None, cx);
                let theme = cx.theme();
                let color = unfocused_background(cx);
                assert_ne!(color, theme.list_active, "{mode:?}");
                assert_ne!(color, theme.list_hover, "{mode:?}");
                assert_ne!(color, theme.background, "{mode:?}");
            });
        }
    }
}

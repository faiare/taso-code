//! 初めて起動したときに、言語・テーマ・キーの組を選んでもらうダイアログ。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{App, IntoElement, ParentElement as _, Styled as _, Window, div, px};

use crate::localization::tr;
use crate::recent_projects::RecentProjectsStore;
use crate::settings::Settings;
use crate::settings::view::choices;

/// 尋ねるか。前から使っている人には尋ねない。
pub fn is_needed(cx: &App) -> bool {
    Settings::is_unwritten(cx) && RecentProjectsStore::recent(cx).paths().is_empty()
}

/// 選んだものは、その場で効いて保存される。何も選ばずに閉じても、次からは尋ねない。
pub fn open(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let row = |title: &'static str, control: gpui_kit::AnyElement| {
            h_flex()
                .gap_4()
                .justify_between()
                .child(div().text_sm().child(title))
                .child(control)
        };
        dialog
            .title(tr!(
                "Taso Code を使い始める",
                "Set up Taso Code",
                "Taso Code 시작 설정"
            ))
            .w(px(440.))
            .child(
                v_flex()
                    .gap_3()
                    .child(row(
                        tr!("言語", "Language", "언어"),
                        choices::language(cx).into_any_element(),
                    ))
                    .child(row(
                        tr!("テーマ", "Theme", "테마"),
                        choices::theme(cx).into_any_element(),
                    ))
                    .child(row(
                        tr!("キーの組", "Keymap preset", "키맵 프리셋"),
                        choices::keymap(cx).into_any_element(),
                    ))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr!(
                                "後から「設定…」で変えられます。",
                                "You can change these later in Settings.",
                                "나중에 설정에서 변경할 수 있습니다."
                            )),
                    ),
            )
            .footer(DialogFooter::new().child(
                DialogAction::new().child(Button::new("start").primary().label(tr!(
                    "始める",
                    "Get started",
                    "시작하기"
                ))),
            ))
            .on_ok(|_, _, _| true)
            .on_close(|_, _, cx| Settings::write_if_missing(cx))
    });
}

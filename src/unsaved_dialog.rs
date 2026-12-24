//! 自動では保存できない変更を捨てるかもしれない操作（タブ・ウィンドウを閉じる、終了する）の
//! 前に出す確認。

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{App, ParentElement as _, SharedString, Styled as _, Window, div, px};

use crate::localization::tr;

type Choice = Rc<dyn Fn(&mut Window, &mut App)>;

/// 「保存」「保存しない」「キャンセル」を選ばせる。キャンセルなら何もしない。
pub fn confirm(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    on_save: impl Fn(&mut Window, &mut App) + 'static,
    on_discard: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title = title.into();
    let message = message.into();
    let on_save: Choice = Rc::new(on_save);
    let on_discard: Choice = Rc::new(on_discard);
    window.open_dialog(cx, move |dialog, _, cx| {
        let on_save = on_save.clone();
        let on_discard = on_discard.clone();
        dialog
            .title(title.clone())
            .w(px(440.))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(message.clone()),
            )
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label(tr!(
                        "キャンセル",
                        "Cancel",
                        "취소"
                    ))))
                    .child(
                        Button::new("discard")
                            .danger()
                            .label(tr!("保存しない", "Don’t save", "저장 안 함"))
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                on_discard(window, cx);
                            }),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("save")
                                .primary()
                                .label(tr!("保存", "Save", "저장")),
                        ),
                    ),
            )
            .on_ok(move |_, window, cx| {
                on_save(window, cx);
                true
            })
    });
}

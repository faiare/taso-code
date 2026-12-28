//! 自動では保存できない変更を捨てるかもしれない操作（タブ・ウィンドウを閉じる、終了する）の
//! 前に出す確認。

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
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
                            .label(tr!("保存しない", "Don't save", "저장 안 함"))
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

/// GitHub に送っていない書きかけを捨てるかを確かめる。
pub fn confirm_discard(
    on_discard: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_discard: Choice = Rc::new(on_discard);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let on_discard = on_discard.clone();
        alert
            .title(tr!(
                "書きかけの内容を捨てますか？",
                "Discard what you wrote?",
                "작성 중인 내용을 버리시겠습니까?"
            ))
            .description(tr!(
                "GitHub にまだ送っていない文は、保存されません。",
                "Text that hasn't been sent to GitHub is not saved.",
                "GitHub에 아직 보내지 않은 글은 저장되지 않습니다."
            ))
            .confirm()
            .ok_text(tr!("捨てる", "Discard", "버리기"))
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(tr!("キャンセル", "Cancel", "취소"))
            .on_ok(move |_, window, cx| {
                // 閉じた後のタブやエディタにフォーカスを移せるよう、ダイアログを閉じてから行う。
                let on_discard = on_discard.clone();
                window.defer(cx, move |window, cx| on_discard(window, cx));
                true
            })
    });
}

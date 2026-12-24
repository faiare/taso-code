//! エディタでも画像のタブでも開けないファイルの案内。理由と、ほかの開き方を出す。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{App, ParentElement as _, Styled as _, Window, div, px};

use crate::file_ops::display_name;
use crate::file_tree::REVEAL_LABEL;

/// `path` を開けない理由と、ほかの開き方を出す。
pub fn show(path: PathBuf, reason: String, window: &mut Window, cx: &mut App) {
    let title = format!("{} を開けません", display_name(&path));
    window.open_dialog(cx, move |dialog, _, cx| {
        let (opened, revealed) = (path.clone(), path.clone());
        dialog
            .title(title.clone())
            .w(px(480.))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(reason.clone()),
            )
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label("閉じる")))
                    .child(
                        Button::new("open-with-default-app")
                            .label("既定のアプリで開く")
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                cx.open_with_system(&opened);
                            }),
                    )
                    .child(
                        DialogAction::new()
                            .child(Button::new("reveal").primary().label(REVEAL_LABEL)),
                    ),
            )
            .on_ok(move |_, _, cx| {
                cx.reveal_path(&revealed);
                true
            })
    });
}

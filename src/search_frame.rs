//! 画面の上に重ねて出す検索（どこでも検索・ファイルの構造）の、共通の枠。

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::command::Command;
use gpui_kit::component::input::Escape;
use gpui_kit::{
    App, Div, InteractiveElement as _, ParentElement as _, SharedString, Stateful, Styled as _,
    TestSupportExt as _, Window, div, px, rems,
};

/// `command` を枠に入れて、画面の上のほうに出す。Esc と枠の外のクリックで `dismiss` を呼ぶ。
pub fn overlay(
    id: &'static str,
    command: Command,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let dismiss = Rc::new(dismiss);
    // 下の画面に、クリックもスクロールも届かないようにする。
    div()
        .id(SharedString::from(format!("{id}-backdrop")))
        .absolute()
        .inset_0()
        .occlude()
        .child(
            div()
                .id(id)
                .test_support()
                .absolute()
                .top(px(80.))
                .left_0()
                .right_0()
                .mx_auto()
                .w(px(640.))
                .max_w_full()
                .bg(cx.theme().popover)
                .text_color(cx.theme().popover_foreground)
                .border_1()
                .border_color(cx.theme().border)
                .rounded(cx.theme().radius_lg)
                .shadow_lg()
                .overflow_hidden()
                // 部品は、打った文字があると 1 度目の Esc で消すだけにする。
                .capture_action({
                    let dismiss = dismiss.clone();
                    move |_: &Escape, window, cx| {
                        cx.stop_propagation();
                        dismiss(window, cx);
                    }
                })
                .on_mouse_down_out(move |_, window, cx| dismiss(window, cx))
                .child(command.bordered(false).max_h(rems(24.))),
        )
}

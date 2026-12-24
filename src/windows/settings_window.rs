//! 設定のウィンドウの開閉。アプリに 1 つだけ開く。
//!
//! 「開いているもの」には数えない。最後のプロジェクトを閉じればウェルカム画面に戻り、
//! ウェルカム画面を閉じれば、設定が開いていてもアプリを終える（`registry` に載せない）。

use gpui_kit::{App, AppContext as _, WindowId, px, size};

use super::placement::{self, WindowSizes};
use super::{Windows, activate, active_display, displays, retitle_with_language, window_options};
use crate::appearance;
use crate::localization::tr;
use crate::settings::view::SettingsView;

const SIZES: WindowSizes = WindowSizes {
    initial: size(px(680.), px(600.)),
    min: size(px(480.), px(360.)),
};

/// 設定のウィンドウの状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    /// 頼んでから開くまでの間。続けて頼まれても、2 つ目を開かない。
    Opening,
    Open(WindowId),
}

/// 設定のウィンドウを開く。開いていれば前面に出す。
pub fn open(cx: &mut App) {
    match cx.global::<Windows>().settings {
        State::Open(window) => activate(window, cx),
        State::Opening => {}
        State::Closed => {
            cx.global_mut::<Windows>().settings = State::Opening;
            let placement = placement::place(None, &displays(cx), active_display(cx), SIZES, &[]);
            let options = window_options(&title(), placement, SIZES.min);
            let opening = gpui_kit::open_window(options, cx, |window, cx| {
                cx.global_mut::<Windows>().settings =
                    State::Open(window.window_handle().window_id());
                appearance::follow_system(window, cx);
                cx.new(|cx| {
                    retitle_with_language(title, window, cx);
                    SettingsView::new(window, cx)
                })
            });
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    eprintln!("設定のウィンドウを開けません: {error:#}");
                    cx.update(|cx| cx.global_mut::<Windows>().settings = State::Closed);
                }
            })
            .detach();
        }
    }
}

fn title() -> String {
    tr!("設定", "Settings", "설정").to_owned()
}

/// `window` が閉じた。設定のウィンドウなら、次に頼まれたときに開き直す。
pub fn closed(window: WindowId, cx: &mut App) {
    let settings = &mut cx.global_mut::<Windows>().settings;
    if *settings == State::Open(window) {
        *settings = State::Closed;
    }
}

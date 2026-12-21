//! テーマのライト・ダークを OS の外観に合わせる。

use gpui_kit::component::Theme;
use gpui_kit::{App, Window};

/// `window` の外観（OS のライト・ダーク）をテーマに当て、以後の OS 側の切り替えにも追従させる。
///
/// 追従はウィンドウが閉じるまで続く。
pub fn follow_system_appearance(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    window
        .observe_window_appearance(|window, cx| Theme::sync_system_appearance(Some(window), cx))
        .detach();
}

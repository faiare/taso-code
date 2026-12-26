//! 設定のウィンドウを、アプリの中のほかのウィンドウより手前に保つための、OS の呼び出し。
//!
//! GPUI の `WindowKind::Floating` は使わない。macOS では別の種類（`NSPanel`）のウィンドウになり、
//! `App::active_window` に出ないので、前面にある間、メニューの項目が届かなくなる。

#[cfg(target_os = "macos")]
pub use macos::{float, lower, number, prepare};
#[cfg(not(target_os = "macos"))]
pub use other::{float, lower, number, prepare};

/// アプリは macOS だけに対応する。ほかの OS ではテストを動かすだけなので、何もしない。
#[cfg(not(target_os = "macos"))]
mod other {
    use gpui_kit::Window;

    pub fn prepare(_: &Window) {}

    pub fn float(_: &Window) {}

    pub fn lower(_: &Window, _behind: Option<isize>) {}

    pub fn number(_: &Window) -> Option<isize> {
        None
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use gpui_kit::Window;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSFloatingWindowLevel, NSNormalWindowLevel, NSView, NSWindow, NSWindowCollectionBehavior,
        NSWindowOrderingMode,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// `window` の `NSWindow`。テストのウィンドウにはない。
    fn native(window: &Window) -> Option<Retained<NSWindow>> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        #[expect(
            unsafe_code,
            reason = "GPUI は、ウィンドウの NSView をポインタでしか渡さない"
        )]
        // SAFETY: GPUI が渡すのは、`window` が生きている間は有効な `NSView` で、`Window` は
        // メインスレッドでしか触れない。
        let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        view.window()
    }

    /// 開いて見せる前に一度だけ呼ぶ。アプリが背面に回っている間は隠し、ほかのアプリの手前に残さない。
    /// フルスクリーンのプロジェクトからも、その Space の中に出す。
    pub fn prepare(window: &Window) {
        if let Some(window) = native(window) {
            window.setHidesOnDeactivate(true);
            window.setCollectionBehavior(
                NSWindowCollectionBehavior::MoveToActiveSpace
                    | NSWindowCollectionBehavior::FullScreenAuxiliary,
            );
        }
    }

    /// ほかのウィンドウより手前に保つ。
    pub fn float(window: &Window) {
        if let Some(window) = native(window) {
            window.setLevel(NSFloatingWindowLevel);
        }
    }

    /// 手前に保つのをやめる。`behind` があれば、その番号のウィンドウのすぐ後ろに置く。
    pub fn lower(window: &Window, behind: Option<isize>) {
        let Some(window) = native(window) else {
            return;
        };
        window.setLevel(NSNormalWindowLevel);
        // しまってあるウィンドウを並べ直すと、画面に出てしまう。
        if let Some(behind) = behind
            && window.isVisible()
        {
            window.orderWindow_relativeTo(NSWindowOrderingMode::Below, behind);
        }
    }

    /// 重なりを決めるのに使う、ウィンドウの番号。画面に出ていなければ `None`。
    pub fn number(window: &Window) -> Option<isize> {
        let window = native(window)?;
        window.isVisible().then(|| window.windowNumber())
    }
}

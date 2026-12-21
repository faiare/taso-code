mod appearance;
mod workbench;

use gpui_kit::{App, AppContext, Bounds, QuitMode, TaskExt, WindowBounds, WindowOptions, px, size};

use workbench::Workbench;

fn main() {
    gpui_kit::application()
        // gpui-kit のコンポーネントが描くアイコンは、この Assets がないと空白になる。
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    appearance::follow_system_appearance(window, cx);
                    cx.new(|_| Workbench::new(window))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

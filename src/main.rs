mod appearance;
mod assets;
mod file_tree;
mod workbench;

use std::path::PathBuf;
use std::process::ExitCode;

use gpui_kit::{App, AppContext, Bounds, QuitMode, TaskExt, WindowBounds, WindowOptions, px, size};

use workbench::Workbench;

fn main() -> ExitCode {
    let root = match project_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("プロジェクトのディレクトリを開けません: {error}");
            return ExitCode::FAILURE;
        }
    };
    gpui_kit::application()
        // gpui-kit のコンポーネントが描くアイコンは、この Assets がないと空白になる。
        .with_assets(assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            file_tree::init(cx);
            let bounds = Bounds::centered(None, size(px(1200.0), px(800.0)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    appearance::follow_system_appearance(window, cx);
                    cx.new(|cx| Workbench::new(root, window, cx))
                },
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    ExitCode::SUCCESS
}

/// 開くプロジェクトのディレクトリ。引数で渡されたパス、なければ作業ディレクトリ。
fn project_root() -> std::io::Result<PathBuf> {
    let root = match std::env::args_os().nth(1) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_dir()?,
    };
    let root = root.canonicalize()?;
    if root.is_dir() {
        Ok(root)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            root.display().to_string(),
        ))
    }
}

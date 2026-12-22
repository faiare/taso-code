mod app_data;
mod appearance;
mod assets;
mod diff_view;
mod document;
mod editor_tabs;
mod file_ops;
mod file_tree;
mod file_watcher;
mod git;
mod git_dialogs;
mod git_log;
mod git_menus;
mod git_state;
mod lsp;
mod name_dialog;
mod project_states;
mod recent_projects;
mod tabs;
mod terminal;
mod terminal_tabs;
mod trust;
mod unsaved_dialog;
mod welcome;
mod window_state;
mod windows;
mod workbench;

use std::path::PathBuf;
use std::process::ExitCode;

use gpui_kit::{App, QuitMode};

use recent_projects::RecentProjectsStore;
use trust::TrustStore;
use window_state::WindowStateStore;
use workbench::PaneStateStore;

fn main() -> ExitCode {
    // 引数でディレクトリを渡されたら、ウェルカム画面を出さずにそれを開く。
    let root = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_kit::application()
        // gpui-kit のコンポーネントが描くアイコンは、この Assets がないと空白になる。
        .with_assets(assets::Assets)
        // 終えるのはウェルカム画面を閉じたときと、終了を選んだときだけ（`windows` が決める）。
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            // 部品の文言も、アプリの画面に合わせて日本語で出す。
            gpui_kit::component::set_locale("ja");
            file_watcher::init(cx);
            file_tree::init(cx);
            editor_tabs::init(cx);
            terminal::init(cx);
            terminal_tabs::init(cx);
            git_log::init(cx);
            RecentProjectsStore::init(cx);
            TrustStore::init(cx);
            WindowStateStore::init(cx);
            PaneStateStore::init(cx);
            windows::init(cx);
            match root {
                Some(root) => {
                    if let Err(error) = windows::open_project(&root, cx) {
                        eprintln!("{} を開けません: {error}", root.display());
                        windows::open_welcome(cx);
                    }
                }
                None => windows::open_welcome(cx),
            }
            cx.activate(true);
        });
    ExitCode::SUCCESS
}

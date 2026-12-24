mod app;
mod app_data;
mod appearance;
mod assets;
mod child_process;
mod diff_view;
mod document;
mod download_dialog;
#[cfg(test)]
mod e2e;
mod editing;
mod editor_scroll;
mod editor_tabs;
mod exclusions;
mod file_ops;
mod file_tree;
mod file_watcher;
mod file_window;
mod formatter;
mod git;
mod git_dialogs;
mod git_log;
mod git_menus;
mod git_state;
mod grouped_rows;
mod image_file;
mod image_view;
mod languages;
mod lsp;
mod markdown_preview;
mod name_dialog;
mod notifications;
mod problems;
mod project_states;
mod quick_search;
mod recent_projects;
mod resource_usage;
mod rewrite;
mod shutdown;
mod status_bar;
mod tabs;
mod terminal;
mod terminal_tabs;
#[cfg(test)]
mod test_wait;
mod text_search;
mod trust;
mod unopenable;
mod unsaved_dialog;
mod usages;
mod welcome;
mod window_closing;
mod window_state;
mod windows;
mod workbench;

use std::path::PathBuf;
use std::process::ExitCode;

use gpui_kit::{App, QuitMode};

use terminal::Program;

fn main() -> ExitCode {
    // 引数でディレクトリを渡されたら、ウェルカム画面を出さずにそれを開く。
    let root = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_kit::application()
        // gpui-kit のコンポーネントが描くアイコンは、この Assets がないと空白になる。
        .with_assets(assets::Assets)
        // 終えるのはウェルカム画面を閉じたときと、終了を選んだときだけ（`windows` が決める）。
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            app::init(app_data::default_dir(), Program::login_shell(), cx);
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

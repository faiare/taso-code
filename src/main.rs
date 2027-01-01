mod app;
mod app_bundle;
mod app_data;
mod app_update;
mod appearance;
mod assets;
mod assist;
mod bookmarks;
mod breadcrumbs;
mod call_hierarchy;
mod child_process;
mod command_line_tool;
mod commit_panel;
mod conflict_view;
mod debugger;
mod dependencies;
mod diff_view;
mod docker_paths;
mod document;
mod download;
mod download_dialog;
#[cfg(test)]
mod e2e;
mod editing;
mod editor_scroll;
mod editor_tabs;
mod exclusions;
mod external_files;
mod file_ops;
mod file_structure;
mod file_symbols;
mod file_tree;
mod file_types;
mod file_watcher;
mod file_window;
mod formatter;
mod git;
mod git_dialogs;
mod git_log;
mod git_menus;
mod git_state;
mod github;
mod graphql_schemas;
mod grouped_rows;
mod image_backdrop;
mod image_file;
mod image_view;
mod keymap;
mod languages;
mod library_files;
mod line_anchor;
mod line_edit;
mod line_hunks;
mod local_history;
mod localization;
mod lost_focus;
mod lsp;
mod markdown_preview;
mod message_transport;
mod name_dialog;
mod notifications;
mod open_source_licenses;
mod path_location;
mod place_picker;
mod problems;
mod project_states;
mod quick_search;
mod rebase_dialog;
mod recent_projects;
mod rewrite;
mod run_configurations;
mod run_tabs;
mod search_frame;
mod selected_row;
mod settings;
mod shutdown;
mod status_bar;
mod svg_file;
mod svg_preview;
mod tabs;
mod terminal;
mod terminal_tabs;
mod test_runs;
#[cfg(test)]
mod test_wait;
mod text_search;
mod todos;
mod trust;
mod unopenable;
mod unsaved_dialog;
mod usages;
mod vim;
mod welcome;
mod window_closing;
mod window_state;
mod windows;
mod workbench;

use std::path::PathBuf;
use std::process::ExitCode;

use futures::channel::mpsc;
use gpui_kit::{App, QuitMode};

use terminal::Program;

fn main() -> ExitCode {
    // 引数でディレクトリやファイルを渡されたら、ウェルカム画面を出さずにそれを開く。
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let application = gpui_kit::application()
        // gpui-kit のコンポーネントが描くアイコンは、この Assets がないと空白になる。
        .with_assets(assets::Assets)
        // 終えるのはウェルカム画面を閉じたときと、終了を選んだときだけ（`windows` が決める）。
        .with_quit_mode(QuitMode::Explicit);
    // Finder や `taso` コマンドから渡されたもの。起動が終わる前にも届くので、ためておく。
    let (sender, opened_urls) = mpsc::unbounded();
    application.on_open_urls(move |urls| {
        sender.unbounded_send(urls).ok();
    });
    application.run(move |cx: &mut App| {
        app::init(app_data::default_dir(), Program::login_shell(), cx);
        windows::launch(paths, opened_urls, cx);
        cx.activate(true);
    });
    ExitCode::SUCCESS
}

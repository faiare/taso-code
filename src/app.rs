//! アプリの初期化。`main` と、アプリ全体を通すテストが同じ手順を使う。

use std::path::PathBuf;

use gpui_kit::App;

use crate::exclusions::ExclusionStore;
use crate::recent_projects::RecentProjectsStore;
use crate::run_configurations::RunConfigurationStore;
use crate::settings::Settings;
use crate::terminal::{self, Program};
use crate::trust::TrustStore;
use crate::window_state::{FileWindowStateStore, WindowStateStore};
use crate::workbench::{PaneStateStore, SessionStore};
use crate::{
    app_data, appearance, editor_tabs, file_tree, file_watcher, git_log, languages, run_tabs,
    shutdown, terminal_tabs, windows,
};

/// ウィンドウを開く前に、部品・キーの割り当て・保存した状態を用意する。
///
/// 覚えておくものは `data_dir` に置き（`None` なら保存しない）、ターミナルでは `shell` を動かす。
pub fn init(data_dir: Option<PathBuf>, shell: Program, cx: &mut App) {
    gpui_kit::init(cx);
    // 部品の文言も、アプリの画面に合わせて日本語で出す。
    gpui_kit::component::set_locale("ja");
    app_data::init(data_dir, cx);
    shutdown::init(cx);
    Settings::init(cx);
    appearance::init(cx);
    languages::grammars::init();
    file_watcher::init(cx);
    file_tree::init(cx);
    editor_tabs::init(cx);
    terminal::init(cx);
    terminal_tabs::init(cx);
    run_tabs::init(cx);
    git_log::init(cx);
    RecentProjectsStore::init(cx);
    TrustStore::init(cx);
    WindowStateStore::init(cx);
    FileWindowStateStore::init(cx);
    PaneStateStore::init(cx);
    SessionStore::init(cx);
    ExclusionStore::init(cx);
    RunConfigurationStore::init(cx);
    windows::init(shell, cx);
}

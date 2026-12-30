//! アプリの初期化。`main` と、アプリ全体を通すテストが同じ手順を使う。

use std::path::PathBuf;

use gpui_kit::App;

use crate::bookmarks::BookmarkStore;
use crate::commit_panel::CommitPanelStore;
use crate::debugger::BreakpointStore;
use crate::editor_tabs::RecentFilesStore;
use crate::exclusions::ExclusionStore;
use crate::file_tree::SplitDirsStore;
use crate::file_types::FileTypeStore;
use crate::github::GithubStore;
use crate::recent_projects::RecentProjectsStore;
use crate::run_configurations::RunConfigurationStore;
use crate::settings::Settings;
use crate::terminal::Program;
use crate::test_runs::places::TestPlaceStore;
use crate::trust::TrustStore;
use crate::window_state::{FileWindowStateStore, WindowStateStore};
use crate::workbench::{PaneStateStore, SessionStore};
use crate::{
    app_data, appearance, dependencies, file_watcher, github, keymap, languages, localization,
    open_source_licenses, shutdown, windows,
};

/// ウィンドウを開く前に、部品・キーの割り当て・保存した状態を用意する。
///
/// 覚えておくものは `data_dir` に置き（`None` なら保存しない）、ターミナルでは `shell` を動かす。
pub fn init(data_dir: Option<PathBuf>, shell: Program, cx: &mut App) {
    gpui_kit::init(cx);
    localization::init();
    app_data::init(data_dir, cx);
    shutdown::init(cx);
    Settings::init(cx);
    localization::follow_settings(cx);
    keymap::init(cx);
    appearance::init(cx);
    languages::grammars::init();
    file_watcher::init(cx);
    dependencies::registry::init(dependencies::registry::curl(), cx);
    github::client::init(github::client::gh(), cx);
    RecentProjectsStore::init(cx);
    TrustStore::init(cx);
    WindowStateStore::init(cx);
    FileWindowStateStore::init(cx);
    PaneStateStore::init(cx);
    SessionStore::init(cx);
    ExclusionStore::init(cx);
    SplitDirsStore::init(cx);
    FileTypeStore::init(cx);
    RecentFilesStore::init(cx);
    RunConfigurationStore::init(cx);
    BreakpointStore::init(cx);
    BookmarkStore::init(cx);
    TestPlaceStore::init(cx);
    CommitPanelStore::init(cx);
    GithubStore::init(cx);
    open_source_licenses::init(std::env::current_exe().ok().as_deref(), cx);
    windows::init(shell, cx);
}

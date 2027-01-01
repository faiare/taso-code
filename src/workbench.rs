//! `JetBrains` 系 IDE に倣った画面の骨組み。
//!
//! 上にプロジェクトの名前と Git のブランチを出すタイトルバーを置き、その下で、
//! 左右の縦長のアイコンストリップに挟まれて、左・中央（エディタ）・右の 3 ペインと、
//! その下に下パネルを置く。左右のペインと下パネルにはツールウィンドウを 1 つずつ開ける。
//! ストリップのアイコンはクリックで開閉し、ドラッグで別の辺へ移せる。
//! 左ストリップの上半分が左ペイン、下半分が下パネル、右ストリップが右ペインに対応する。
//! ウィンドウの下端にはステータスバーを出す。

pub mod bookmarks;
mod calls;
mod code_actions;
mod debugging;
mod dock_sizes;
mod double_shift;
mod find_in_files;
mod formatting;
pub mod git_actions;
mod git_popup;
mod github;
mod indexes;
mod layout;
pub mod local_history;
pub mod ongoing;
pub mod rebase;
mod refactoring;
mod running;
mod saved_panes;
mod search;
mod session;
mod strip;
mod testing;
pub mod todos;
mod tool_window;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, TitleBar,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Axis, Context, Div, DragMoveEvent, Empty, Entity,
    EventEmitter, FocusHandle, Focusable as _, InteractiveElement as _, IntoElement,
    ModifiersChangedEvent, MouseButton, NavigationDirection, ParentElement as _, Pixels, Render,
    SharedString, StyleRefinement, Styled as _, Subscription, Task, Window, actions, div,
    prelude::FluentBuilder as _, px,
};

use std::path::{Path, PathBuf};

use crate::call_hierarchy::CallHierarchy;
use crate::commit_panel::{self, CommitPanel};
use crate::dependencies::DependencyVersions;
use crate::download_dialog;
use crate::editor_tabs::{
    self, CloseTab, EditorTabs, EditorTabsEvent, FindUsages, GoBack, GoForward, GoToLine, NextTab,
    PreviousTab, Tenure,
};
use crate::exclusions::Exclusions;
use crate::external_files::{ExternalFiles, ExternalFilesEvent};
use crate::file_ops::display_name;
use crate::file_tree::{FileTree, FileTreeEvent};
use crate::file_watcher::{FileChanges, FileWatcher};
use crate::git::{Head, HistoryTarget, Repository, UnmergedBranch};
use crate::git_dialogs;
use crate::git_log::change_list::ChangeListEvent;
use crate::git_log::{GitLog, GitLogEvent, LogPaneSizes};
use crate::git_menus;
use crate::git_state::GitState;
use crate::graphql_schemas::GraphqlSchemas;
use crate::library_files::SERVERS_DIR;
use crate::localization::tr;
use crate::lost_focus;
use crate::lsp::{self, LanguageServers, LanguageServersEvent};
use crate::notifications::{Notice, Notifications};
use crate::path_location::PathLocation;
use crate::problems::{self, OpenProblem, Problems};
use crate::quick_search::Scope;
use crate::run_tabs::RunTabs;
use crate::status_bar::{StatusBar, StatusBarEvent};
use crate::terminal::Program;
use crate::terminal_tabs::{TerminalTabs, TerminalTabsEvent};
use crate::test_runs::runs::TestRuns;
use crate::text_search::{self, TextSearch};
use crate::todos as todo_list;
use crate::trust::TrustStore;
use crate::unsaved_dialog;
use crate::usages::{self, OpenUsage, Usages};
use crate::window_closing;
use crate::windows::{
    self, CloseProject, CloseWindow, RevokeTrust, SearchEverywhere, SelectOpenFile, ToggleGit,
    ToggleProject, ToggleTerminal,
};
use bookmarks::BookmarkList;
use debugging::Debugging;
use dock_sizes::DockSizes;
use double_shift::DoubleShift;
use git_popup::GitPopup;
use github::GithubTools;
use layout::{DockSide, ToolWindowLayout};
use local_history::Recording;
pub use saved_panes::PaneStateStore;
use saved_panes::SavedPanes;
use search::OpenSearch;
use session::CurrentSession;
pub use session::SessionStore;
use strip::ToolStrip;
use testing::Testing;
use todos::TodoList;
use tool_window::ToolWindow;

actions!(
    workbench,
    [
        /// コミットのツールウィンドウを開き、メッセージの欄にフォーカスを移す。
        OpenCommitPanel,
        /// 変更をスタッシュするダイアログを開く。
        StashChanges,
        /// コミットのツールウィンドウで、スタッシュの一覧を開く。
        ShowStashes
    ]
);

/// プロジェクトのウィンドウのキーの文脈。
pub const CONTEXT: &str = "Workbench";

pub struct Workbench {
    focus_handle: FocusHandle,
    root: PathBuf,
    name: SharedString,
    /// 信頼したプロジェクトか。信頼するまでは制限モードで、Git と言語サーバーを使わない。
    trusted: bool,
    layout: ToolWindowLayout,
    /// 左と右の、アイコンの列。
    strips: [Entity<ToolStrip>; 2],
    /// 辺ごとの、ツールウィンドウの枠のフォーカス（添字は `DockSide::index`）。中身のどこにフォーカスがあっても
    /// 含み、中身がフォーカスを受けない所をクリックしたときは、枠が受ける。
    dock_focus: [FocusHandle; 3],
    sizes: DockSizes,
    /// Git のツールウィンドウの中のペインの幅。
    log_panes: LogPaneSizes,
    /// 最後に覚えた（開いたときは復元した）ペインの状態。変わったときだけ覚え直す。
    saved_panes: SavedPanes,
    session: CurrentSession,
    file_tree: Entity<FileTree>,
    editor: Entity<EditorTabs>,
    exclusions: Entity<Exclusions>,
    terminal: Entity<TerminalTabs>,
    run: Entity<RunTabs>,
    _run_events: [Subscription; 3],
    debugging: Debugging,
    testing: Testing,
    status_bar: Entity<StatusBar>,
    notifications: Entity<Notifications>,
    problems: Entity<Problems>,
    usages: Entity<Usages>,
    calls: calls::Calls,
    external_files: Entity<ExternalFiles>,
    graphql_schemas: Entity<GraphqlSchemas>,
    text_search: Entity<TextSearch>,
    todos: TodoList,
    bookmarks: BookmarkList,
    /// データを保存しないなら `None`。
    recording: Option<Recording>,
    dependencies: Entity<DependencyVersions>,
    git: GitIntegration,
    /// 信頼したプロジェクトでだけ持つ。
    language_servers: Option<LanguageIntegration>,
    /// 開いているどこでも検索か、最近のファイル。
    search: Option<OpenSearch>,
    /// 開いている Git の操作のポップアップか、ブランチ・作業ツリーのメニュー。
    git_popup: Option<GitPopup>,
    double_shift: DoubleShift,
    /// 残っている索引を調べて、消してよいかを確かめるまでの処理。
    index_search: Option<Task<()>>,
    /// 名前を変えられるかを尋ねて、新しい名前のダイアログを開くまでの処理。
    rename_check: Option<Task<()>>,
    /// プロジェクトのディレクトリの見張り。
    _watcher: Entity<FileWatcher>,
    _subscriptions: [Subscription; 16],
}

struct LanguageIntegration {
    servers: Entity<LanguageServers>,
    _subscriptions: [Subscription; 2],
}

/// プロジェクトが Git のリポジトリかどうかと、そうなら Git の状態とツールウィンドウ。
#[expect(clippy::large_enum_variant, reason = "ウィンドウに 1 つしか作らない")]
enum GitIntegration {
    /// 制限モード。Git はリポジトリの設定（`.git/config`）に従ってコマンドを実行できるので、
    /// 信頼するまで呼ばない。
    Restricted,
    /// リポジトリかどうかを確かめている。
    Discovering,
    None,
    Repository {
        state: Entity<GitState>,
        log: Entity<GitLog>,
        /// コミットのツールウィンドウ。初めて開いたときに作る。
        commit: Option<(Entity<CommitPanel>, Subscription)>,
        github: GithubTools,
        /// `.git` がプロジェクトの外にあるときの見張り。
        _outside_watcher: Option<(Entity<FileWatcher>, Subscription)>,
        _subscriptions: [Subscription; 4],
    },
}

impl Workbench {
    /// `root` をプロジェクトのディレクトリとして開く。ターミナルでは `shell` を動かす。
    #[expect(clippy::too_many_lines, reason = "部品を作って並べるだけ")]
    pub fn new(root: PathBuf, shell: Program, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // ウィンドウのアクション（閉じるなど）は、フォーカスがこのビューの中にあるときに届く。
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let trusted = TrustStore::is_trusted(&root, cx);
        let panes = Self::initial_panes(&root, trusted, window, cx);
        Self::restore_terminal(&panes.layout, window, cx);
        // 開閉・移動・リサイズはどれも描き直しを頼むので、ここでまとめて覚える。
        let remember_panes = cx.observe_self(Self::remember_panes);
        Self::start_by_trust(&root, trusted, window, cx);
        let activation = Self::refresh_on_activation(window, cx);
        // ファイルの名前を見るだけなので、制限モードでも使う。
        let exclusions = cx.new(|cx| Exclusions::new(root.clone(), cx));
        let file_tree = Self::new_file_tree(&root, &exclusions, cx);
        let editor = Self::new_editor(&root, cx);
        let dependencies = Self::show_dependency_versions(&editor, trusted, cx);
        let open_file = cx.subscribe_in(&file_tree, window, Self::file_tree_event);
        let editor_events = cx.subscribe_in(&editor, window, Self::editor_event);
        // 見張るだけならプロジェクトの中身を実行しないので、制限モードでも使う。
        let watcher = cx.new(|cx| FileWatcher::new(root.clone(), cx));
        let file_changes = cx.subscribe_in(&watcher, window, Self::files_changed);
        // ターミナルは、制限モードでも使える（利用者自身のシェルを動かすだけなので）。
        let terminal = cx.new(|cx| TerminalTabs::new(shell.clone(), root.clone(), cx));
        let terminal_events = cx.subscribe_in(&terminal, window, Self::terminal_event);
        let tests = TestRuns::new(shell.clone(), root.clone(), trusted, exclusions.clone());
        let (run, run_events) = Self::new_run_tabs(shell, root.clone(), trusted, window, cx);
        let status_bar = cx.new(|cx| StatusBar::new(&editor, cx));
        let status_bar_events = cx.subscribe_in(
            &status_bar,
            window,
            |this, _, event: &StatusBarEvent, window, cx| match event {
                StatusBarEvent::ShowInTree(path) => this.show_in_tree(path.clone(), window, cx),
            },
        );
        let notifications = cx.new(|_| Notifications::default());
        // 見出しの「すべて消去」を描き直す。
        let notifications_changed = cx.observe(&notifications, |_, _, cx| cx.notify());
        let problems = cx.new(|cx| Problems::new(root.clone(), &editor, cx));
        let open_problem = cx.subscribe_in(&problems, window, Self::open_problem);
        let usages = cx.new(|_| Usages::new(root.clone(), editor.clone()));
        let open_usage = cx.subscribe_in(&usages, window, Self::open_usage);
        let (external_files, graphql_schemas, external_files_events) =
            Self::new_external_files(&root, &editor, trusted, window, cx);
        let text_search = Self::new_text_search(&root, trusted, &editor, &exclusions, window, cx);
        let text_search_events = Self::watch_text_search(&text_search, window, cx);
        let notices = Subscription::join(
            Self::show_notices(&file_tree, window, cx),
            Self::show_notices(&editor, window, cx),
        );
        let terminal_notices = Self::show_notices(&terminal, window, cx);
        let session = CurrentSession::new(&editor, &file_tree, cx);
        window_closing::save_before_closing(&editor, window, cx);
        let lost_focus = lost_focus::return_to_editor(&editor, &focus_handle, window, cx);
        windows::uncover_dialogs(&focus_handle, window, cx);
        Self {
            debugging: Self::new_debugging(&root, trusted, &editor, window, cx),
            testing: Self::new_testing(tests, &editor, window, cx),
            todos: Self::new_todo_list(&root, &editor, &exclusions, window, cx),
            bookmarks: Self::new_bookmark_list(&root, &editor, window, cx),
            recording: Self::record_history(&root, &editor, &file_tree, &exclusions, cx),
            focus_handle,
            calls: Self::new_calls(root.clone(), window, cx),
            name: display_name(&root).into(),
            root,
            trusted,
            layout: panes.layout.clone(),
            strips: ToolStrip::both(&panes.layout, cx),
            dock_focus: DockSide::ALL.map(|_| cx.focus_handle()),
            sizes: panes.sizes.clone(),
            log_panes: panes.log_panes,
            saved_panes: panes,
            session,
            file_tree,
            editor,
            exclusions,
            terminal,
            run,
            _run_events: run_events,
            status_bar,
            notifications,
            problems,
            usages,
            external_files,
            graphql_schemas,
            text_search,
            dependencies,
            git: if trusted {
                GitIntegration::Discovering
            } else {
                GitIntegration::Restricted
            },
            language_servers: None,
            search: None,
            git_popup: None,
            double_shift: DoubleShift::default(),
            index_search: None,
            rename_check: None,
            _watcher: watcher,
            _subscriptions: [
                activation,
                open_file,
                editor_events,
                terminal_events,
                file_changes,
                remember_panes,
                notifications_changed,
                notices,
                terminal_notices,
                external_files_events,
                Self::watch_keystrokes(cx),
                open_problem,
                open_usage,
                text_search_events,
                status_bar_events,
                lost_focus,
            ],
        }
    }

    /// 信頼したプロジェクトなら Git と言語サーバーを使い始め、そうでなければ信頼するかを確かめる。
    fn start_by_trust(root: &Path, trusted: bool, window: &mut Window, cx: &mut Context<Self>) {
        if trusted {
            Self::discover_git(root.to_path_buf(), window, cx);
            cx.defer_in(window, Self::start_language_servers);
        } else {
            // ダイアログは、ウィンドウのルート（gpui-component）ができてから開く。
            cx.defer_in(window, |this, window, cx| {
                this.switch_session(None, window, cx);
                Self::ask_trust(window, cx);
            });
        }
    }

    /// 外部ファイルと、そこに置くスキーマの取得。GraphQL の設定を開くと、エディタの上に案内を出す。
    fn new_external_files(
        root: &Path,
        editor: &Entity<EditorTabs>,
        trusted: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Entity<ExternalFiles>, Entity<GraphqlSchemas>, Subscription) {
        let files = cx.new(|cx| ExternalFiles::new(root, cx));
        let schemas = cx.new(|cx| GraphqlSchemas::new(files.clone(), trusted, cx));
        editor.update(cx, |editor, cx| editor.show_schemas(schemas.clone(), cx));
        let notices = Subscription::join(
            Self::show_notices(&files, window, cx),
            Self::show_notices(&schemas, window, cx),
        );
        let events = cx.subscribe_in(&files, window, Self::external_files_event);
        (files, schemas, Subscription::join(events, notices))
    }

    /// 検索のツールウィンドウ。制限モードでは、信頼するまで検索しない。
    fn new_text_search(
        root: &Path,
        trusted: bool,
        editor: &Entity<EditorTabs>,
        exclusions: &Entity<Exclusions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextSearch> {
        let (root, editor, exclusions) = (root.to_path_buf(), editor.clone(), exclusions.clone());
        cx.new(|cx| TextSearch::new(root, trusted, editor, exclusions, window, cx))
    }

    fn new_file_tree(
        root: &Path,
        exclusions: &Entity<Exclusions>,
        cx: &mut Context<Self>,
    ) -> Entity<FileTree> {
        cx.new(|cx| {
            let mut tree = FileTree::new(root.to_path_buf(), cx);
            tree.set_exclusions(exclusions.clone(), cx);
            tree
        })
    }

    /// 依存を書くファイルの、行の右に出す版。入っている版を読むだけなら、制限モードでもできる。
    fn show_dependency_versions(
        editor: &Entity<EditorTabs>,
        trusted: bool,
        cx: &mut Context<Self>,
    ) -> Entity<DependencyVersions> {
        let dependencies = cx.new(|cx| DependencyVersions::new(trusted, cx));
        editor.update(cx, |editor, cx| {
            editor.show_versions(dependencies.clone(), cx);
        });
        dependencies
    }

    /// ほかのアプリ（ターミナルなど）で Git を操作したり、コンテナを起動したりして戻ってきたら、
    /// 読み直す。
    fn refresh_on_activation(window: &mut Window, cx: &mut Context<Self>) -> Subscription {
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                return;
            }
            if let GitIntegration::Repository { state, .. } = &this.git {
                state.update(cx, GitState::refresh);
            }
            if let Some(language) = &this.language_servers {
                language
                    .servers
                    .update(cx, LanguageServers::retry_laravel_app);
            }
        })
    }

    /// 割り当てのあるキーも含めて、Shift の間に押したキーを知る。GPUI は、Shift だけを押して
    /// 離したときも `shift` のキーとして知らせるので、それは数えない。
    fn watch_keystrokes(cx: &mut Context<Self>) -> Subscription {
        cx.observe_keystrokes(|this, event, _, _| {
            if event.keystroke.key != "shift" {
                this.double_shift.interrupt();
            }
        })
    }

    /// `source` が発行した知らせを、トーストと通知のツールウィンドウに出す。
    fn show_notices<T: EventEmitter<Notice>>(
        source: &Entity<T>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.subscribe_in(source, window, |this, _, notice: &Notice, window, cx| {
            this.show_notice(notice.clone(), window, cx);
        })
    }

    /// 知らせを、トーストと通知のツールウィンドウに出す。
    pub fn show_notice(&self, notice: Notice, window: &mut Window, cx: &mut Context<Self>) {
        self.notifications.update(cx, |notifications, cx| {
            notifications.push(notice, window, cx);
        });
    }

    /// 開いていたターミナルを起動する。
    fn restore_terminal(layout: &ToolWindowLayout, window: &Window, cx: &mut Context<Self>) {
        if !layout.is_open(ToolWindow::Terminal) {
            return;
        }
        // 通知を出せるよう、ウィンドウのルートができてから起動する。
        cx.defer_in(window, |this, window, cx| {
            this.terminal
                .update(cx, |terminal, cx| terminal.focus_terminal(window, cx));
            // 開いただけなので、フォーカスはウィンドウに残す。
            this.focus_handle.focus(window, cx);
        });
    }

    /// 開いたときのペインの状態。覚えていなければ既定。
    fn initial_panes(root: &Path, trusted: bool, window: &Window, cx: &App) -> SavedPanes {
        let Some(mut panes) = PaneStateStore::get(root, cx).cloned() else {
            let mut layout = ToolWindowLayout::new(ToolWindow::DEFAULT_PLACEMENT);
            layout.toggle(ToolWindow::Project);
            layout.toggle(ToolWindow::Git);
            return SavedPanes {
                layout,
                sizes: DockSizes::new(window.rem_size()),
                log_panes: LogPaneSizes::default(),
            };
        };
        // シェルはプロンプトの表示などでプロジェクトの `git` を動かすことがある。制限モードでは、
        // 利用者が開くまで起動しない。
        if !trusted && panes.layout.is_open(ToolWindow::Terminal) {
            panes.layout.toggle(ToolWindow::Terminal);
        }
        panes
    }

    /// ペインの状態が変わっていれば、プロジェクトの状態として覚える。
    fn remember_panes(&mut self, cx: &mut Context<Self>) {
        if self.layout == self.saved_panes.layout
            && self.sizes == self.saved_panes.sizes
            && self.log_panes == self.saved_panes.log_panes
        {
            return;
        }
        self.saved_panes = SavedPanes {
            layout: self.layout.clone(),
            sizes: self.sizes.clone(),
            log_panes: self.log_panes,
        };
        PaneStateStore::record(self.root.clone(), self.saved_panes.clone(), cx);
    }

    fn editor_event(
        &mut self,
        _: &Entity<EditorTabs>,
        event: &EditorTabsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let EditorTabsEvent::ShowPath(location) = event {
            self.show_path(location, window, cx);
            return;
        }
        if let EditorTabsEvent::Reformat { editor, range } = event {
            // 頼んだ後に、ほかのタブが前面に出ていれば、整形しない。
            if self.editor.read(cx).active_editor() == Some(editor) {
                self.reformat(std::slice::from_ref(range), window, cx);
            }
            return;
        }
        // 保存すると、コミットしていない変更が変わる。
        if let (EditorTabsEvent::Saved(_), GitIntegration::Repository { state, .. }) =
            (event, &self.git)
        {
            state.update(cx, GitState::refresh);
        }
        if let EditorTabsEvent::Saved(editor) = event
            && let Some(path) = self.editor.read(cx).path_of(editor).map(Path::to_path_buf)
        {
            self.debugging
                .debugger
                .update(cx, |debugger, cx| debugger.file_saved(&path, cx));
        }
        self.graphql_schemas.update(cx, |schemas, cx| match event {
            EditorTabsEvent::Opened { path, editor } => {
                schemas.open_document(path, editor.clone(), cx);
            }
            EditorTabsEvent::Closed(editor) => schemas.close_document(editor, cx),
            EditorTabsEvent::Renamed { path, editor } => {
                schemas.close_document(editor, cx);
                schemas.open_document(path, editor.clone(), cx);
            }
            EditorTabsEvent::Saved(_)
            | EditorTabsEvent::TypeChanged { .. }
            | EditorTabsEvent::ShowPath(_)
            | EditorTabsEvent::Reformat { .. } => {}
        });
        self.dependencies.update(cx, |versions, cx| match event {
            EditorTabsEvent::Opened { path, editor } => {
                versions.open_document(path.clone(), editor.clone(), cx);
            }
            EditorTabsEvent::Closed(editor) => versions.close_document(editor, cx),
            EditorTabsEvent::Renamed { path, editor } => {
                versions.close_document(editor, cx);
                versions.open_document(path.clone(), editor.clone(), cx);
            }
            EditorTabsEvent::Saved(_)
            | EditorTabsEvent::TypeChanged { .. }
            | EditorTabsEvent::ShowPath(_)
            | EditorTabsEvent::Reformat { .. } => {}
        });
        let Some(language) = &self.language_servers else {
            return;
        };
        language.servers.update(cx, |servers, cx| match event {
            EditorTabsEvent::Opened { path, editor } => {
                servers.open_document(path.clone(), editor.clone(), cx);
            }
            EditorTabsEvent::Saved(editor) => servers.saved(editor, cx),
            EditorTabsEvent::Closed(editor) => servers.close_document(editor, cx),
            EditorTabsEvent::Renamed { path, editor }
            | EditorTabsEvent::TypeChanged { path, editor } => {
                servers.rename_document(path.clone(), editor, cx);
            }
            EditorTabsEvent::ShowPath(_) | EditorTabsEvent::Reformat { .. } => {}
        });
    }

    fn file_tree_event(
        &mut self,
        _: &Entity<FileTree>,
        event: &FileTreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(language) = &self.language_servers {
            let servers = language.servers.read(cx);
            match event {
                FileTreeEvent::Renamed { from, to } => servers.files_operated([from, to]),
                FileTreeEvent::Removed(path) => servers.files_operated([path]),
                // 書き換えたものは、下の `apply_file_changes` が知らせる。
                _ => {}
            }
        }
        match event {
            FileTreeEvent::Open { path, focus } => self.editor.update(cx, |editor, cx| {
                if *focus {
                    editor.open(path.clone(), window, cx);
                } else {
                    editor.show(path.clone(), window, cx);
                }
            }),
            FileTreeEvent::Renamed { from, to } => {
                self.editor
                    .update(cx, |editor, cx| editor.path_renamed(from, to, cx));
                self.exclusions
                    .update(cx, |exclusions, cx| exclusions.renamed(from, to, cx));
            }
            FileTreeEvent::Removed(path) => self
                .editor
                .update(cx, |editor, cx| editor.path_removed(path, window, cx)),
            FileTreeEvent::Move(operations) => {
                self.move_with_references(operations.clone(), window, cx);
            }
            FileTreeEvent::Rewritten(paths) => {
                self.apply_file_changes(&FileChanges::of(paths.iter().cloned()), window, cx);
            }
            FileTreeEvent::OpenTerminal(dir) => {
                if !self.layout.is_open(ToolWindow::Terminal) {
                    self.layout.toggle(ToolWindow::Terminal);
                }
                self.terminal
                    .update(cx, |terminal, cx| terminal.new_tab(dir, window, cx));
                cx.notify();
            }
            FileTreeEvent::FindIn(dir) => self.find_in_directory(dir, window, cx),
            FileTreeEvent::ShowHistory(target) => self.show_history(target.clone(), window, cx),
            FileTreeEvent::Compare(comparison) => {
                if let GitIntegration::Repository { state, .. } = &self.git {
                    self.editor.update(cx, |editor, cx| {
                        editor.open_diff(comparison.clone(), state, window, cx);
                    });
                }
            }
        }
    }

    /// `target` の履歴を、Git のツールウィンドウに出す。
    fn show_history(&mut self, target: HistoryTarget, window: &mut Window, cx: &mut Context<Self>) {
        if let GitIntegration::Repository { log, .. } = &self.git {
            log.update(cx, |log, cx| log.show_history(target, cx));
            log.focus_handle(cx).focus(window, cx);
            if !self.layout.is_open(ToolWindow::Git) {
                self.layout.toggle(ToolWindow::Git);
            }
            cx.notify();
        }
    }

    /// 前面のタブのファイルを、ファイルツリーで選んで見せる。
    fn select_open_file(
        &mut self,
        _: &SelectOpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.editor.read(cx).active_path().map(PathBuf::from) else {
            return;
        };
        self.show_in_tree(path, window, cx);
    }

    /// パスを、プロジェクトの中ならファイルツリーで、外なら OS のファイルマネージャーで見せる。
    fn show_path(&mut self, location: &PathLocation, window: &mut Window, cx: &mut Context<Self>) {
        match location {
            PathLocation::InTree(path) => self.show_in_tree(path.clone(), window, cx),
            PathLocation::Outside(path) => cx.reveal_path(path),
        }
    }

    fn show_in_tree(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !self.layout.is_open(ToolWindow::Project) {
            self.layout.toggle(ToolWindow::Project);
        }
        self.file_tree.update(cx, |tree, cx| tree.reveal(path, cx));
        self.file_tree.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// ツールウィンドウの見出しの右に並べるボタン。
    fn render_tool_actions(&self, tool: ToolWindow, cx: &Context<Self>) -> Option<AnyElement> {
        if let (ToolWindow::Git, GitIntegration::Repository { state, .. }) = (tool, &self.git) {
            return Some(git_menus::sync_buttons(state, cx).into_any_element());
        }
        if tool == ToolWindow::Notifications {
            return Some(
                Button::new("clear-notifications")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Trash)
                    .tooltip(tr!("すべて消去", "Clear all", "모두 지우기"))
                    .disabled(self.notifications.read(cx).is_empty())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.notifications.update(cx, Notifications::clear);
                    }))
                    .into_any_element(),
            );
        }
        if tool == ToolWindow::ExternalFiles {
            return Some(
                Button::new("add-external-files")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip(tr!("ファイルを追加…", "Add files…", "파일 추가…"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.external_files
                            .update(cx, |_, cx| ExternalFiles::choose(window, cx));
                    }))
                    .into_any_element(),
            );
        }
        if tool == ToolWindow::Todo && self.trusted {
            return Some(Self::render_todo_actions(cx).into_any_element());
        }
        if tool != ToolWindow::Project {
            return None;
        }
        let no_file = self.editor.read(cx).active_path().is_none();
        Some(
            h_flex()
                .gap_1()
                .child(
                    Button::new("select-open-file")
                        .ghost()
                        .xsmall()
                        .icon(IconName::LocateFixed)
                        .tooltip(tr!(
                            "開いているファイルをツリーで表示",
                            "Select open file in tree",
                            "열린 파일을 트리에서 표시"
                        ))
                        .disabled(no_file)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.select_open_file(&SelectOpenFile, window, cx);
                        })),
                )
                .child(
                    Button::new("collapse-all")
                        .ghost()
                        .xsmall()
                        .icon(IconName::ChevronsDownUp)
                        .tooltip(tr!("すべて折りたたむ", "Collapse all", "모두 접기"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.file_tree.update(cx, FileTree::collapse_all);
                        })),
                )
                .into_any_element(),
        )
    }

    fn files_changed(
        &mut self,
        _: &Entity<FileWatcher>,
        changes: &FileChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_file_changes(changes, window, cx);
    }

    /// ディスクのファイルが変わったことを、それぞれに伝える。
    fn apply_file_changes(
        &mut self,
        changes: &FileChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.file_tree
            .update(cx, |tree, cx| tree.files_changed(changes, cx));
        self.exclusions
            .update(cx, |exclusions, cx| exclusions.files_changed(changes, cx));
        self.editor
            .update(cx, |editor, cx| editor.files_changed(changes, window, cx));
        self.dependencies
            .update(cx, |versions, cx| versions.files_changed(changes, cx));
        if let GitIntegration::Repository { state, .. } = &self.git {
            state.update(cx, |state, cx| state.files_changed(changes, cx));
        }
        if let Some(language) = &self.language_servers {
            language
                .servers
                .update(cx, |servers, cx| servers.files_changed(changes, cx));
        }
    }

    /// 信頼するかを確かめる。
    fn ask_trust(window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(tr!(
                    "このプロジェクトを信頼しますか？",
                    "Trust this project?",
                    "이 프로젝트를 신뢰하시겠습니까?"
                ))
                .description(tr!(
                    "信頼すると、Git・言語サーバー・実行の構成がこのプロジェクトの設定やコードに従って\
                     プログラムを実行することがあります（Git のフックや設定、ビルドスクリプトなど）。\
                     作成者を信頼できなければ、制限モードで開いてください。\
                     制限モードでは、ファイルの閲覧と編集だけができます。",
                    "If you trust it, Git, language servers, and run configurations may run \
                     programs based on the project's settings and code (such as Git hooks, Git config, \
                     and build scripts). If you don't trust the author, open it in restricted mode, \
                     where you can only view and edit files.",
                    "신뢰하면 Git, 언어 서버, 실행 구성이 이 프로젝트의 설정과 코드에 따라 \
                     프로그램을 실행할 수 있습니다(Git 훅과 설정, 빌드 스크립트 등). \
                     작성자를 신뢰할 수 없다면 제한 모드로 여세요. \
                     제한 모드에서는 파일 보기와 편집만 할 수 있습니다."
                ))
                .confirm()
                .ok_text(tr!("信頼する", "Trust", "신뢰"))
                .cancel_text(tr!(
                    "制限モードで開く",
                    "Open in restricted mode",
                    "제한 모드로 열기"
                ))
                .on_ok(move |_, window, cx| {
                    this.update(cx, |this, cx| this.trust(window, cx)).ok();
                    true
                })
        });
    }

    fn trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trusted {
            return;
        }
        TrustStore::trust(self.root.clone(), cx);
        self.trusted = true;
        self.dependencies
            .update(cx, |versions, cx| versions.set_trusted(true, cx));
        self.graphql_schemas
            .update(cx, |schemas, cx| schemas.set_trusted(true, cx));
        self.git = GitIntegration::Discovering;
        Self::discover_git(self.root.clone(), window, cx);
        self.start_language_servers(window, cx);
        self.text_search
            .update(cx, |search, cx| search.set_trusted(true, cx));
        self.run
            .update(cx, |run, cx| run.set_trusted(true, window, cx));
        self.debugging
            .debugger
            .update(cx, |debugger, cx| debugger.set_trusted(true, cx));
        self.testing
            .runs
            .update(cx, |runs, cx| runs.set_trusted(true, cx));
        cx.notify();
    }

    /// 言語サーバーを使い始め、開いているファイルを見せる。サーバーは、その言語のファイルを
    /// 開いたときに起動する。
    fn start_language_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.trusted || self.language_servers.is_some() {
            return;
        }
        let servers_dir = crate::app_data::file(SERVERS_DIR, cx);
        let servers = cx.new(|_| LanguageServers::new(self.root.clone(), servers_dir));
        let events = cx.subscribe_in(
            &servers,
            window,
            |this, servers, event: &LanguageServersEvent, window, cx| match event {
                LanguageServersEvent::OfferDownload(offer) => {
                    download_dialog::open(servers.downgrade(), offer, window, cx);
                }
                LanguageServersEvent::OpenLocation {
                    path,
                    position,
                    encoding,
                } => {
                    this.editor.update(cx, EditorTabs::keep_active);
                    this.jump_to(path, *position, *encoding, Tenure::Tentative, window, cx);
                }
                LanguageServersEvent::MovedWithin { editor, from } => {
                    this.editor
                        .update(cx, |tabs, cx| tabs.jumped_within(editor, *from, cx));
                }
                // エディタが受ける。
                LanguageServersEvent::AnswersOutdated => {}
                LanguageServersEvent::ApplyAction(action) => {
                    this.apply_code_action(action.clone(), window, cx);
                }
            },
        );
        let notices = Self::show_notices(&servers, window, cx);
        let open: Vec<_> = self
            .editor
            .read(cx)
            .editors()
            .map(|(path, editor)| (path.to_path_buf(), editor.clone()))
            .collect();
        let schemas = self.external_files.read(cx).schemas();
        servers.update(cx, |servers, cx| {
            servers.set_dependencies(self.dependencies.clone(), cx);
            servers.set_debugger(self.debugging.debugger.downgrade());
            servers.set_external_schemas(schemas, cx);
            for (path, editor) in open {
                servers.open_document(path, editor, cx);
            }
        });
        self.status_bar.update(cx, |bar, cx| {
            bar.set_language_servers(Some(servers.clone()), cx);
        });
        self.problems.update(cx, |problems, cx| {
            problems.set_language_servers(Some(servers.clone()), cx);
        });
        self.file_tree
            .update(cx, |tree, _| tree.set_updates_references(true));
        self.editor.update(cx, |editor, cx| {
            editor.set_language_servers(Some(servers.clone()), cx);
        });
        self.language_servers = Some(LanguageIntegration {
            servers,
            _subscriptions: [events, notices],
        });
    }

    fn terminal_event(
        &mut self,
        _: &Entity<TerminalTabs>,
        event: &TerminalTabsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TerminalTabsEvent::Emptied => {
                if self.layout.is_open(ToolWindow::Terminal) {
                    self.toggle_tool(ToolWindow::Terminal, window, cx);
                }
            }
            TerminalTabsEvent::ShowPath(location) => self.show_path(location, window, cx),
        }
    }

    fn open_problem(
        &mut self,
        _: &Entity<Problems>,
        event: &OpenProblem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let OpenProblem {
            path,
            position,
            encoding,
            tenure,
        } = event;
        self.jump_to(path, *position, *encoding, *tenure, window, cx);
    }

    fn open_usage(
        &mut self,
        _: &Entity<Usages>,
        event: &OpenUsage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let OpenUsage {
            path,
            position,
            encoding,
            tenure,
        } = event;
        self.jump_to(path, *position, *encoding, *tenure, window, cx);
    }

    fn external_files_event(
        &mut self,
        external_files: &Entity<ExternalFiles>,
        event: &ExternalFilesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ExternalFilesEvent::Listed => {
                if let Some(language) = &self.language_servers {
                    let schemas = external_files.read(cx).schemas();
                    language
                        .servers
                        .update(cx, |servers, cx| servers.set_external_schemas(schemas, cx));
                }
            }
            ExternalFilesEvent::Written(paths) => {
                let changes = FileChanges::of(paths.iter().cloned());
                self.editor
                    .update(cx, |editor, cx| editor.files_changed(&changes, window, cx));
                if let Some(language) = &self.language_servers {
                    language.servers.read(cx).external_files_written(paths);
                }
            }
            ExternalFilesEvent::Removed(path) => self
                .editor
                .update(cx, |editor, cx| editor.path_removed(path, window, cx)),
            ExternalFilesEvent::Open { path, focus } => self.editor.update(cx, |editor, cx| {
                if *focus {
                    editor.open(path.clone(), window, cx);
                } else {
                    editor.show(path.clone(), window, cx);
                }
            }),
        }
    }

    /// ⌥F7。前面のエディタのカーソルの位置にある名前の使用箇所を、ツールウィンドウに一覧で出す。
    fn find_usages(&mut self, _: &FindUsages, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.read(cx).active_editor().cloned() else {
            return;
        };
        if !self.layout.is_open(ToolWindow::Usages) {
            self.toggle_tool(ToolWindow::Usages, window, cx);
        }
        // 制限モードで使えないことは、開いたツールウィンドウが知らせる。
        if let Some(language) = &self.language_servers {
            self.usages.update(cx, |usages, cx| {
                usages.search(&language.servers, &editor, cx);
            });
        }
    }

    /// `path` の、`encoding` で数えた `position` へ移動する。いまの場所には「戻る」で戻れる。
    fn jump_to(
        &mut self,
        path: &Path,
        position: lsp_types::Position,
        encoding: lsp::Encoding,
        tenure: Tenure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |editor, cx| {
            editor.jump_to(
                path.to_path_buf(),
                Box::new(move |text| lsp::to_editor_position(text, position, encoding)),
                tenure,
                window,
                cx,
            );
        });
    }

    /// 信頼を取り消す。GitHub のタブも閉じるので、送っていない書きかけがあれば、先に捨てるかを
    /// 確かめる。
    fn revoke_trust(&mut self, _: &RevokeTrust, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.read(cx).has_drafts(cx) {
            self.restrict(window, cx);
            return;
        }
        let this = cx.entity().downgrade();
        unsaved_dialog::confirm_discard(
            move |window, cx| {
                this.update(cx, |this, cx| this.restrict(window, cx)).ok();
            },
            window,
            cx,
        );
    }

    /// 信頼を取り消して、制限モードに戻す。
    fn restrict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        TrustStore::revoke(&self.root, cx);
        self.trusted = false;
        self.dependencies
            .update(cx, |versions, cx| versions.set_trusted(false, cx));
        self.graphql_schemas
            .update(cx, |schemas, cx| schemas.set_trusted(false, cx));
        // 消える欄に、フォーカスを残さない。
        if matches!(
            self.focused_tool(window, cx),
            Some(ToolWindow::Commit | ToolWindow::PullRequests | ToolWindow::Issues)
        ) {
            self.focus_handle.focus(window, cx);
        }
        self.git = GitIntegration::Restricted;
        self.leave_branch(window, cx);
        self.file_tree.update(cx, |tree, cx| tree.set_git(None, cx));
        self.record_git(None, cx);
        self.editor.update(cx, |editor, cx| {
            editor.close_diffs(window, cx);
            editor.close_github(window, cx);
            editor.keep_annotations(None, cx);
            editor.set_git(None, cx);
        });
        self.git_popup = None;
        self.file_tree
            .update(cx, |tree, _| tree.set_updates_references(false));
        // 検索欄は画面から消えるので、フォーカスを残さない。
        if self.focused_tool(window, cx) == Some(ToolWindow::Search) {
            self.focus_handle.focus(window, cx);
        }
        self.text_search
            .update(cx, |search, cx| search.set_trusted(false, cx));
        self.run
            .update(cx, |run, cx| run.set_trusted(false, window, cx));
        self.debugging
            .debugger
            .update(cx, |debugger, cx| debugger.set_trusted(false, cx));
        self.testing
            .runs
            .update(cx, |runs, cx| runs.set_trusted(false, cx));
        // 落とすと、言語サーバーのプロセスを止める。
        if let Some(language) = self.language_servers.take() {
            language.servers.update(cx, LanguageServers::detach_editors);
            self.status_bar
                .update(cx, |bar, cx| bar.set_language_servers(None, cx));
            self.problems.update(cx, |problems, cx| {
                problems.set_language_servers(None, cx);
            });
            self.usages.update(cx, Usages::clear);
            self.calls.panel.update(cx, CallHierarchy::clear);
            self.editor
                .update(cx, |editor, cx| editor.set_language_servers(None, cx));
        }
        cx.notify();
    }

    /// 制限モードであることを知らせる帯。
    fn render_restricted_banner(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.trusted {
            return None;
        }
        Some(
            h_flex()
                .id("restricted-banner")
                .flex_none()
                .w_full()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().warning.opacity(0.12))
                .text_sm()
                .child(
                    Icon::new(IconName::ShieldAlert)
                        .small()
                        .text_color(cx.theme().warning),
                )
                .child(div().flex_1().min_w_0().truncate().child(tr!(
                    "制限モード：信頼するまで、Git・言語サーバー・実行は使えません",
                    "Restricted mode: Git, language servers, and running are off \
                             until you trust this project",
                    "제한 모드: 신뢰하기 전에는 Git, 언어 서버, 실행을 사용할 수 \
                             없습니다"
                )))
                .child(
                    Button::new("trust")
                        .small()
                        .label(tr!("信頼する", "Trust", "신뢰"))
                        .on_click(cx.listener(|this, _, window, cx| this.trust(window, cx))),
                ),
        )
    }

    /// 中央のペインのエディタ。
    pub fn editor(&self) -> &Entity<EditorTabs> {
        &self.editor
    }

    /// プロジェクトのディレクトリ。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// アプリを終えると止まる、動いているものの名前。
    pub fn running_work(&self, cx: &App) -> Vec<&'static str> {
        let debugger = self.debugging.debugger.read(cx);
        [
            (
                self.terminal.read(cx).has_foreground_job(cx),
                tr!("ターミナル", "Terminal", "터미널"),
            ),
            (
                self.run.read(cx).is_any_running(cx),
                tr!("実行", "Run", "실행"),
            ),
            (
                debugger.runs().iter().any(|run| run.is_live(cx)),
                tr!("デバッグ", "Debug", "디버그"),
            ),
            (
                self.testing.runs.read(cx).is_running(),
                tr!("テスト", "Tests", "테스트"),
            ),
        ]
        .into_iter()
        .filter_map(|(running, name)| running.then_some(name))
        .collect()
    }

    fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window_closing::close_window(&self.editor, window, cx);
    }

    /// `root` が Git のリポジトリかをバックグラウンドで確かめ、そうなら Git の状態とツールウィンドウを作る。
    fn discover_git(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let (repository, branch) = cx
                .background_spawn(async move {
                    let repository = Repository::discover(&root);
                    let branch = repository.as_ref().and_then(Repository::current_branch);
                    (repository, branch)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                // 確かめている間に信頼を取り消していたら、Git を使わない。
                if !this.trusted {
                    return;
                }
                this.git = match repository {
                    Some(repository) => {
                        let root = this.root.clone();
                        Self::attach_git(root, repository, this.log_panes, window, cx)
                    }
                    None => GitIntegration::None,
                };
                let state = match &this.git {
                    GitIntegration::Repository { state, .. } => Some(state.clone()),
                    _ => None,
                };
                this.record_git(state.as_ref(), cx);
                this.editor
                    .update(cx, |editor, cx| editor.set_git(state.clone(), cx));
                this.file_tree
                    .update(cx, |tree, cx| tree.set_git(state, cx));
                // ログや変更の一覧を読み終えるのは待たない。
                this.switch_session(branch, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn attach_git(
        root: PathBuf,
        repository: Repository,
        log_panes: LogPaneSizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> GitIntegration {
        let outside_watcher = repository.outside_git_dir().map(|dir| {
            let watcher = cx.new(|cx| FileWatcher::new(dir.to_path_buf(), cx));
            let changes = cx.subscribe_in(&watcher, window, Self::files_changed);
            (watcher, changes)
        });
        let state = cx.new(|cx| GitState::new(repository, cx));
        let log = cx.new(|cx| GitLog::new(state.clone(), log_panes, window, cx));
        // タイトルバーのブランチを描き直し、ブランチごとの状態に替える。
        let redraw = cx.observe_in(&state, window, |this, state, window, cx| {
            this.follow_branch(&state, window, cx);
            let head = state.read(cx).loaded().snapshot().head().oid();
            let head = head.map(str::to_owned);
            this.editor.update(cx, |editor, cx| {
                editor.keep_annotations(head.as_deref(), cx);
            });
            cx.notify();
        });
        let notices = Self::show_notices(&state, window, cx);
        let unmerged = cx.subscribe_in(
            &state,
            window,
            |_, state, branch: &UnmergedBranch, window, cx| {
                git_dialogs::force_delete_branch(state.clone(), branch, window, cx);
            },
        );
        let log_events = cx.subscribe_in(&log, window, {
            let state = state.clone();
            move |this, _, event: &GitLogEvent, window, cx| match event {
                GitLogEvent::Compare(comparison) => {
                    this.open_comparison(comparison.clone(), window, cx);
                }
                GitLogEvent::Open(path) => {
                    let path = state.read(cx).repository().full_path(path);
                    this.editor
                        .update(cx, |editor, cx| editor.open(path, window, cx));
                }
                GitLogEvent::Rebase(oid) => this.rebase_from(oid.clone(), window, cx),
                GitLogEvent::PanesResized(sizes) => {
                    this.log_panes = *sizes;
                    cx.notify();
                }
            }
        });
        let github = GithubTools::new(root, &state, window, cx);
        GitIntegration::Repository {
            state,
            log,
            commit: None,
            github,
            _outside_watcher: outside_watcher,
            _subscriptions: [redraw, notices, unmerged, log_events],
        }
    }

    /// 戻る・進むを、キーとマウスのサイドボタンで受ける。
    fn on_navigation(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| {
                this.go_forward(window, cx);
            }))
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.go_back(window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| this.go_forward(window, cx)),
            )
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.go_back(window, cx));
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .update(cx, |editor, cx| editor.go_forward(window, cx));
    }

    /// 定義へ移動した跡を行き来するボタン。
    fn render_history_buttons(&self, cx: &Context<Self>) -> impl IntoElement {
        let editor = self.editor.read(cx);
        h_flex()
            .flex_none()
            .child(
                Button::new("go-back")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .tooltip(tr!("戻る", "Back", "뒤로"))
                    .disabled(!editor.can_go_back())
                    .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx))),
            )
            .child(
                Button::new("go-forward")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowRight)
                    .tooltip(tr!("進む", "Forward", "앞으로"))
                    .disabled(!editor.can_go_forward())
                    .on_click(cx.listener(|this, _, window, cx| this.go_forward(window, cx))),
            )
    }

    /// タイトルバー。左に、戻る・進むのボタンとプロジェクトの名前と、Git のリポジトリならブランチの
    /// メニューを、右に、実行の構成のボタンを出す。
    fn render_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut content = h_flex()
            .gap_1()
            .min_w_0()
            .text_sm()
            .child(self.render_history_buttons(cx))
            .child(div().px_2().font_semibold().child(self.name.clone()));
        if let GitIntegration::Repository { state, .. } = &self.git {
            let git = state.read(cx);
            let label: SharedString = match git.loaded().snapshot().head() {
                Head::Branch { name, .. } if name.is_empty() => "…".into(),
                Head::Branch { name, .. } => name.clone().into(),
                Head::Detached { oid } => crate::git::short_rev(oid).to_owned().into(),
            };
            let state = state.clone();
            content = content.child(
                Button::new("branch")
                    .ghost()
                    .small()
                    .icon(IconName::GitBranch)
                    .label(label)
                    .dropdown_caret(true)
                    .tooltip(tr!("ブランチ", "Branches", "브랜치"))
                    .dropdown_menu(move |menu, window, cx| {
                        git_menus::branch_popup(menu, &state, window, cx)
                    }),
            );
            if let Some(running) = git.running() {
                content = content.child(
                    h_flex()
                        .gap_1()
                        .px_2()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(Spinner::new().xsmall())
                        .child(running.to_owned()),
                );
            }
        }
        TitleBar::new()
            .child(content)
            .child(self.render_run_controls(cx))
    }

    /// `side` で開いているツールウィンドウを、境界をドラッグして大きさを変えられる枠に入れて描く。
    /// 閉じていれば `None`。
    fn render_dock(
        &self,
        side: DockSide,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let tool = self.layout.open_tool(side)?;
        let extent = self
            .sizes
            .shown(side, window.viewport_size(), window.rem_size());
        // 境界は中央のエディタに接する辺。
        let (axis, edge, handle_id) = match side {
            DockSide::Left => (Axis::Horizontal, HandleEdge::Trailing, "resize-left"),
            DockSide::Right => (Axis::Horizontal, HandleEdge::Leading, "resize-right"),
            DockSide::Bottom => (Axis::Vertical, HandleEdge::Leading, "resize-bottom"),
        };
        Some(
            v_flex()
                .track_focus(&self.dock_focus[side.index()])
                .flex_none()
                .relative()
                .overflow_hidden()
                .map(|dock| match side {
                    DockSide::Bottom => dock.w_full().h(extent),
                    DockSide::Left | DockSide::Right => dock.h_full().w(extent),
                })
                .child(
                    h_flex()
                        .h_8()
                        .flex_none()
                        .px_3()
                        .text_sm()
                        .font_semibold()
                        .justify_between()
                        // 見出しのボタンは、押してもフォーカスを動かさない。
                        .on_any_mouse_down(cx.listener(move |this, _, window, cx| {
                            if !window.default_prevented() {
                                this.focus_tool(tool, side, window, cx);
                                window.prevent_default();
                            }
                        }))
                        .child(tool.title())
                        .children(self.render_tool_actions(tool, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.render_tool_content(tool, cx)),
                )
                .child(
                    resize_handle(handle_id, axis)
                        .inside(edge)
                        .on_drag(ResizeDock(side), |drag, _, _, cx| cx.new(|_| drag.clone())),
                )
                .into_any_element(),
        )
    }

    fn render_tool_content(&self, tool: ToolWindow, cx: &Context<Self>) -> AnyElement {
        match tool {
            ToolWindow::Project => unless_changed(&self.file_tree),
            ToolWindow::Git
            | ToolWindow::Commit
            | ToolWindow::PullRequests
            | ToolWindow::Issues => match &self.git {
                GitIntegration::Restricted => v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr!(
                        "制限モードでは Git を使えません",
                        "Git is unavailable in restricted mode",
                        "제한 모드에서는 Git을 사용할 수 없습니다"
                    ))
                    .into_any_element(),
                GitIntegration::Repository { commit, .. } if tool == ToolWindow::Commit => {
                    match commit {
                        Some((panel, _)) => unless_changed(panel),
                        None => div().into_any_element(),
                    }
                }
                GitIntegration::Repository { github, .. } if github::kind_of(tool).is_some() => {
                    match github.list(tool) {
                        Some(list) => unless_changed(list),
                        None => div().into_any_element(),
                    }
                }
                GitIntegration::Repository { log, .. } => unless_changed(log),
                GitIntegration::Discovering => div().into_any_element(),
                GitIntegration::None => v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr!(
                        "このプロジェクトは Git のリポジトリではありません",
                        "This project is not a Git repository",
                        "이 프로젝트는 Git 저장소가 아닙니다"
                    ))
                    .into_any_element(),
            },
            ToolWindow::Terminal => self.terminal.clone().into_any_element(),
            ToolWindow::Run => self.run.clone().into_any_element(),
            ToolWindow::Debug => self.debugging.panel.clone().into_any_element(),
            ToolWindow::Tests => self.testing.panel.clone().into_any_element(),
            ToolWindow::Notifications => self.notifications.clone().into_any_element(),
            ToolWindow::Problems if !self.trusted => problems::message(
                tr!(
                    "制限モードでは言語サーバーが動かないので、問題を調べられません",
                    "Problems are unavailable because language servers don't run in restricted mode",
                    "제한 모드에서는 언어 서버가 실행되지 않으므로 문제를 확인할 수 없습니다"
                ),
                cx,
            ),
            ToolWindow::Problems => unless_changed(&self.problems),
            ToolWindow::Usages if !self.trusted => usages::message(
                tr!(
                    "制限モードでは言語サーバーが動かないので、使用箇所を調べられません",
                    "Usages are unavailable because language servers don't run in restricted mode",
                    "제한 모드에서는 언어 서버가 실행되지 않으므로 사용 위치를 찾을 수 없습니다"
                ),
                cx,
            ),
            ToolWindow::Usages => unless_changed(&self.usages),
            ToolWindow::Calls if !self.trusted => calls::restricted(cx),
            ToolWindow::Calls => unless_changed(&self.calls.panel),
            ToolWindow::ExternalFiles => unless_changed(&self.external_files),
            ToolWindow::Search if !self.trusted => text_search::message(
                tr!(
                    "制限モードでは Git を使えないので、ファイルの中身を検索できません",
                    "Search is unavailable because Git can't be used in restricted mode",
                    "제한 모드에서는 Git을 사용할 수 없으므로 파일 내용을 검색할 수 없습니다"
                ),
                cx,
            ),
            ToolWindow::Search => unless_changed(&self.text_search),
            ToolWindow::Todo if !self.trusted => todo_list::message(
                tr!(
                    "制限モードでは Git を使えないので、TODO を調べられません",
                    "TODOs are unavailable because Git can't be used in restricted mode",
                    "제한 모드에서는 Git을 사용할 수 없으므로 TODO를 찾을 수 없습니다"
                ),
                cx,
            ),
            ToolWindow::Todo => unless_changed(&self.todos.list),
            ToolWindow::Bookmarks => unless_changed(&self.bookmarks.panel),
        }
    }

    /// ツールウィンドウを開閉する。ターミナル・検索・コミットを開いたらフォーカスを移し、フォーカスのあった
    /// ツールウィンドウが閉じたらエディタに戻す（戻さないと、ウィンドウのキーが届かない）。
    fn toggle_tool(&mut self, tool: ToolWindow, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focused_tool(window, cx);
        self.layout.toggle(tool);
        if tool == ToolWindow::Terminal && self.layout.is_open(tool) {
            self.terminal
                .update(cx, |terminal, cx| terminal.focus_terminal(window, cx));
        } else if tool == ToolWindow::Search && self.layout.is_open(tool) && self.trusted {
            self.text_search
                .update(cx, |search, cx| search.open(None, window, cx));
        } else if tool == ToolWindow::Commit
            && self.layout.is_open(tool)
            && let Some(panel) = self.commit_panel(window, cx)
        {
            panel.focus_handle(cx).focus(window, cx);
        } else if focused.is_some_and(|focused| !self.layout.is_open(focused)) {
            self.focus_editor(window, cx);
        }
        cx.notify();
    }

    /// フォーカスのあるツールウィンドウ。中身でなく枠で見るので、どのツールウィンドウでも分かる。
    fn focused_tool(&self, window: &Window, cx: &App) -> Option<ToolWindow> {
        DockSide::ALL
            .into_iter()
            .find(|side| self.dock_focus[side.index()].contains_focused(window, cx))
            .and_then(|side| self.layout.open_tool(side))
    }

    /// 続けて書けるよう、前面のファイルにフォーカスを移す。ファイルがなければウィンドウに移す。
    fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor
            .read(cx)
            .active_focus(cx)
            .unwrap_or_else(|| self.focus_handle.clone())
            .focus(window, cx);
    }

    /// `side` で開いている `tool` にフォーカスを移す。キーを受ける中身があればそこに、なければ枠に移す。
    fn focus_tool(
        &self,
        tool: ToolWindow,
        side: DockSide,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (tool, &self.git) {
            (ToolWindow::Project, _) => self.file_tree.focus_handle(cx).focus(window, cx),
            (ToolWindow::ExternalFiles, _) => {
                self.external_files.focus_handle(cx).focus(window, cx);
            }
            (ToolWindow::Git, GitIntegration::Repository { log, .. }) => {
                log.focus_handle(cx).focus(window, cx);
            }
            (
                ToolWindow::Commit,
                GitIntegration::Repository {
                    commit: Some((panel, _)),
                    ..
                },
            ) => panel.focus_handle(cx).focus(window, cx),
            (
                ToolWindow::PullRequests | ToolWindow::Issues,
                GitIntegration::Repository { github, .. },
            ) if github.list(tool).is_some() => {
                if let Some(list) = github.list(tool) {
                    list.focus_handle(cx).focus(window, cx);
                }
            }
            (ToolWindow::Terminal, _) => self
                .terminal
                .update(cx, |terminal, cx| terminal.focus_terminal(window, cx)),
            (ToolWindow::Run, _) => self.run.update(cx, |run, cx| run.focus_active(window, cx)),
            (ToolWindow::Debug, _) => self.debugging.panel.focus_handle(cx).focus(window, cx),
            (ToolWindow::Tests, _) => self.testing.panel.focus_handle(cx).focus(window, cx),
            (ToolWindow::Search, _) if self.trusted => {
                self.text_search.focus_handle(cx).focus(window, cx);
            }
            _ => self.dock_focus[side.index()].focus(window, cx),
        }
    }

    /// コミットのツールウィンドウの中身。まだなければ作る。Git を使えなければ `None`。
    fn commit_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<CommitPanel>> {
        let GitIntegration::Repository { state, commit, .. } = &mut self.git else {
            return None;
        };
        if let Some((panel, _)) = commit {
            return Some(panel.clone());
        }
        let (root, editor, git) = (self.root.clone(), self.editor.clone(), state.clone());
        let panel = cx.new(|cx| CommitPanel::new(root, git, editor, window, cx));
        let events = cx.subscribe_in(&panel, window, Self::commit_panel_event);
        *commit = Some((panel.clone(), events));
        Some(panel)
    }

    /// 開いたまま復元したときや、Git の確認が済む前に開いたときのために、描く前に中身を作る。
    fn prepare_commit_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout.is_open(ToolWindow::Commit) {
            self.commit_panel(window, cx);
        }
    }

    fn commit_panel_event(
        &mut self,
        _: &Entity<CommitPanel>,
        event: &ChangeListEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_change(event, window, cx);
    }

    /// 変更の一覧で選んだものを開く。
    fn open_change(
        &mut self,
        event: &ChangeListEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let GitIntegration::Repository { state, .. } = &self.git else {
            return;
        };
        match event {
            ChangeListEvent::Compare(comparison) => {
                self.open_comparison(comparison.clone(), window, cx);
            }
            ChangeListEvent::Open(path) => {
                let path = state.read(cx).repository().full_path(path);
                self.editor
                    .update(cx, |editor, cx| editor.open(path, window, cx));
            }
            ChangeListEvent::ShowHistory(target) => self.show_history(target.clone(), window, cx),
        }
    }

    /// コミットのツールウィンドウを出して、中身を返す。Git を使えなければ、理由だけを見せる。
    fn show_commit_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<CommitPanel>> {
        if !self.layout.is_open(ToolWindow::Commit) {
            self.layout.toggle(ToolWindow::Commit);
        }
        cx.notify();
        self.commit_panel(window, cx)
    }

    fn on_commit_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(Self::open_commit_panel))
            .on_action(cx.listener(Self::show_stashes))
            .on_action(cx.listener(Self::stash_changes))
    }

    fn open_commit_panel(
        &mut self,
        _: &OpenCommitPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.show_commit_panel(window, cx) {
            panel.update(cx, |panel, cx| panel.focus_message(window, cx));
        }
    }

    fn show_stashes(&mut self, _: &ShowStashes, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(panel) = self.show_commit_panel(window, cx) {
            panel.update(cx, |panel, cx| panel.focus_stashes(window, cx));
        }
    }

    fn stash_changes(&mut self, _: &StashChanges, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.git, GitIntegration::Repository { .. }) {
            self.show_commit_panel(window, cx);
            return;
        }
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        if git_popup::can_stash(state.read(cx).loaded().snapshot()) {
            commit_panel::prompt_stash(&self.editor, &state, window, cx);
        } else {
            let reason = tr!(
                "スタッシュできる変更がないか、競合が残っています。",
                "There are no changes to stash, or conflicts remain.",
                "스태시할 변경 사항이 없거나 충돌이 남아 있습니다."
            );
            self.show_notice(Notice::info(reason), window, cx);
        }
    }

    /// ⌘W。ツールウィンドウにフォーカスがあれば、それを閉じる（ターミナルと実行は前面のタブを閉じ、
    /// タブがなくなれば閉じる）。ほかではエディタの前面のタブを閉じ、タブがなければウィンドウを閉じる。
    fn close_focused(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_search(window, cx) {
            return;
        }
        match self.focused_tool(window, cx) {
            Some(ToolWindow::Terminal) => self
                .terminal
                .update(cx, |terminal, cx| terminal.close_active(window, cx)),
            Some(ToolWindow::Run) => self.run.update(cx, |run, cx| run.close_active(window, cx)),
            Some(tool) => self.toggle_tool(tool, window, cx),
            None => {
                let closed = self
                    .editor
                    .update(cx, |editor, cx| editor.close_active(window, cx));
                if !closed {
                    self.close_window(window, cx);
                }
            }
        }
    }

    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.layout.is_open(ToolWindow::Terminal);
        if open && !self.terminal.read(cx).contains_focus(window, cx) {
            self.terminal
                .update(cx, |terminal, cx| terminal.focus_terminal(window, cx));
            return;
        }
        self.toggle_tool(ToolWindow::Terminal, window, cx);
    }

    /// ⌘1。ファイルツリーにフォーカスを移す。フォーカスがあれば閉じる。
    fn toggle_project(&mut self, _: &ToggleProject, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.file_tree.focus_handle(cx);
        self.toggle_focused(ToolWindow::Project, &focus, window, cx);
    }

    /// ⌘9。Git のツールウィンドウにフォーカスを移す。フォーカスがあれば閉じる。
    fn toggle_git(&mut self, _: &ToggleGit, window: &mut Window, cx: &mut Context<Self>) {
        let GitIntegration::Repository { log, .. } = &self.git else {
            // 使えない理由を見せるだけなので、フォーカスは移さない。
            self.toggle_tool(ToolWindow::Git, window, cx);
            return;
        };
        let focus = log.focus_handle(cx);
        self.toggle_focused(ToolWindow::Git, &focus, window, cx);
    }

    fn toggle_focused(
        &mut self,
        tool: ToolWindow,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.layout.is_open(tool) && focus.contains_focused(window, cx) {
            self.layout.toggle(tool);
            self.focus_editor(window, cx);
        } else {
            if !self.layout.is_open(tool) {
                self.layout.toggle(tool);
            }
            focus.focus(window, cx);
        }
        cx.notify();
    }

    /// Shift を 2 度続けて押したら、どこでも検索を開く。
    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 日本語の変換中は、打ったキーが届かないことがあるので数えない。
        let composing = self
            .editor
            .read(cx)
            .active_editor()
            .is_some_and(|editor| editor.read(cx).is_composing());
        if composing || self.search.is_some() {
            self.double_shift.interrupt();
        } else if self
            .double_shift
            .modifiers_changed(event.modifiers, cx.background_executor().now())
        {
            self.open_search(Scope::Everywhere, window, cx);
        }
    }

    /// 開いていれば `side` のペインの幅、閉じていれば 0。
    fn open_width(&self, side: DockSide, window: &Window) -> Pixels {
        if self.layout.open_tool(side).is_some() {
            self.sizes
                .shown(side, window.viewport_size(), window.rem_size())
        } else {
            px(0.)
        }
    }

    fn resize_dock(
        &mut self,
        event: &DragMoveEvent<ResizeDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = event.drag(cx).0;
        let opposite = match side {
            DockSide::Left => self.open_width(DockSide::Right, window),
            DockSide::Right => self.open_width(DockSide::Left, window),
            DockSide::Bottom => px(0.),
        };
        self.sizes.resize_to(
            side,
            event.event.position,
            event.bounds,
            opposite,
            window.rem_size(),
        );
        cx.notify();
    }

    fn render_editor(&self) -> impl IntoElement {
        div().flex_1().min_w_0().h_full().child(self.editor.clone())
    }

    /// アイコンの列と、それに挟まれたエディタとペイン。
    fn render_body(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // ストリップに挟まれた領域。ペインの大きさはこの領域の端からポインタまでの距離で決まる。
        let dock_area = v_flex()
            .id("dock-area")
            .flex_1()
            .min_w_0()
            .h_full()
            .on_drag_move(cx.listener(Self::resize_dock))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(self.render_dock(DockSide::Left, window, cx))
                    .child(self.render_editor())
                    .children(self.render_dock(DockSide::Right, window, cx)),
            )
            .children(self.render_dock(DockSide::Bottom, window, cx));

        h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .h_full()
                    .flex_none()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(ToolStrip::element(&self.strips[0])),
            )
            .child(dock_area)
            .child(
                div()
                    .h_full()
                    .flex_none()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(ToolStrip::element(&self.strips[1])),
            )
    }
}

/// `view` を親の大きさいっぱいに出し、変わらない間は前のフレームの描画を使い回す。
///
/// エディタでの入力やタブの開閉のたびに、行の多いパネルまで描き直さないため。`view` は、描画で
/// 読むほかのエンティティが変わったら、自分で `notify` すること。
fn unless_changed<V: Render>(view: &Entity<V>) -> AnyElement {
    view.clone()
        .cached(StyleRefinement::default().size_full())
        .into_any_element()
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare_commit_panel(window, cx);
        self.prepare_todos(window, cx);
        self.prepare_github(window, cx);
        let element = Self::on_navigation(
            Self::on_test_actions(
                Self::on_debug_actions(Self::on_run_actions(v_flex(), cx), cx),
                cx,
            ),
            cx,
        );
        Self::on_history_actions(Self::on_git_actions(element, cx), cx)
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::close_focused))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.editor
                    .update(cx, |editor, cx| editor.cycle(1, window, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.editor
                    .update(cx, |editor, cx| editor.cycle(-1, window, cx));
            }))
            .on_action(cx.listener(Self::show_todos))
            .on_action(cx.listener(Self::show_bookmarks))
            .on_action(cx.listener(|this, _: &CloseProject, window, cx| {
                this.close_window(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.close_window(window, cx);
            }))
            .relative()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // 説明のカードは近くの行を覆い、クリックを遮る。定義へ移動できるよう、⌘ を押したら閉じる。
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, window, cx| {
                this.modifiers_changed(event, window, cx);
                if event.modifiers.secondary(cx) {
                    this.editor.update(cx, EditorTabs::close_hover);
                }
            }))
            .on_action(cx.listener(Self::revoke_trust))
            .on_action(cx.listener(Self::clear_project_indexes))
            .on_action(cx.listener(Self::clear_all_indexes))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::select_open_file))
            .on_action(cx.listener(Self::toggle_project))
            .on_action(cx.listener(Self::toggle_git))
            .on_action(cx.listener(Self::find_in_files))
            .on_action(cx.listener(Self::replace_in_files))
            .on_action(cx.listener(|this, _: &SearchEverywhere, window, cx| {
                this.open_search(Scope::Everywhere, window, cx);
            }))
            .on_action(cx.listener(Self::recent_files))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.double_shift.interrupt()))
            .on_action(cx.listener(Self::rename_symbol))
            .capture_action(cx.listener(Self::before_code_actions))
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| {
                editor_tabs::prompt_for_line(&this.editor, window, cx);
            }))
            .on_action(cx.listener(Self::show_structure))
            .on_action(cx.listener(Self::go_to_implementation))
            .on_action(cx.listener(Self::go_to_type_definition))
            .on_action(cx.listener(Self::find_usages))
            .on_action(cx.listener(Self::show_calls))
            .on_action(cx.listener(Self::reformat_code))
            .on_action(cx.listener(Self::organize_imports))
            .child(self.render_title_bar(cx))
            .children(self.render_restricted_banner(cx))
            .children(self.render_ongoing_banner(cx))
            .child(self.render_body(window, cx))
            .child(StatusBar::unless_changed(&self.status_bar))
            .children(self.search.as_ref().map(|open| open.view.clone()))
            .children(self.editor.read(cx).structure())
            .children(self.render_git_popup(cx))
    }
}

/// ペインの境界のドラッグ。ドラッグ中に描くものはない。
#[derive(Clone)]
struct ResizeDock(DockSide);

impl Render for ResizeDock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, MouseButton, TestAppContext, Window,
        WindowBounds, WindowOptions, point, px, size,
    };

    use std::path::PathBuf;

    use super::{
        DockSide, PaneStateStore, Program, SessionStore, ToolWindow, TrustStore, Workbench,
    };
    use crate::commit_panel::CommitPanelStore;
    use crate::exclusions::ExclusionStore;
    use crate::run_configurations::RunConfigurationStore;
    use crate::settings::{KeymapScheme, Settings};

    async fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Workbench>) {
        open_at(cx, PathBuf::from(env!("CARGO_MANIFEST_DIR"))).await
    }

    /// `root` を信頼したプロジェクトとして開く。
    async fn open_at(
        cx: &mut TestAppContext,
        root: PathBuf,
    ) -> (AnyWindowHandle, Entity<Workbench>) {
        open_with_trust(cx, root, true).await
    }

    async fn open_with_trust(
        cx: &mut TestAppContext,
        root: PathBuf,
        trusted: bool,
    ) -> (AnyWindowHandle, Entity<Workbench>) {
        cx.update(gpui_kit::init);
        // 実際のユーザーデータには触れない。
        cx.update(|cx| TrustStore::init_with_file(None, cx));
        cx.update(|cx| PaneStateStore::init_with_file(None, cx));
        cx.update(|cx| SessionStore::init_with_file(None, cx));
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        cx.update(|cx| CommitPanelStore::init_with_file(None, cx));
        cx.update(|cx| crate::github::GithubStore::init_with_file(None, cx));
        cx.update(|cx| crate::test_runs::places::TestPlaceStore::init_with_file(None, cx));
        cx.update(|cx| crate::file_tree::SplitDirsStore::init_with_file(None, cx));
        cx.update(|cx| RunConfigurationStore::init_with_file(None, cx));
        cx.update(|cx| crate::debugger::BreakpointStore::init_with_file(None, cx));
        cx.update(|cx| crate::bookmarks::BookmarkStore::init_with_file(None, cx));
        if trusted {
            cx.update(|cx| TrustStore::trust(root.clone(), cx));
        }
        open_window(cx, root).await
    }

    /// 用意の済んだアプリで、`root` のウィンドウをもう 1 つ開く。
    async fn open_window(
        cx: &mut TestAppContext,
        root: PathBuf,
    ) -> (AnyWindowHandle, Entity<Workbench>) {
        // 利用者のシェルの設定を読まない。
        let shell = Program {
            path: "/bin/sh".into(),
            arg0: "sh".into(),
            args: Vec::new(),
            env: Vec::new(),
        };
        let (handle, workbench) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(1200.), px(800.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |window, cx| cx.new(|cx| Workbench::new(root, shell, window, cx)),
                )
            })
            .await
            .expect("open test window");
        (handle, workbench)
    }

    /// `tool` のアイコンのボタン。
    fn button_center(window: &mut Window, tool: ToolWindow) -> gpui_kit::Point<gpui_kit::Pixels> {
        window.within(tool.key()).find("toggle").bounds().center()
    }

    #[gpui_kit::test]
    async fn clicking_an_icon_toggles_its_dock(cx: &mut TestAppContext) {
        let (handle, workbench) = open(cx).await;

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.within("project").find("toggle").checked(),
                Some(true)
            );
            assert_eq!(
                window.within("notifications").find("toggle").checked(),
                Some(false)
            );

            window.within("project").click("toggle", cx);
            window.within("notifications").click("toggle", cx);
            assert_eq!(
                window.within("project").find("toggle").checked(),
                Some(false)
            );
            assert_eq!(
                window.within("notifications").find("toggle").checked(),
                Some(true)
            );
        })
        .unwrap();

        cx.update(|cx| {
            let layout = &workbench.read(cx).layout;
            assert_eq!(layout.open_tool(DockSide::Left), None);
            assert_eq!(
                layout.open_tool(DockSide::Right),
                Some(ToolWindow::Notifications)
            );
        });
    }

    #[gpui_kit::test]
    async fn dropping_an_icon_on_the_other_strip_moves_it_there(cx: &mut TestAppContext) {
        let (handle, workbench) = open(cx).await;

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let from = button_center(window, ToolWindow::Problems);
            // 右ストリップの、アイコンのない所。
            let to = button_center(window, ToolWindow::Notifications) + point(px(0.), px(300.));
            window.drag(from, to, cx);
        })
        .unwrap();

        cx.update(|cx| {
            let layout = &workbench.read(cx).layout;
            assert_eq!(
                layout.tools(DockSide::Right).collect::<Vec<_>>(),
                [ToolWindow::Notifications, ToolWindow::Problems]
            );
            assert_eq!(
                layout.tools(DockSide::Bottom).collect::<Vec<_>>(),
                [
                    ToolWindow::Git,
                    ToolWindow::Terminal,
                    ToolWindow::Run,
                    ToolWindow::Debug,
                    ToolWindow::Tests,
                    ToolWindow::Usages,
                    ToolWindow::Calls,
                    ToolWindow::Search,
                    ToolWindow::Todo
                ]
            );
        });
    }

    #[gpui_kit::test]
    async fn dropping_an_icon_on_another_places_it_before_that_icon(cx: &mut TestAppContext) {
        let (handle, workbench) = open(cx).await;

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let from = button_center(window, ToolWindow::Project);
            let to = button_center(window, ToolWindow::Notifications);
            window.drag(from, to, cx);
        })
        .unwrap();

        cx.update(|cx| {
            let layout = &workbench.read(cx).layout;
            assert_eq!(
                layout.tools(DockSide::Right).collect::<Vec<_>>(),
                [ToolWindow::Project, ToolWindow::Notifications]
            );
            // 開いていたプロジェクトは、移した先の右ペインで開いたまま。
            assert_eq!(layout.open_tool(DockSide::Right), Some(ToolWindow::Project));
            assert_eq!(layout.open_tool(DockSide::Left), None);
        });
    }

    #[gpui_kit::test]
    async fn dragging_a_dock_border_resizes_the_dock(cx: &mut TestAppContext) {
        let (handle, workbench) = open(cx).await;
        let (end, editor_left) = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let start = window.find("resize-left").bounds().center();
                let end = start + point(px(100.), px(0.));
                window.pointer_down(start, MouseButton::Left, cx);
                window.pointer_move(start + point(px(10.), px(0.)), Some(MouseButton::Left), cx);
                window.pointer_move(end, Some(MouseButton::Left), cx);
                window.pointer_up(end, MouseButton::Left, cx);
                (end, window.find("resize-left").bounds().right())
            })
            .unwrap();

        // 左ペインの右端（エディタとの境界）が、離した位置に来る。
        assert_eq!(editor_left, end.x);
        let width = cx.update(|cx| workbench.read(cx).sizes.get(DockSide::Left));
        assert!(width > px(380.), "width {width:?}");
    }

    fn drag(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        id: impl Into<gpui_kit::ElementId>,
        by: gpui_kit::Point<gpui_kit::Pixels>,
    ) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let start = window.find(id).bounds().center();
            window.pointer_down(start, MouseButton::Left, cx);
            window.pointer_move(start + by * 0.5, Some(MouseButton::Left), cx);
            window.pointer_move(start + by, Some(MouseButton::Left), cx);
            window.pointer_up(start + by, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    async fn reopening_a_project_restores_its_panes_but_not_those_of_others(
        cx: &mut TestAppContext,
    ) {
        let (first, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (handle, workbench) = open_at(cx, first.path().to_path_buf()).await;
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within("git").click("toggle", cx);
            window.within("notifications").click("toggle", cx);
            let from = button_center(window, ToolWindow::Problems);
            let to = button_center(window, ToolWindow::Notifications);
            window.drag(from, to, cx);
        })
        .unwrap();
        drag(cx, handle, "resize-left", point(px(100.), px(0.)));
        let (layout, sizes) = cx.read(|cx| {
            let workbench = workbench.read(cx);
            (workbench.layout.clone(), workbench.sizes.clone())
        });
        assert!(sizes.get(DockSide::Left) > px(380.));
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        let (_, reopened) = open_window(cx, first.path().to_path_buf()).await;
        cx.read(|cx| {
            let reopened = reopened.read(cx);
            assert_eq!(reopened.layout, layout);
            assert_eq!(reopened.sizes, sizes);
            assert_eq!(reopened.layout.open_tool(DockSide::Bottom), None);
            assert_eq!(
                reopened.layout.tools(DockSide::Right).collect::<Vec<_>>(),
                [ToolWindow::Problems, ToolWindow::Notifications]
            );
        });

        let (_, other) = open_window(cx, other.path().to_path_buf()).await;
        cx.read(|cx| {
            let layout = &other.read(cx).layout;
            assert_eq!(layout.open_tool(DockSide::Right), None);
            assert_eq!(layout.open_tool(DockSide::Bottom), Some(ToolWindow::Git));
        });
    }

    #[gpui_kit::test]
    async fn reopening_a_project_restores_the_panes_in_the_git_tool_window(
        cx: &mut TestAppContext,
    ) {
        // Git のログの、`ix` 番目の境界の位置。
        fn border(
            cx: &mut TestAppContext,
            handle: AnyWindowHandle,
            ix: u64,
        ) -> Option<gpui_kit::Pixels> {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                window
                    .try_find(border_id(ix))
                    .map(|handle| handle.bounds().center().x)
            })
            .unwrap()
        }
        fn border_id(ix: u64) -> gpui_kit::ElementId {
            gpui_kit::ElementId::NamedInteger("resizable-handle".into(), ix)
        }

        let repo = crate::git::test_repo::init();
        let root = repo.path().to_path_buf();
        let (handle, workbench) = open_at(cx, root.clone()).await;
        wait_until(cx, handle, |cx, handle| border(cx, handle, 0).is_some());
        let before = [border(cx, handle, 0), border(cx, handle, 1)].map(Option::unwrap);

        drag(cx, handle, border_id(0), point(px(60.), px(0.)));
        drag(cx, handle, border_id(1), point(px(-80.), px(0.)));
        let after = [border(cx, handle, 0), border(cx, handle, 1)].map(Option::unwrap);
        // 部品は、つかんだ位置に境界の端を合わせるので、1px 未満ずれる。
        assert!((after[0] - before[0] - px(60.)).abs() < px(1.), "{after:?}");
        assert!((after[1] - before[1] + px(80.)).abs() < px(1.), "{after:?}");
        let sizes = cx.read(|cx| workbench.read(cx).log_panes);

        // 閉じて開き直しても、ツールウィンドウを閉じて開き直しても、同じ幅で描く。
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        let (handle, workbench) = open_window(cx, root).await;
        assert_eq!(cx.read(|cx| workbench.read(cx).log_panes), sizes);
        wait_until(cx, handle, |cx, handle| border(cx, handle, 0).is_some());
        assert_eq!(
            [border(cx, handle, 0), border(cx, handle, 1)].map(Option::unwrap),
            after
        );
        for _ in 0..2 {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.within("git").click("toggle", cx);
            })
            .unwrap();
        }
        assert_eq!(
            [border(cx, handle, 0), border(cx, handle, 1)].map(Option::unwrap),
            after
        );
    }

    #[gpui_kit::test]
    async fn an_open_terminal_is_restored_only_in_a_trusted_project(cx: &mut TestAppContext) {
        // シェルの出力は PTY を読むスレッドから届く。
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let (handle, workbench) = open_at(cx, root.clone()).await;
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.within("terminal").click("toggle", cx);
        })
        .unwrap();
        assert_eq!(terminal_state(cx, handle, &workbench), (true, true));
        cx.update_window(handle, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();

        // シェルを起動して開くが、フォーカスは奪わない。
        let (handle, workbench) = open_window(cx, root.clone()).await;
        assert_eq!(terminal_state(cx, handle, &workbench), (true, false));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            // シェルのタブが 1 つある。
            let close = gpui_kit::ElementId::NamedInteger("close-terminal".into(), 0);
            assert!(window.try_find(close).is_some());
            window.remove_window();
        })
        .unwrap();
        cx.run_until_parked();

        cx.update(|cx| TrustStore::revoke(&root, cx));
        let (handle, workbench) = open_window(cx, root).await;
        assert_eq!(terminal_state(cx, handle, &workbench), (false, false));
    }

    #[gpui_kit::test]
    async fn the_title_bar_shows_the_current_branch_of_a_repository(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        crate::git::test_repo::git(repo.path(), &["switch", "-q", "-c", "topic"]);
        let (handle, workbench) = open_at(cx, repo.path().to_path_buf()).await;

        // 見つけて読み込むのはバックグラウンドで行う。
        wait_until(cx, handle, |cx, handle| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("branch").is_some()
            })
            .unwrap()
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("branch").label(), Some("topic"));
        })
        .unwrap();
        cx.update(|cx| {
            assert!(matches!(
                workbench.read(cx).git,
                super::GitIntegration::Repository { .. }
            ));
        });
    }

    #[gpui_kit::test]
    async fn a_directory_that_is_not_a_repository_has_no_branch_button(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (handle, workbench) = open_at(cx, dir.path().to_path_buf()).await;

        wait_until(cx, handle, |cx, _| {
            cx.update(|cx| matches!(workbench.read(cx).git, super::GitIntegration::None))
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("branch").is_none());
        })
        .unwrap();
    }

    /// 条件が成り立つまで、バックグラウンドの処理を進めながら待つ。
    #[track_caller]
    fn wait_until(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        mut done: impl FnMut(&mut TestAppContext, AnyWindowHandle) -> bool,
    ) {
        crate::test_wait::wait_until(cx, |cx| done(cx, handle));
    }

    fn has_banner(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            // 帯の div 自体は `test_support` を付けていないので、中の「信頼する」ボタンで見分ける。
            window.try_find("trust").is_some()
        })
        .unwrap()
    }

    /// 信頼を尋ねるダイアログを「制限モードで開く」で閉じる。
    fn dismiss_trust_dialog(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let cancel = window.find_by_label("制限モードで開く").bounds().center();
            window.pointer_down(cancel, MouseButton::Left, cx);
            window.pointer_up(cancel, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    #[gpui_kit::test]
    async fn an_untrusted_project_shows_the_banner_and_the_trust_dialog(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_with_trust(cx, repo.path().to_path_buf(), false).await;

        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            // 帯（中の「信頼する」ボタン）。
            assert!(window.try_find("trust").is_some());
            // 信頼を尋ねるダイアログ。
            assert!(window.try_find_by_label("制限モードで開く").is_some());
            assert!(window.try_find("ok").is_some());
            // 制限モードでは、リポジトリでもブランチのボタンは出ない。
            assert!(window.try_find("branch").is_none());
        })
        .unwrap();
        cx.update(|cx| {
            assert!(matches!(
                workbench.read(cx).git,
                super::GitIntegration::Restricted
            ));
            assert!(workbench.read(cx).language_servers.is_none());
            assert!(!TrustStore::is_trusted(repo.path(), cx));
        });
    }

    #[gpui_kit::test]
    async fn keeping_restricted_mode_from_the_dialog_leaves_the_project_untrusted(
        cx: &mut TestAppContext,
    ) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_with_trust(cx, repo.path().to_path_buf(), false).await;
        cx.run_until_parked();

        dismiss_trust_dialog(cx, handle);

        assert!(has_banner(cx, handle));
        cx.update(|cx| {
            assert!(!TrustStore::is_trusted(repo.path(), cx));
            assert!(matches!(
                workbench.read(cx).git,
                super::GitIntegration::Restricted
            ));
        });
    }

    #[gpui_kit::test]
    async fn clicking_trust_on_the_banner_records_trust_and_enables_git(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_with_trust(cx, repo.path().to_path_buf(), false).await;
        cx.run_until_parked();
        dismiss_trust_dialog(cx, handle);

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("trust", cx);
        })
        .unwrap();

        // Git の探索と読み込みはバックグラウンドで行う。
        wait_until(cx, handle, |cx, _| {
            cx.update(|cx| {
                matches!(
                    workbench.read(cx).git,
                    super::GitIntegration::Repository { .. }
                )
            })
        });

        assert!(!has_banner(cx, handle));
        cx.update(|cx| {
            assert!(TrustStore::is_trusted(repo.path(), cx));
            assert!(matches!(
                workbench.read(cx).git,
                super::GitIntegration::Repository { .. }
            ));
            assert!(workbench.read(cx).language_servers.is_some());
        });
    }

    #[gpui_kit::test]
    async fn revoking_trust_returns_to_restricted_mode(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_with_trust(cx, repo.path().to_path_buf(), true).await;
        wait_until(cx, handle, |cx, _| {
            cx.update(|cx| {
                matches!(
                    workbench.read(cx).git,
                    super::GitIntegration::Repository { .. }
                )
            })
        });
        assert!(!has_banner(cx, handle));

        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(crate::windows::RevokeTrust), cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert!(has_banner(cx, handle));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("branch").is_none());
        })
        .unwrap();
        cx.update(|cx| {
            assert!(!TrustStore::is_trusted(repo.path(), cx));
            assert!(matches!(
                workbench.read(cx).git,
                super::GitIntegration::Restricted
            ));
            assert!(workbench.read(cx).language_servers.is_none());
        });
    }

    #[gpui_kit::test]
    async fn the_status_bar_shows_downloads_until_they_finish(cx: &mut TestAppContext) {
        use crate::lsp::{DownloadProgress, Package};

        let dir = tempfile::tempdir().unwrap();
        let (handle, workbench) = open_with_trust(cx, dir.path().to_path_buf(), true).await;
        cx.run_until_parked();
        let set = |cx: &mut TestAppContext, package, progress| {
            cx.update(|cx| {
                let workbench = workbench.read(cx);
                let servers = workbench.language_servers.as_ref().unwrap().servers.clone();
                servers.update(cx, |servers, cx| {
                    servers.set_download_progress(package, progress, cx);
                });
            });
            cx.run_until_parked();
        };
        let shows = |cx: &mut TestAppContext, label: &str| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.try_find_by_label(label).is_some()
            })
            .unwrap()
        };

        let downloading = |percent| Some(DownloadProgress::Downloading(percent));
        set(cx, Package::PhpTasoLsp, downloading(None));
        assert!(shows(cx, "php-taso-lsp をダウンロード中"));
        set(cx, Package::PhpTasoLsp, downloading(Some(45)));
        set(cx, Package::Vtsls, Some(DownloadProgress::Installing));
        assert!(shows(cx, "php-taso-lsp をダウンロード中 45%"));
        assert!(shows(cx, "vtsls をインストール中"));

        set(cx, Package::PhpTasoLsp, None);
        assert!(!shows(cx, "php-taso-lsp をダウンロード中 45%"));
        assert!(shows(cx, "vtsls をインストール中"));

        // 信頼を取り消すと、言語サーバーごと手放す。
        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(crate::windows::RevokeTrust), cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(!shows(cx, "vtsls をインストール中"));
    }

    #[gpui_kit::test]
    async fn revoking_trust_closes_comparison_tabs_but_keeps_files(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let readme = repo.path().join("README.md");
        std::fs::write(&readme, "changed\n").unwrap();
        let (handle, workbench) = open_at(cx, repo.path().to_path_buf()).await;
        wait_until(cx, handle, |cx, _| {
            cx.update(|cx| match &workbench.read(cx).git {
                super::GitIntegration::Repository { state, .. } => !state
                    .read(cx)
                    .loaded()
                    .snapshot()
                    .changes()
                    .unstaged()
                    .is_empty(),
                _ => false,
            })
        });
        let (log, comparison) = cx.update(|cx| {
            let super::GitIntegration::Repository { state, log, .. } = &workbench.read(cx).git
            else {
                panic!("not a repository");
            };
            let file = state.read(cx).loaded().snapshot().changes().unstaged()[0].clone();
            let comparison = crate::git::Comparison::new(crate::git::Revisions::Unstaged, file);
            (log.clone(), comparison)
        });
        let file_tab = gpui_kit::ElementId::Name(format!("close:{}", readme.display()).into());
        let diff_tab = gpui_kit::ElementId::Name("close:diff:Unstaged:README.md".into());

        cx.update_window(handle, |_, window, cx| {
            let editor = workbench.read(cx).editor.clone();
            editor.update(cx, |editor, cx| editor.open(readme.clone(), window, cx));
        })
        .unwrap();
        wait_until(cx, handle, |cx, _| {
            cx.update(|cx| workbench.read(cx).editor.read(cx).editors().count() == 1)
        });
        // Git のツールウィンドウで選んだときと同じ知らせを出す。
        log.update(cx, |_, cx| {
            cx.emit(crate::git_log::GitLogEvent::Compare(comparison));
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(file_tab.clone()).is_some());
            assert!(window.try_find(diff_tab.clone()).is_some());
        })
        .unwrap();

        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(crate::windows::RevokeTrust), cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(file_tab.clone()).is_some());
            assert!(window.try_find(diff_tab.clone()).is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn saving_an_edited_file_reloads_the_uncommitted_changes(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let readme = repo.path().join("README.md");
        let (handle, workbench) = open_at(cx, repo.path().to_path_buf()).await;
        let unstaged = |cx: &mut TestAppContext| {
            cx.update(|cx| match &workbench.read(cx).git {
                super::GitIntegration::Repository { state, .. } => {
                    let state = state.read(cx);
                    let snapshot = state.loaded().snapshot();
                    (!state.is_loading() && !snapshot.commits().is_empty()).then(|| {
                        snapshot
                            .changes()
                            .unstaged()
                            .iter()
                            .map(|file| file.path().to_owned())
                            .collect::<Vec<_>>()
                    })
                }
                _ => None,
            })
        };
        wait_until(cx, handle, |cx, _| unstaged(cx).is_some());
        cx.update_window(handle, |_, window, cx| {
            let editor = workbench.read(cx).editor.clone();
            editor.update(cx, |editor, cx| editor.open(readme.clone(), window, cx));
        })
        .unwrap();
        wait_until(cx, handle, |cx, _| {
            cx.update(|cx| workbench.read(cx).editor.read(cx).editors().count() == 1)
        });
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input("edited", cx);
        })
        .unwrap();
        cx.run_until_parked();
        // 保存するまでは、読み込んだ様子は変わらない。
        assert_eq!(unstaged(cx), Some(Vec::new()));

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_action(Box::new(crate::editor_tabs::Save), cx);
        })
        .unwrap();
        wait_until(cx, handle, |cx, _| {
            unstaged(cx).is_some_and(|files| !files.is_empty())
        });

        assert_eq!(unstaged(cx), Some(vec!["README.md".to_owned()]));
    }

    // ---- ⌘W（実際のキー割り当てとキー入力を通す） ----

    const CLOSE_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    };

    /// ターミナルの中で閉じるキー。Ctrl だけの組み合わせはシェルが使う。
    const TERMINAL_CLOSE_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-shift-w"
    };

    /// `main` と同じ順でキー割り当てを入れ、信頼した一時ディレクトリをプロジェクトとして開く。
    /// ファイル `a.txt`・`b.txt` を作り、プロジェクトのウィンドウとその `Workbench` を返す。
    fn open_project_window(
        cx: &mut TestAppContext,
        root: &std::path::Path,
    ) -> (AnyWindowHandle, Entity<Workbench>) {
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::write(root.join("b.txt"), "b").unwrap();
        let root = root.canonicalize().unwrap();
        cx.update(gpui_kit::init);
        cx.update(crate::keymap::init);
        cx.update(|cx| crate::recent_projects::RecentProjectsStore::init_with_file(None, cx));
        cx.update(|cx| TrustStore::init_with_file(None, cx));
        cx.update(|cx| crate::window_state::WindowStateStore::init_with_file(None, cx));
        cx.update(|cx| PaneStateStore::init_with_file(None, cx));
        cx.update(|cx| SessionStore::init_with_file(None, cx));
        cx.update(|cx| ExclusionStore::init_with_file(None, cx));
        cx.update(|cx| CommitPanelStore::init_with_file(None, cx));
        cx.update(|cx| crate::github::GithubStore::init_with_file(None, cx));
        cx.update(|cx| crate::test_runs::places::TestPlaceStore::init_with_file(None, cx));
        cx.update(|cx| crate::file_tree::SplitDirsStore::init_with_file(None, cx));
        cx.update(|cx| RunConfigurationStore::init_with_file(None, cx));
        cx.update(|cx| crate::debugger::BreakpointStore::init_with_file(None, cx));
        cx.update(|cx| crate::bookmarks::BookmarkStore::init_with_file(None, cx));
        cx.update(|cx| crate::windows::init(Program::login_shell(), cx));
        // 信頼の確認ダイアログが開いていると、キーはダイアログが受ける。
        cx.update(|cx| TrustStore::trust(root.clone(), cx));
        cx.update(|cx| crate::windows::open_project(&root, cx))
            .unwrap();
        cx.run_until_parked();
        let handle = cx.update(|cx| cx.windows())[0];
        // ルートのビュー（gpui-kit の `Root`）の中身が `Workbench`。
        let workbench = cx.update(|cx| {
            let root = handle
                .downcast::<gpui_kit::base::Root>()
                .expect("root view")
                .entity(cx)
                .expect("root entity");
            root.read(cx)
                .view()
                .clone()
                .downcast::<Workbench>()
                .expect("workbench")
        });
        (handle, workbench)
    }

    fn tab_names(cx: &mut TestAppContext, workbench: &Entity<Workbench>) -> Vec<String> {
        cx.read(|cx| {
            let editor = workbench.read(cx).editor.clone();
            editor
                .read(cx)
                .editors()
                .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        })
    }

    /// 2 つのファイルを順に開く（読み込みはバックグラウンドなので、2 つ揃うまで待つ）。
    fn open_two_files(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        workbench: &Entity<Workbench>,
        root: &std::path::Path,
    ) {
        let root = root.canonicalize().unwrap();
        for name in ["a.txt", "b.txt"] {
            let path = root.join(name);
            cx.update_window(handle, |_, window, cx| {
                workbench
                    .read(cx)
                    .editor
                    .clone()
                    .update(cx, |editor, cx| editor.open(path, window, cx));
            })
            .unwrap();
            let count = if name == "a.txt" { 1 } else { 2 };
            wait_until(cx, handle, |cx, _| tab_names(cx, workbench).len() == count);
        }
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
        assert_eq!(tab_names(cx, workbench).len(), 2);
    }

    #[gpui_kit::test]
    fn removing_an_open_file_in_the_tree_moves_only_the_focus_of_the_editor(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (handle, workbench) = open_project_window(cx, &root);
        open_two_files(cx, handle, &workbench, &root);
        let (tree, editor) = cx.update(|cx| {
            let workbench = workbench.read(cx);
            (workbench.file_tree.clone(), workbench.editor.clone())
        });
        let is_focused = |cx: &mut TestAppContext, focus: gpui_kit::FocusHandle| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                focus.contains_focused(window, cx)
            })
            .unwrap()
        };
        let tree_focus = cx.update(|cx| gpui_kit::Focusable::focus_handle(tree.read(cx), cx));
        let editor_focus = cx.update(|cx| gpui_kit::Focusable::focus_handle(editor.read(cx), cx));
        let remove = |cx: &mut TestAppContext, name: &str| {
            let event = crate::file_tree::FileTreeEvent::Removed(root.join(name));
            tree.update(cx, |_, cx| cx.emit(event));
            cx.run_until_parked();
        };

        assert!(is_focused(cx, editor_focus.clone()));
        remove(cx, "b.txt");
        assert!(is_focused(cx, editor_focus));

        cx.update_window(handle, |_, window, cx| tree_focus.focus(window, cx))
            .unwrap();
        assert!(is_focused(cx, tree_focus.clone()));
        remove(cx, "a.txt");
        assert_eq!(tab_names(cx, &workbench), [] as [String; 0]);
        assert!(is_focused(cx, tree_focus));
    }

    /// 閉じた後に残っているタブの名前（ウィンドウが閉じていたら `None`）。
    fn remaining_tabs(
        cx: &mut TestAppContext,
        workbench: &Entity<Workbench>,
    ) -> Option<Vec<String>> {
        cx.run_until_parked();
        (!cx.update(|cx| cx.windows()).is_empty()).then(|| tab_names(cx, workbench))
    }

    fn terminal_state(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        workbench: &Entity<Workbench>,
    ) -> (bool, bool) {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let workbench = workbench.read(cx);
            (
                workbench.layout.is_open(ToolWindow::Terminal),
                workbench.terminal.read(cx).contains_focus(window, cx),
            )
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn toggle_terminal_opens_and_focuses_it_then_close_keys_follow_the_focus(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let (handle, workbench) = open_project_window(cx, temp.path());
        open_two_files(cx, handle, &workbench, temp.path());
        assert_eq!(terminal_state(cx, handle, &workbench), (false, false));

        // 開いて、ターミナルにフォーカスを移す。
        cx.simulate_keystrokes(handle, "alt-f12");
        assert_eq!(terminal_state(cx, handle, &workbench), (true, true));

        // ターミナルの中では、閉じるキーはターミナルのタブに効く。最後のタブが閉じたら
        // パネルも閉じる。エディタのタブは残る。
        cx.simulate_keystrokes(handle, TERMINAL_CLOSE_KEY);
        assert_eq!(terminal_state(cx, handle, &workbench), (false, false));
        assert_eq!(tab_names(cx, &workbench), ["a.txt", "b.txt"]);

        // フォーカスはエディタに戻るので、次の閉じるキーはエディタのタブに効く。
        cx.simulate_keystrokes(handle, CLOSE_KEY);
        assert_eq!(
            remaining_tabs(cx, &workbench),
            Some(vec!["a.txt".to_owned()])
        );

        // 開いてフォーカスのあるターミナルは、同じキーで閉じる。
        cx.simulate_keystrokes(handle, "alt-f12");
        assert_eq!(terminal_state(cx, handle, &workbench), (true, true));
        cx.simulate_keystrokes(handle, "alt-f12");
        assert_eq!(terminal_state(cx, handle, &workbench), (false, false));
    }

    #[gpui_kit::test]
    fn close_shortcut_closes_only_the_active_tab_when_the_workbench_is_focused(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let (handle, workbench) = open_project_window(cx, temp.path());
        open_two_files(cx, handle, &workbench, temp.path());
        // ワークベンチのルートにフォーカスを置く（エディタの外）。
        cx.update_window(handle, |_, window, cx| {
            let focus = workbench.read(cx).focus_handle.clone();
            window.focus(&focus, cx);
        })
        .unwrap();

        cx.simulate_keystrokes(handle, CLOSE_KEY);

        // 前面（最後に開いた b.txt）だけが閉じ、ウィンドウは残る。
        assert_eq!(
            remaining_tabs(cx, &workbench),
            Some(vec!["a.txt".to_owned()])
        );
        assert_eq!(cx.update(|cx| cx.windows()).len(), 1);
    }

    /// `side` で開いているツールウィンドウの、見出しか、中身の下のほうの何もない所をクリックする。
    fn click_dock(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        side: DockSide,
        on_header: bool,
    ) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let (id, inside) = match side {
                DockSide::Left => ("resize-left", point(px(-40.), px(0.))),
                DockSide::Right => ("resize-right", point(px(40.), px(0.))),
                DockSide::Bottom => ("resize-bottom", point(px(0.), px(0.))),
            };
            let border = window.find(id).bounds();
            let at = match (side, on_header) {
                (DockSide::Bottom, true) => point(border.center().x, border.bottom() + px(12.)),
                (DockSide::Bottom, false) => {
                    point(border.center().x, window.viewport_size().height - px(60.))
                }
                (_, true) => point(border.center().x + inside.x, border.top() + px(16.)),
                (_, false) => point(border.center().x + inside.x, border.bottom() - px(20.)),
            };
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// 中身が空のものも含めて、クリックするだけで閉じるキーが効く。
    #[gpui_kit::test]
    fn close_shortcut_closes_any_clicked_tool_window_in_every_scheme(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(|cx| Settings::init_with_file(None, cx));
        let temp = tempfile::tempdir().unwrap();
        let (handle, workbench) = open_project_window(cx, temp.path());
        open_two_files(cx, handle, &workbench, temp.path());
        wait_until(cx, handle, |cx, _| {
            cx.read(|cx| matches!(workbench.read(cx).git, super::GitIntegration::None))
        });
        for scheme in KeymapScheme::ALL {
            cx.update(|cx| Settings::set_keymap(scheme, cx));
            cx.run_until_parked();
            for (tool, side) in ToolWindow::DEFAULT_PLACEMENT {
                for on_header in [true, false] {
                    // 中身のクリックで受けるのはシェルなので、ターミナルは別のテストで確かめる。
                    if tool == ToolWindow::Terminal {
                        continue;
                    }
                    cx.update_window(handle, |_, window, cx| {
                        window.render_frame(cx);
                        workbench.update(cx, |workbench, cx| {
                            if !workbench.layout.is_open(tool) {
                                workbench.toggle_tool(tool, window, cx);
                            }
                            workbench.focus_editor(window, cx);
                        });
                    })
                    .unwrap();
                    click_dock(cx, handle, side, on_header);

                    cx.simulate_keystrokes(handle, CLOSE_KEY);
                    cx.run_until_parked();

                    let case = format!("{tool:?} {scheme:?} 見出し: {on_header}");
                    assert!(
                        !cx.read(|cx| workbench.read(cx).layout.is_open(tool)),
                        "{case}"
                    );
                    assert_eq!(tab_names(cx, &workbench), ["a.txt", "b.txt"], "{case}");
                    let in_editor = cx.update_window(handle, |_, window, cx| {
                        window.render_frame(cx);
                        let editor = workbench.read(cx).editor.clone();
                        gpui_kit::Focusable::focus_handle(editor.read(cx), cx)
                            .contains_focused(window, cx)
                    });
                    assert!(in_editor.unwrap(), "{case}");
                }
            }
        }

        // フォーカスはエディタに戻っているので、次の閉じるキーは前面のタブを閉じる。
        cx.simulate_keystrokes(handle, CLOSE_KEY);
        assert_eq!(
            remaining_tabs(cx, &workbench),
            Some(vec!["a.txt".to_owned()])
        );
    }

    #[gpui_kit::test]
    fn clicking_the_terminal_header_focuses_the_shell(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let temp = tempfile::tempdir().unwrap();
        let (handle, workbench) = open_project_window(cx, temp.path());
        cx.simulate_keystrokes(handle, "alt-f12");
        cx.update_window(handle, |_, window, cx| {
            workbench.read(cx).focus_handle.clone().focus(window, cx);
        })
        .unwrap();
        assert_eq!(terminal_state(cx, handle, &workbench), (true, false));

        click_dock(cx, handle, DockSide::Bottom, true);

        assert_eq!(terminal_state(cx, handle, &workbench), (true, true));
        cx.simulate_keystrokes(handle, TERMINAL_CLOSE_KEY);
        assert_eq!(terminal_state(cx, handle, &workbench), (false, false));
    }

    #[gpui_kit::test]
    fn close_shortcut_closes_only_the_active_tab_when_the_editor_is_focused(
        cx: &mut TestAppContext,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let (handle, workbench) = open_project_window(cx, temp.path());
        open_two_files(cx, handle, &workbench, temp.path());
        cx.update_window(handle, |_, window, cx| {
            let editor = workbench.read(cx).editor.clone();
            let focus = gpui_kit::Focusable::focus_handle(editor.read(cx), cx);
            window.focus(&focus, cx);
        })
        .unwrap();

        cx.simulate_keystrokes(handle, CLOSE_KEY);

        assert_eq!(
            remaining_tabs(cx, &workbench),
            Some(vec!["a.txt".to_owned()])
        );
    }

    #[gpui_kit::test]
    fn close_shortcut_closes_the_project_window_when_no_tab_is_open(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let (handle, _workbench) = open_project_window(cx, temp.path());

        cx.simulate_keystrokes(handle, CLOSE_KEY);

        // 最後のプロジェクトが閉じたので、ウェルカム画面に戻る（プロジェクトのウィンドウは残らない）。
        cx.run_until_parked();
        let all = cx.update(|cx| cx.windows());
        assert_eq!(all.len(), 1);
        assert!(all[0].downcast::<gpui_kit::base::Root>().is_some());
        let welcome_open = cx.update_window(all[0], |_, window, cx| {
            window.render_frame(cx);
            window.try_find("open-project").is_some()
        });
        assert!(welcome_open.unwrap());
    }

    // ---- ファイルツリーの Git の状態と、開いているファイルの表示 ----

    fn tree_row_id(path: &std::path::Path) -> gpui_kit::ElementId {
        gpui_kit::ElementId::Name(path.to_string_lossy().into_owned().into())
    }

    /// `path` の行の、読み上げ用の名前と選択の有無が `done` を満たすまで待つ。
    #[track_caller]
    fn wait_for_row(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        path: &std::path::Path,
        done: impl Fn(&str, Option<bool>) -> bool,
    ) {
        wait_until(cx, handle, |cx, handle| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find(tree_row_id(path))
                    .is_some_and(|row| done(row.label().unwrap_or_default(), row.selected()))
            })
            .unwrap()
        });
    }

    #[gpui_kit::test]
    async fn the_tree_shows_git_status_until_trust_is_revoked(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let readme = repo.path().join("README.md");
        std::fs::write(&readme, "changed\n").unwrap();
        let (handle, _workbench) = open_at(cx, repo.path().to_path_buf()).await;

        wait_for_row(cx, handle, &readme, |label, _| {
            label == "README.md、変更・未ステージ"
        });

        cx.update_window(handle, |_, window, cx| {
            window.dispatch_action(Box::new(crate::windows::RevokeTrust), cx);
        })
        .unwrap();

        wait_for_row(cx, handle, &readme, |label, _| label == "README.md");
    }

    /// `render_frame` はパネルの描画の使い回しを無効にするので、使わずに確かめる。
    #[gpui_kit::test]
    async fn panels_follow_git_without_redrawing_the_whole_window(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let readme = repo.path().join("README.md");
        let (handle, workbench) = open_at(cx, repo.path().to_path_buf()).await;
        wait_for_row(cx, handle, &readme, |label, _| label == "README.md");
        let state = cx.read(|cx| match &workbench.read(cx).git {
            super::GitIntegration::Repository { state, .. } => state.clone(),
            _ => panic!("Git を使えるはず"),
        });
        crate::test_wait::wait_until(cx, |cx| cx.read(|cx| !state.read(cx).is_loading()));

        std::fs::write(&readme, "changed\n").unwrap();
        crate::git::test_repo::git(repo.path(), &["branch", "just-made"]);
        state.update(cx, super::GitState::refresh);

        crate::test_wait::wait_until(cx, |cx| {
            cx.update_window(handle, |_, window, _| {
                let row = window.try_find(tree_row_id(&readme));
                row.is_some_and(|row| row.label() == Some("README.md、変更・未ステージ"))
                    && window
                        .elements()
                        .iter()
                        .any(|element| element.label() == Some("just-made"))
            })
            .unwrap()
        });
    }

    #[gpui_kit::test]
    async fn select_open_file_reveals_the_front_file_in_the_tree(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let path = dir.path().join("sub/deep.txt");
        std::fs::write(&path, "x").unwrap();
        let (handle, workbench) = open_at(cx, dir.path().to_path_buf()).await;
        cx.update_window(handle, |_, window, cx| {
            let editor = workbench.read(cx).editor.clone();
            editor.update(cx, |editor, cx| editor.open(path.clone(), window, cx));
        })
        .unwrap();
        wait_until(cx, handle, |cx, _| {
            cx.read(|cx| workbench.read(cx).editor.read(cx).active_path().is_some())
        });
        // ツリーを閉じていても、開いて見せる。
        cx.update(|cx| {
            workbench.update(cx, |workbench, _| {
                workbench.layout.toggle(ToolWindow::Project);
            });
        });

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.dispatch_action(Box::new(crate::windows::SelectOpenFile), cx);
        })
        .unwrap();

        wait_for_row(cx, handle, &path, |_, selected| selected == Some(true));
    }

    #[gpui_kit::test]
    async fn showing_a_history_from_the_tree_opens_the_git_tool_window(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_at(cx, repo.path().to_path_buf()).await;
        wait_until(cx, handle, |cx, _| {
            cx.read(|cx| {
                matches!(
                    workbench.read(cx).git,
                    super::GitIntegration::Repository { .. }
                )
            })
        });
        // 閉じた状態から始める。
        cx.update(|cx| {
            workbench.update(cx, |workbench, _| {
                if workbench.layout.is_open(ToolWindow::Git) {
                    workbench.layout.toggle(ToolWindow::Git);
                }
            });
        });
        let show = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, _, cx| {
                let tree = workbench.read(cx).file_tree.clone();
                tree.update(cx, |_, cx| {
                    let target = crate::git::HistoryTarget::new("README.md", false);
                    cx.emit(crate::file_tree::FileTreeEvent::ShowHistory(target));
                });
            })
            .unwrap();
            cx.run_until_parked();
        };
        let history_is_shown = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("close-history").is_some()
                    && window.try_find_by_label("Initial commit").is_some()
            })
            .unwrap()
        };

        show(cx);
        wait_until(cx, handle, |cx, _| history_is_shown(cx));

        cx.read(|cx| assert!(workbench.read(cx).layout.is_open(ToolWindow::Git)));
        assert!(history_is_shown(cx));

        // 開いているときにもう一度頼んでも、閉じない。
        show(cx);
        cx.read(|cx| assert!(workbench.read(cx).layout.is_open(ToolWindow::Git)));
    }

    // ---- Git のツールウィンドウの ⌘W ----

    /// 一時リポジトリをプロジェクトとして開き、Git が見つかるまで待つ。
    fn open_repository_window(
        cx: &mut TestAppContext,
        root: &std::path::Path,
    ) -> (AnyWindowHandle, Entity<Workbench>) {
        let (handle, workbench) = open_project_window(cx, root);
        wait_until(cx, handle, |cx, _| {
            cx.read(|cx| {
                matches!(
                    workbench.read(cx).git,
                    super::GitIntegration::Repository { .. }
                )
            })
        });
        (handle, workbench)
    }

    fn focus_git(cx: &mut TestAppContext, handle: AnyWindowHandle, workbench: &Entity<Workbench>) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let focus = match &workbench.read(cx).git {
                super::GitIntegration::Repository { log, .. } => {
                    gpui_kit::Focusable::focus_handle(log.read(cx), cx)
                }
                _ => panic!("リポジトリではありません"),
            };
            window.focus(&focus, cx);
            window.render_frame(cx);
        })
        .unwrap();
    }

    fn git_is_open(cx: &mut TestAppContext, workbench: &Entity<Workbench>) -> bool {
        cx.run_until_parked();
        cx.read(|cx| workbench.read(cx).layout.is_open(ToolWindow::Git))
    }

    #[gpui_kit::test]
    fn close_shortcut_closes_only_the_git_tool_window_when_it_is_focused(cx: &mut TestAppContext) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_repository_window(cx, repo.path());
        open_two_files(cx, handle, &workbench, repo.path());
        assert!(git_is_open(cx, &workbench));
        focus_git(cx, handle, &workbench);

        cx.simulate_keystrokes(handle, CLOSE_KEY);

        assert_eq!(
            remaining_tabs(cx, &workbench),
            Some(vec!["a.txt".to_owned(), "b.txt".to_owned()])
        );
        assert!(!git_is_open(cx, &workbench));

        // フォーカスはエディタに戻るので、次の閉じるキーは前面のタブを閉じる。
        cx.simulate_keystrokes(handle, CLOSE_KEY);
        assert_eq!(
            remaining_tabs(cx, &workbench),
            Some(vec!["a.txt".to_owned()])
        );
    }

    #[gpui_kit::test]
    fn close_shortcut_on_the_git_tool_window_keeps_a_project_window_without_tabs(
        cx: &mut TestAppContext,
    ) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_repository_window(cx, repo.path());
        assert!(git_is_open(cx, &workbench));
        focus_git(cx, handle, &workbench);

        cx.simulate_keystrokes(handle, CLOSE_KEY);

        assert!(!git_is_open(cx, &workbench));
        // ウェルカム画面に置き換わらず、同じプロジェクトのウィンドウが残る。
        assert_eq!(cx.update(|cx| cx.windows()), [handle]);
    }

    #[gpui_kit::test]
    fn close_shortcut_in_the_editor_closes_the_tab_and_keeps_the_git_tool_window(
        cx: &mut TestAppContext,
    ) {
        let repo = crate::git::test_repo::init();
        let (handle, workbench) = open_repository_window(cx, repo.path());
        open_two_files(cx, handle, &workbench, repo.path());
        assert!(git_is_open(cx, &workbench));
        cx.update_window(handle, |_, window, cx| {
            let editor = workbench.read(cx).editor.clone();
            let focus = gpui_kit::Focusable::focus_handle(editor.read(cx), cx);
            window.focus(&focus, cx);
        })
        .unwrap();

        cx.simulate_keystrokes(handle, CLOSE_KEY);

        assert_eq!(
            remaining_tabs(cx, &workbench),
            Some(vec!["a.txt".to_owned()])
        );
        assert!(git_is_open(cx, &workbench));
    }

    /// ウィンドウのプロジェクトの Git の状態。
    pub(crate) fn git_state(
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) -> Entity<super::GitState> {
        let root = window
            .root::<gpui_kit::base::Root>()
            .flatten()
            .expect("window root");
        let workbench = root
            .read(cx)
            .view()
            .clone()
            .downcast::<Workbench>()
            .expect("workbench");
        workbench.read(cx).git_state().expect("Git").clone()
    }

    /// `handle` のプロジェクトのウィンドウの言語サーバー。E2E がサーバーを偽のものに替える。
    pub(crate) fn language_servers(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
    ) -> Entity<crate::lsp::LanguageServers> {
        let workbench = workbench(cx, handle);
        cx.read(|cx| {
            let language = workbench.read(cx).language_servers.as_ref();
            language.expect("信頼したプロジェクト").servers.clone()
        })
    }

    /// `handle` のプロジェクトのウィンドウのエディタ。
    pub(crate) fn editor_tabs(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
    ) -> Entity<crate::editor_tabs::EditorTabs> {
        let workbench = workbench(cx, handle);
        cx.read(|cx| workbench.read(cx).editor.clone())
    }

    fn workbench(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Entity<Workbench> {
        cx.update_window(handle, |root, _, cx| {
            let root = root
                .downcast::<gpui_kit::base::Root>()
                .expect("window root");
            root.read(cx)
                .view()
                .clone()
                .downcast::<Workbench>()
                .expect("workbench")
        })
        .expect("window is open")
    }
}

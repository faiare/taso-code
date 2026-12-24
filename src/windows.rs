//! アプリのウィンドウ（ウェルカム画面・プロジェクト・単体のファイル）の開閉と、それを呼ぶメニュー・
//! ショートカット。
//!
//! - プロジェクトかファイルを開くとウェルカム画面を閉じ、最後のウィンドウを閉じるとウェルカム画面に戻る。
//! - 何も開かずにウェルカム画面を閉じると、アプリを終える。
//! - メニューやショートカットで終了を選んだときは、ウィンドウの状態にかかわらずそのまま終える。

mod dock_menu;
mod files;
mod open_paths;
mod placement;
mod registry;
mod settings_window;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, DisplayId, Entity, Global, KeyBinding, Menu, MenuItem,
    PathPromptOptions, SharedString, Size, Task, TaskExt as _, TitlebarOptions, WeakEntity, Window,
    WindowId, WindowOptions, actions, px, size,
};

use gpui_kit::component::TitleBar;
use gpui_kit::component::input::{GoToDefinition, ShowCompletions, ShowHover, ToggleCodeActions};

use crate::app_data::home_dir;
use crate::appearance;
use crate::command_line_tool;
use crate::editor_tabs::{
    CloseTab, CompleteStatement, DeleteLine, DuplicateLine, EditorTabs, ExpandSelection,
    FindUsages, GoBack, GoForward, GoToLine, JoinLines, MoveLineDown, MoveLineUp, ReformatCode,
    RenameSymbol, ShrinkSelection, StartNewLine, StartNewLineBefore, ToggleBlockComment,
    ToggleCase, ToggleLineComment, TogglePreview,
};
use crate::file_window::{self, FileWindow};
use crate::lsp::LanguageServers;
use crate::notifications::Notice;
use crate::recent_projects::RecentProjectsStore;
use crate::settings::{self, Settings};
use crate::terminal::Program;
use crate::unsaved_dialog;
use crate::welcome::{self, Welcome};
use crate::window_state::{SavedFileWindow, SavedWindow, WindowStateStore};
use crate::workbench::{self, Workbench};
pub use open_paths::{launch, open_paths};
use placement::{OpenWindow, WindowSizes};
use registry::{AfterClose, WindowRegistry};

actions!(
    taso_code,
    [
        /// ディレクトリを選んでプロジェクトとして開く。
        OpenProject,
        /// ファイルを選んで、プロジェクトを開かずに編集する。
        OpenFiles,
        /// ターミナルから開くコマンド `taso` を入れる。
        InstallCommandLineTool,
        /// プロジェクトを閉じる。プロジェクトのウィンドウが受ける。
        CloseProject,
        /// ウィンドウを閉じる。それぞれのウィンドウのビューが受ける。
        CloseWindow,
        /// 設定の画面を開く。
        OpenSettings,
        /// アプリを終える。
        Quit,
        /// 開いているプロジェクトの信頼を取り消して、制限モードに戻す。プロジェクトのウィンドウが受ける。
        RevokeTrust,
        /// 開いているプロジェクトの言語サーバーを起動し直して、索引を作り直す。プロジェクトの
        /// ウィンドウが受ける。
        ClearProjectIndexes,
        /// 残っている索引をすべて消し、開いているすべてのプロジェクトの索引を作り直す。
        /// プロジェクトのウィンドウが受ける。
        ClearAllIndexes,
        /// ターミナルを開いてフォーカスを移す。フォーカスがターミナルにあれば閉じる。
        /// プロジェクトのウィンドウが受ける。
        ToggleTerminal,
        /// 前面のタブのファイルを、ファイルツリーで選んで見せる。プロジェクトのウィンドウが受ける。
        SelectOpenFile,
        /// ファイルツリーを開いてフォーカスを移す。フォーカスがあれば閉じる。
        /// プロジェクトのウィンドウが受ける。
        ToggleProject,
        /// Git のツールウィンドウを開いてフォーカスを移す。フォーカスがあれば閉じる。
        /// プロジェクトのウィンドウが受ける。
        ToggleGit,
        /// ファイル・シンボル・操作を探す。プロジェクトのウィンドウが受ける。
        SearchEverywhere,
        /// プロジェクトのファイルの中身を探す。
        FindInFiles,
        /// プロジェクトのファイルの中身を探して置き換える。
        ReplaceInFiles,
        /// 最近のファイルを選んで開く。プロジェクトのウィンドウが受ける。
        RecentFiles,
        /// 選んでいる実行の構成を動かす。実行のツールウィンドウにフォーカスがあれば、その前面の
        /// タブを動かし直す。
        RunConfigured,
        /// 選んでいる実行の構成を止める。実行のツールウィンドウにフォーカスがあれば、その前面の
        /// タブを止める。
        StopRunning,
        /// 実行の構成を編集するダイアログを開く。プロジェクトのウィンドウが受ける。
        EditRunConfigurations
    ]
);

pub const APP_NAME: &str = "Taso Code";

const WELCOME_SIZES: WindowSizes = WindowSizes {
    initial: size(px(720.), px(480.)),
    min: size(px(480.), px(360.)),
};

const PROJECT_SIZES: WindowSizes = WindowSizes {
    initial: size(px(1200.), px(800.)),
    min: size(px(640.), px(400.)),
};

struct Windows {
    registry: WindowRegistry,
    /// エディタのあるウィンドウのビュー。終了の前に未保存の変更を確かめるのに使う。
    views: HashMap<WindowId, EditorWindow>,
    /// 開いているウェルカム画面のビュー。開けなかったプロジェクトを知らせるのに使う。
    welcome: Option<WeakEntity<Welcome>>,
    /// 設定のウィンドウ。
    settings: settings_window::State,
    /// プロジェクトのターミナルで動かすシェル。
    shell: Program,
}

impl Global for Windows {}

/// エディタのあるウィンドウのビュー。
#[derive(Clone)]
enum EditorWindow {
    Project(WeakEntity<Workbench>),
    Files(WeakEntity<FileWindow>),
}

impl EditorWindow {
    fn editor(&self, cx: &App) -> Option<Entity<EditorTabs>> {
        match self {
            Self::Project(view) => Some(view.upgrade()?.read(cx).editor().clone()),
            Self::Files(view) => Some(view.upgrade()?.read(cx).editor().clone()),
        }
    }

    fn show_notice(&self, notice: Notice, window: &mut Window, cx: &mut App) {
        match self {
            Self::Project(view) => {
                view.update(cx, |view, cx| view.show_notice(notice, window, cx))
                    .ok();
            }
            Self::Files(_) => notice.show_toast(window, cx),
        }
    }
}

fn registry(cx: &mut App) -> &mut WindowRegistry {
    &mut cx.global_mut::<Windows>().registry
}

/// プロジェクトのターミナルでは `shell` を動かす。
pub fn init(shell: Program, cx: &mut App) {
    cx.set_global(Windows {
        registry: WindowRegistry::default(),
        views: HashMap::new(),
        welcome: None,
        settings: settings_window::State::Closed,
        shell,
    });
    bind_keys(cx);
    open_paths::init(cx);
    cx.on_action(|_: &OpenProject, cx| prompt_for_project(cx));
    cx.on_action(|_: &OpenFiles, cx| prompt_for_files(cx));
    cx.on_action(|_: &InstallCommandLineTool, cx| cx.defer(install_command_line_tool));
    cx.on_action(|_: &OpenSettings, cx| cx.defer(settings_window::open));
    // アクションはウィンドウの更新の中で届き、その間はそのウィンドウを読み書きできない。
    // 確認を出すのも保存するのも、更新が終わってから行う。
    cx.on_action(|_: &Quit, cx| cx.defer(save_and_quit));
    cx.set_menus(menus());

    dock_menu::init(cx);

    // Dock やログアウトからの終了は、`Quit` を通らずにここへ届く。閉じていくウィンドウに反応せず、
    // 待っている自動保存も済ませる。`Quit` を通っていれば、確かめた後に残る変更は書かない。
    cx.on_app_quit(|cx| {
        if !registry(cx).is_quitting() {
            for view in cx.global::<Windows>().views.values() {
                if let Some(editor) = view.editor(cx) {
                    editor.read(cx).flush_now(cx);
                }
            }
        }
        registry(cx).start_quitting();
        async {}
    })
    .detach();
    cx.on_window_closed(|cx, window| {
        cx.global_mut::<Windows>().views.remove(&window);
        settings_window::closed(window, cx);
        after_close(window, cx);
    })
    .detach();
}

/// メニューバーの中身。
fn menus() -> [Menu; 8] {
    [
        Menu::new(APP_NAME).items([
            MenuItem::action("設定…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action(format!("{APP_NAME} を終了"), Quit),
        ]),
        Menu::new("ファイル").items([
            MenuItem::action("開く…", OpenProject),
            MenuItem::action("ファイルを開く…", OpenFiles),
            MenuItem::separator(),
            MenuItem::action("プロジェクトを閉じる", CloseProject),
            MenuItem::action("ウィンドウを閉じる", CloseWindow),
            MenuItem::separator(),
            MenuItem::action("このプロジェクトの信頼を取り消す", RevokeTrust),
            MenuItem::separator(),
            MenuItem::action(
                "このプロジェクトの索引を消して作り直す",
                ClearProjectIndexes,
            ),
            MenuItem::action("すべての索引を消す…", ClearAllIndexes),
        ]),
        view_menu(),
        Menu::new("移動").items([
            MenuItem::action("どこでも検索", SearchEverywhere),
            MenuItem::action("ファイルの中身を検索", FindInFiles),
            MenuItem::action("ファイルの中身を置換", ReplaceInFiles),
            MenuItem::action("最近のファイル", RecentFiles),
            MenuItem::separator(),
            MenuItem::action("戻る", GoBack),
            MenuItem::action("進む", GoForward),
            MenuItem::separator(),
            MenuItem::action("宣言へ移動", GoToDefinition),
            MenuItem::action("使用箇所を検索", FindUsages),
            MenuItem::action("行へ移動…", GoToLine),
        ]),
        Menu::new("コード").items([
            MenuItem::action("ステートメントを補完", CompleteStatement),
            MenuItem::action("候補を表示", ShowCompletions),
            MenuItem::action("説明を表示", ShowHover),
            MenuItem::action("修正や変換の候補を表示", ToggleCodeActions),
            MenuItem::separator(),
            MenuItem::action("コードを整形", ReformatCode),
            MenuItem::separator(),
            MenuItem::action("行コメントの切り替え", ToggleLineComment),
            MenuItem::action("ブロックコメントの切り替え", ToggleBlockComment),
            MenuItem::separator(),
            MenuItem::action("行を複製", DuplicateLine),
            MenuItem::action("行を削除", DeleteLine),
            MenuItem::action("行を上へ移動", MoveLineUp),
            MenuItem::action("行を下へ移動", MoveLineDown),
            MenuItem::action("行を連結", JoinLines),
            MenuItem::action("下に新しい行", StartNewLine),
            MenuItem::action("上に新しい行", StartNewLineBefore),
            MenuItem::action("大文字・小文字の切り替え", ToggleCase),
            MenuItem::separator(),
            MenuItem::action("選択範囲を拡張", ExpandSelection),
            MenuItem::action("選択範囲を縮小", ShrinkSelection),
        ]),
        Menu::new("リファクタリング").items([MenuItem::action("名前を変更…", RenameSymbol)]),
        Menu::new("実行").items([
            MenuItem::action("実行", RunConfigured),
            MenuItem::action("停止", StopRunning),
            MenuItem::separator(),
            MenuItem::action("実行の構成を編集…", EditRunConfigurations),
        ]),
        Menu::new("ツール").items([MenuItem::action(
            "コマンドラインツールを入れる…",
            InstallCommandLineTool,
        )]),
    ]
}

fn view_menu() -> Menu {
    Menu::new("表示").items([
        MenuItem::action("開いているファイルをツリーで表示", SelectOpenFile),
        MenuItem::action(
            "マークダウンのエディタとプレビューの切り替え",
            TogglePreview,
        ),
        MenuItem::separator(),
        MenuItem::action("プロジェクト", ToggleProject),
        MenuItem::action("Git", ToggleGit),
        MenuItem::action("ターミナル", ToggleTerminal),
    ])
}

fn bind_keys(cx: &mut App) {
    // macOS は Command、ほかは Control を修飾キーにする。
    let (open, close, open_settings, quit) = if cfg!(target_os = "macos") {
        ("cmd-o", "cmd-w", "cmd-,", "cmd-q")
    } else {
        ("ctrl-o", "ctrl-w", "ctrl-,", "ctrl-q")
    };
    cx.bind_keys([
        KeyBinding::new(open, OpenProject, None),
        KeyBinding::new(open_settings, OpenSettings, None),
        // 文脈のない割り当ては、どの文脈の割り当てよりも優先される（GPUI は、文脈のない
        // 割り当てを最も深い文脈と同じ深さとして扱う）。⌘W はウィンドウごとに分ける。
        KeyBinding::new(close, CloseWindow, Some(welcome::CONTEXT)),
        KeyBinding::new(close, CloseWindow, Some(settings::view::CONTEXT)),
        // エディタのあるウィンドウでは、前面のタブを閉じる。タブがなければウィンドウを閉じる。
        KeyBinding::new(close, CloseTab, Some(workbench::CONTEXT)),
        KeyBinding::new(close, CloseTab, Some(file_window::CONTEXT)),
        // JetBrains 系 IDE と同じキー。
        KeyBinding::new("alt-f1", SelectOpenFile, Some(workbench::CONTEXT)),
        KeyBinding::new("alt-f12", ToggleTerminal, Some(workbench::CONTEXT)),
        KeyBinding::new(quit, Quit, None),
    ]);
    // ターミナルの中では、シェルに渡すキー（Ctrl の組み合わせ）と重ならないものだけを割り当てる。
    if cfg!(target_os = "macos") {
        let context = Some(workbench::CONTEXT);
        cx.bind_keys([
            KeyBinding::new("cmd-1", ToggleProject, context),
            KeyBinding::new("cmd-9", ToggleGit, context),
            KeyBinding::new("cmd-e", RecentFiles, context),
            KeyBinding::new("cmd-shift-f", FindInFiles, context),
            // 入力欄の部品も同じキーを（置換に）割り当てているので、その文脈でも優先する。
            KeyBinding::new("cmd-shift-f", FindInFiles, Some("Workbench > Input")),
            KeyBinding::new("cmd-shift-r", ReplaceInFiles, context),
            // JetBrains ではファイルと操作で画面が分かれるが、ここでは 1 つの検索で探せる。
            KeyBinding::new("cmd-shift-a", SearchEverywhere, context),
            KeyBinding::new("cmd-shift-o", SearchEverywhere, context),
            // シェルは Ctrl+R を履歴の検索に使うので、動いているターミナルの中では割り当てない。
            KeyBinding::new("ctrl-r", RunConfigured, Some("Workbench && !Terminal")),
            KeyBinding::new("ctrl-r", RunConfigured, Some("Terminal && exited")),
            KeyBinding::new("cmd-f2", StopRunning, context),
        ]);
    }
}

fn after_close(window: WindowId, cx: &mut App) {
    // 最後のウィンドウからウェルカム画面に戻るときは、そのウィンドウのあったディスプレイに出す。
    let open = &cx.global::<Windows>().registry;
    let saved = if open.files() == Some(window) {
        SavedFileWindow::get(cx)
    } else {
        open.project_root(window)
            .and_then(|root| WindowStateStore::get(root, cx))
    };
    let display = saved.and_then(|saved| saved.display.clone());
    match registry(cx).closed(window) {
        AfterClose::Nothing => {}
        // ウィンドウを片付けている最中なので、開くのは後に回す。
        AfterClose::ShowWelcome => cx.defer(move |cx| {
            let display = display.and_then(|uuid| display_by_uuid(&uuid, cx));
            open_welcome_on(display, None, cx);
        }),
        AfterClose::Quit => cx.quit(),
    }
}

fn quit(cx: &mut App) {
    registry(cx).start_quitting();
    cx.quit();
}

/// 開いているすべてのプロジェクトの言語サーバー。制限モードのプロジェクトにはない。
pub fn language_servers(cx: &App) -> Vec<Entity<LanguageServers>> {
    cx.global::<Windows>()
        .views
        .values()
        .filter_map(|view| match view {
            EditorWindow::Project(view) => view.upgrade()?.read(cx).servers(),
            EditorWindow::Files(_) => None,
        })
        .collect()
}

/// 未保存の変更があるウィンドウと、そのエディタ。
fn unsaved_windows(cx: &App) -> Vec<(AnyWindowHandle, Entity<EditorTabs>)> {
    cx.global::<Windows>()
        .views
        .iter()
        .filter_map(|(window, view)| {
            let editor = view.editor(cx)?;
            (editor.read(cx).unsaved_count() > 0)
                .then(|| Some((handle(*window, cx)?, editor)))
                .flatten()
        })
        .collect()
}

/// 未保存の変更を保存してから終える。自動では保存できない変更が残れば、保存するかを確かめる。
fn save_and_quit(cx: &mut App) {
    let flushes: Vec<Task<()>> = unsaved_windows(cx)
        .iter()
        .filter_map(|(handle, editor)| {
            handle
                .update(cx, |_, window, cx| {
                    editor.update(cx, |editor, cx| editor.flush(window, cx))
                })
                .ok()
        })
        .collect();
    if flushes.is_empty() {
        quit_if_saved(cx);
        return;
    }
    cx.spawn(async move |cx| {
        for flush in flushes {
            flush.await;
        }
        cx.update(quit_if_saved);
    })
    .detach();
}

/// 未保存の変更がなければ終える。あれば、そのウィンドウを前面に出して保存するかを確かめる。
fn quit_if_saved(cx: &mut App) {
    let unsaved = unsaved_windows(cx);
    let Some((first, _)) = unsaved.first().cloned() else {
        quit(cx);
        return;
    };
    let count: usize = unsaved
        .iter()
        .map(|(_, editor)| editor.read(cx).unsaved_count())
        .sum();
    first
        .update(cx, |_, window, cx| {
            window.activate_window();
            unsaved_dialog::confirm(
                format!("{count} 件のファイルに未保存の変更があります"),
                "保存しないで終了すると、変更は失われます。",
                move |_, cx| {
                    let unsaved = unsaved.clone();
                    cx.defer(move |cx| save_all_and_quit(&unsaved, cx));
                },
                |_, cx| quit(cx),
                window,
                cx,
            );
        })
        .ok();
}

fn save_all_and_quit(unsaved: &[(AnyWindowHandle, Entity<EditorTabs>)], cx: &mut App) {
    let saves: Vec<Task<bool>> = unsaved
        .iter()
        .filter_map(|(handle, editor)| {
            handle
                .update(cx, |_, window, cx| {
                    editor.update(cx, |editor, cx| editor.save_all(window, cx))
                })
                .ok()
        })
        .collect();
    cx.spawn(async move |cx| {
        let mut all = true;
        for save in saves {
            all &= save.await;
        }
        // 保存できなかったファイルがあれば、通知を見せたまま終えない。
        if all {
            cx.update(quit);
        }
    })
    .detach();
}

/// ウェルカム画面を開く。開いていれば前面に出す。
pub fn open_welcome(cx: &mut App) {
    open_welcome_on(None, None, cx);
}

/// ウェルカム画面を `display`（`None` ならメインのディスプレイ）の中央に開く。
/// 開いていれば前面に出す。`error` があれば、画面の中で知らせる。
fn open_welcome_on(display: Option<DisplayId>, error: Option<SharedString>, cx: &mut App) {
    if let Some(welcome) = registry(cx).welcome() {
        let view = cx.global::<Windows>().welcome.clone();
        if let (Some(view), Some(error)) = (view, error) {
            view.update(cx, |view, cx| view.show_error(error, cx)).ok();
        }
        activate(welcome, cx);
        return;
    }
    let options = window_options(
        &format!("{APP_NAME} へようこそ"),
        placement::place(None, &displays(cx), display, WELCOME_SIZES, &[]),
        WELCOME_SIZES.min,
    );
    gpui_kit::open_window(options, cx, |window, cx| {
        registry(cx).set_welcome(window.window_handle().window_id());
        appearance::follow_system(window, cx);
        tell_settings_problem(cx);
        let welcome = cx.new(|cx| Welcome::new(error, window, cx));
        cx.global_mut::<Windows>().welcome = Some(welcome.downgrade());
        welcome
    })
    .detach_and_log_err(cx);
}

/// `root` をプロジェクトとして開き、最近のプロジェクトの先頭に置く。
/// すでに開いていればそのウィンドウを前面に出す。開けたらウェルカム画面を閉じる。
///
/// `root` がディレクトリとして開けなければ、何もせずにエラーを返す。
pub fn open_project(root: &Path, cx: &mut App) -> io::Result<()> {
    start_opening_project(root, cx).map(Task::detach)
}

/// [`open_project`] と同じ。返した `Task` は、ウィンドウが開くと終わる。
fn start_opening_project(root: &Path, cx: &mut App) -> io::Result<Task<()>> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "ディレクトリではありません",
        ));
    }
    if let Some(window) = registry(cx).project_window(&root) {
        activate(window, cx);
        return Ok(Task::ready(()));
    }

    RecentProjectsStore::push(root.clone(), cx);
    Ok(replace_welcome(|cx| open_project_window(root, cx), cx))
}

/// `open` でウィンドウを開き、開いたらウェルカム画面を閉じる。
fn replace_welcome(
    open: impl FnOnce(&mut App) -> Task<anyhow::Result<()>> + 'static,
    cx: &mut App,
) -> Task<()> {
    // 置き場所は開いているウィンドウから決める。ウィンドウの中（ウェルカム画面のクリックなど）から
    // 呼ばれると、そのウィンドウを読めないので後に回す。
    cx.spawn(async move |cx| {
        let opening = cx.update(open);
        match opening.await {
            // 新しいウィンドウが開く前に閉じると、何も開かずに閉じたことになってアプリが終わる。
            Ok(()) => cx.update(|cx| {
                if let Some(welcome) = registry(cx).welcome() {
                    close(welcome, cx);
                }
            }),
            Err(error) => eprintln!("ウィンドウを開けません: {error:#}"),
        }
    })
}

/// 最近のプロジェクト `root` を開く。開けなければ一覧から外し、利用者に見せる文言を返す。
pub fn open_recent(root: &Path, cx: &mut App) -> Result<(), SharedString> {
    open_project(root, cx).map_err(|error| {
        RecentProjectsStore::remove(root, cx);
        format!(
            "{} を開けません（{error}）。最近のプロジェクトから外しました",
            welcome::display_path(root, home_dir().as_deref())
        )
        .into()
    })
}

fn open_project_window(root: PathBuf, cx: &mut App) -> Task<anyhow::Result<()>> {
    let title = root.file_name().map_or_else(
        || root.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let fallback = active_display(cx);
    let open = open_editor_windows(cx);
    let placement = placement::place(
        WindowStateStore::get(&root, cx),
        &displays(cx),
        fallback,
        PROJECT_SIZES,
        &open,
    );
    let mut options = window_options(&title, placement, PROJECT_SIZES.min);
    // タイトルバーは `Workbench` が描く（プロジェクトの名前とブランチを出す）。
    options.titlebar = Some(TitlebarOptions {
        title: Some(title.into()),
        ..TitleBar::title_bar_options()
    });
    options.app_owns_titlebar_drag = TitleBar::window_options().app_owns_titlebar_drag;
    let shell = cx.global::<Windows>().shell.clone();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let id = window.window_handle().window_id();
        registry(cx).add_project(id, root.clone());
        appearance::follow_system(window, cx);
        tell_settings_problem(cx);
        let workbench = cx.new(|cx| Workbench::new(root.clone(), shell, window, cx));
        cx.global_mut::<Windows>()
            .views
            .insert(id, EditorWindow::Project(workbench.downgrade()));
        remember_window(
            &workbench,
            move |saved, cx| WindowStateStore::record(root.clone(), saved, cx),
            window,
            cx,
        );
        workbench
    });
    cx.spawn(async move |_| opening.await.map(|_| ()))
}

/// `view` のウィンドウを動かす・大きさを変える・フルスクリーンにするたびに、`record` で覚える。
fn remember_window<V: 'static>(
    view: &Entity<V>,
    record: impl Fn(SavedWindow, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let record = move |window: &Window, cx: &mut App| {
        let display = window
            .display(cx)
            .and_then(|display| display.uuid().ok())
            .map(|uuid| uuid.to_string());
        record(SavedWindow::new(window.window_bounds(), display), cx);
    };
    view.update(cx, |_, cx| {
        let record_bounds = record.clone();
        cx.observe_window_bounds(window, move |_, window, cx| record_bounds(window, cx))
            .detach();
        // ほかのディスプレイへ移ったときは、移動の知らせの時点では `Window::display` がまだ
        // 前のディスプレイを指していることがある（知らせの順は決まっていない）。ディスプレイが
        // 変わった知らせでも覚え直す。
        cx.observe_window_display(window, move |_, window, cx| record(window, cx))
            .detach();
    });
}

/// つながっているディスプレイ。メインのディスプレイを先頭にする。
fn displays(cx: &App) -> Vec<placement::Display> {
    let primary = cx.primary_display().map(|display| display.id());
    let mut displays: Vec<placement::Display> = cx
        .displays()
        .into_iter()
        .map(|display| placement::Display {
            id: display.id(),
            uuid: display.uuid().ok().map(|uuid| uuid.to_string()),
            visible: display.visible_bounds(),
        })
        .collect();
    displays.sort_by_key(|display| Some(display.id) != primary);
    displays
}

fn display_by_uuid(uuid: &str, cx: &App) -> Option<DisplayId> {
    cx.displays()
        .into_iter()
        .find(|display| display.uuid().is_ok_and(|found| found.to_string() == uuid))
        .map(|display| display.id())
}

/// 前面のウィンドウ（ウェルカム画面を含む）があるディスプレイ。
fn active_display(cx: &mut App) -> Option<DisplayId> {
    cx.active_window()?
        .update(cx, |_, window, cx| {
            window.display(cx).map(|display| display.id())
        })
        .ok()
        .flatten()
}

/// 開いているプロジェクトと単体のファイルのウィンドウの、ディスプレイと位置。
fn open_editor_windows(cx: &mut App) -> Vec<OpenWindow> {
    let windows: Vec<WindowId> = cx.global::<Windows>().views.keys().copied().collect();
    windows
        .into_iter()
        .filter_map(|window| {
            handle(window, cx)?
                .update(cx, |_, window, cx| OpenWindow {
                    display: window.display(cx).map(|display| display.id()),
                    origin: window.bounds().origin,
                })
                .ok()
        })
        .collect()
}

/// ディレクトリを選ぶダイアログを出し、選ばれたらプロジェクトとして開く。
pub fn prompt_for_project(cx: &mut App) {
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("開く".into()),
    });
    cx.spawn(async move |cx| {
        let Ok(selection) = selection.await else {
            return;
        };
        let root = match selection {
            Ok(Some(paths)) => paths.into_iter().next(),
            Ok(None) => None,
            Err(error) => {
                eprintln!("ディレクトリを選ぶダイアログを開けません: {error}");
                None
            }
        };
        let Some(root) = root else { return };
        cx.update(|cx| {
            if let Err(error) = open_project(&root, cx) {
                eprintln!("{} を開けません: {error}", root.display());
            }
        });
    })
    .detach();
}

/// ファイルを選ぶダイアログを出し、選ばれたものを開く。
pub fn prompt_for_files(cx: &mut App) {
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("開く".into()),
    });
    cx.spawn(async move |cx| {
        let Ok(selection) = selection.await else {
            return;
        };
        match selection {
            Ok(Some(paths)) => cx.update(|cx| open_paths(paths, cx)),
            Ok(None) => {}
            Err(error) => eprintln!("ファイルを選ぶダイアログを開けません: {error}"),
        }
    })
    .detach();
}

/// 最も手前のウィンドウで、ターミナルから開くコマンドを入れる。
fn install_command_line_tool(cx: &mut App) {
    let (Ok(executable), Some(home)) = (std::env::current_exe(), home_dir()) else {
        show_error(
            "ホームディレクトリかアプリの場所が分からないため、コマンドラインツールを入れられません"
                .into(),
            cx,
        );
        return;
    };
    let setup = command_line_tool::Setup {
        executable,
        home,
        shell: cx.global::<Windows>().shell.path.clone(),
    };
    let front = cx
        .window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .next();
    if let Some(front) = front {
        front
            .update(cx, |_, window, cx| {
                command_line_tool::open(setup, window, cx);
            })
            .ok();
    }
}

/// 開けなかったことを、ウェルカム画面か、最も手前のエディタのあるウィンドウで知らせる。
/// どちらもなければウェルカム画面を開く。
fn show_error(error: SharedString, cx: &mut App) {
    let front = if registry(cx).welcome().is_some() {
        None
    } else {
        front_editor_window(cx)
    };
    let Some((handle, view)) = front else {
        open_welcome_on(None, Some(error), cx);
        return;
    };
    handle
        .update(cx, |_, window, cx| {
            window.activate_window();
            view.show_notice(Notice::error(error), window, cx);
        })
        .ok();
}

/// 設定ファイルを読めなかったことを、まだ知らせていなければ、開いたウィンドウで知らせる。
fn tell_settings_problem(cx: &mut App) {
    if let Some(problem) = Settings::take_untold_problem(cx) {
        // ウィンドウを開いている最中なので、開いてから出す。
        cx.defer(move |cx| show_error(problem, cx));
    }
}

/// 最も手前にある、プロジェクトか単体のファイルのウィンドウ。
fn front_editor_window(cx: &App) -> Option<(AnyWindowHandle, EditorWindow)> {
    let views = &cx.global::<Windows>().views;
    // アプリが背面にある間は `active_window` が取れないので、重なりの順で探す。
    cx.window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .find_map(|handle| Some((handle, views.get(&handle.window_id())?.clone())))
}

fn close(window: WindowId, cx: &mut App) {
    if let Some(handle) = handle(window, cx) {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

fn activate(window: WindowId, cx: &mut App) {
    if let Some(handle) = handle(window, cx) {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .ok();
    }
}

fn handle(window: WindowId, cx: &App) -> Option<AnyWindowHandle> {
    cx.windows()
        .into_iter()
        .find(|handle| handle.window_id() == window)
}

fn window_options(
    title: &str,
    placement: placement::Placement,
    min: Size<gpui_kit::Pixels>,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(placement.bounds),
        display_id: placement.display,
        window_min_size: Some(min),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from(title.to_owned())),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Bounds, TestAppContext, point, px, size};

    use super::{CloseProject, CloseWindow, open_project, open_welcome};
    use crate::recent_projects::RecentProjectsStore;
    use crate::terminal::Program;
    use crate::window_state::{FileWindowStateStore, SavedWindow, WindowMode, WindowStateStore};

    pub(super) fn setup(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::file_tree::init);
        // 実際のユーザーデータには触れない。
        cx.update(|cx| RecentProjectsStore::init_with_file(None, cx));
        cx.update(|cx| crate::trust::TrustStore::init_with_file(None, cx));
        cx.update(|cx| WindowStateStore::init_with_file(None, cx));
        cx.update(|cx| FileWindowStateStore::init_with_file(None, cx));
        cx.update(|cx| crate::workbench::PaneStateStore::init_with_file(None, cx));
        cx.update(|cx| crate::workbench::SessionStore::init_with_file(None, cx));
        cx.update(|cx| crate::exclusions::ExclusionStore::init_with_file(None, cx));
        cx.update(|cx| {
            crate::run_configurations::RunConfigurationStore::init_with_file(None, cx);
        });
        cx.update(|cx| super::init(Program::login_shell(), cx));
    }

    /// ディレクトリを作り、正規化したパスを返す（macOS の一時ディレクトリはシンボリックリンクの先にある）。
    pub(super) fn project_dir(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        fs::create_dir(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    pub(super) fn windows(cx: &mut TestAppContext) -> Vec<AnyWindowHandle> {
        cx.run_until_parked();
        cx.update(|cx| cx.windows())
    }

    /// ウェルカム画面（「開く」ボタンがある）かどうか。
    pub(super) fn is_welcome(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("open-project").is_some()
        })
        .unwrap()
    }

    pub(super) fn recent(cx: &mut TestAppContext) -> Vec<PathBuf> {
        cx.update(|cx| RecentProjectsStore::recent(cx).paths().to_vec())
    }

    #[gpui_kit::test]
    fn opening_a_project_replaces_the_welcome_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");

        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));

        cx.update(|cx| open_project(&dir, cx)).unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(!is_welcome(cx, all[0]));
        assert_eq!(recent(cx).first(), Some(&dir));
    }

    #[gpui_kit::test]
    fn closing_the_project_returns_to_the_welcome_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        // 信頼の確認ダイアログが開いていると、閉じるアクションはダイアログが受ける。
        cx.update(|cx| crate::trust::TrustStore::trust(dir.clone(), cx));
        cx.update(open_welcome);
        // ウェルカム画面が開ききってからプロジェクトを開く。
        assert_eq!(windows(cx).len(), 1);
        cx.update(|cx| open_project(&dir, cx)).unwrap();
        let all = windows(cx);
        assert_eq!(all.len(), 1);

        cx.dispatch_action(all[0], CloseProject);

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));
    }

    #[gpui_kit::test]
    fn opening_the_same_root_twice_keeps_one_project_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");

        cx.update(|cx| open_project(&dir, cx)).unwrap();
        assert_eq!(windows(cx).len(), 1);
        cx.update(|cx| open_project(&dir, cx)).unwrap();

        assert_eq!(windows(cx).len(), 1);
        assert_eq!(recent(cx), vec![dir]);
    }

    #[gpui_kit::test]
    fn clicking_a_recent_project_opens_it_and_closes_the_welcome_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        cx.update(|cx| RecentProjectsStore::push(dir.clone(), cx));
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        let welcome = all[0];

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            window.click(dir.to_string_lossy().into_owned(), cx);
        })
        .unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(!is_welcome(cx, all[0]));
        assert_eq!(recent(cx).first(), Some(&dir));
    }

    #[gpui_kit::test]
    fn clicking_a_missing_recent_project_shows_an_error_and_forgets_it(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "gone");
        cx.update(|cx| RecentProjectsStore::push(dir.clone(), cx));
        fs::remove_dir(&dir).unwrap();
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        let welcome = all[0];

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("open-error").is_none());
            window.click(dir.to_string_lossy().into_owned(), cx);
            window.render_frame(cx);
            assert!(window.try_find("open-error").is_some());
        })
        .unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));
        assert!(!recent(cx).contains(&dir));
    }

    #[gpui_kit::test]
    fn closing_the_welcome_window_without_projects_leaves_no_window(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);

        cx.dispatch_action(all[0], CloseWindow);

        // アプリは終わり、ウェルカム画面を開き直さない。
        assert_eq!(windows(cx).len(), 0);
    }

    #[gpui_kit::test]
    fn opening_a_regular_file_fails_without_opening_a_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("note.txt");
        fs::write(&file, "text").unwrap();

        let result = cx.update(|cx| open_project(&file, cx));

        assert!(result.is_err());
        assert_eq!(windows(cx).len(), 0);
        assert_eq!(recent(cx).len(), 0);
    }

    #[gpui_kit::test]
    fn cloning_from_the_welcome_window_opens_the_clone_as_a_project(cx: &mut TestAppContext) {
        setup(cx);
        let source = crate::git::test_repo::init();
        let parent = tempfile::tempdir().unwrap();
        let parent_path = parent.path().canonicalize().unwrap();
        let name = source
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        cx.update(open_welcome);
        let welcome = windows(cx)[0];

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            window.click("clone-repository", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            // URL の入力にフォーカスがある。
            window.input(source.path().to_str().unwrap(), cx);
            // 置き場所の入力に移り、既定値を置き換える。
            window.press("tab", cx);
            window.press("secondary-a", cx);
            window.input(parent_path.to_str().unwrap(), cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            window.click("clone", cx);
        })
        .unwrap();
        // クローンはバックグラウンドの git で行う。
        let dest = parent_path.join(&name);
        crate::test_wait::wait_until(cx, |cx| {
            windows(cx).iter().all(|w| !is_welcome(cx, *w)) && !windows(cx).is_empty()
        });

        assert!(dest.join("README.md").is_file());
        assert!(dest.join(".git").exists());
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(!is_welcome(cx, all[0]));
        assert_eq!(recent(cx).first(), Some(&dest.canonicalize().unwrap()));
    }
    #[gpui_kit::test]
    fn close_shortcut_closes_the_welcome_window(cx: &mut TestAppContext) {
        // 実際のキー割り当て（`main` と同じ順）を通す。
        cx.update(crate::editor_tabs::init);
        setup(cx);
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));

        cx.simulate_keystrokes(
            all[0],
            if cfg!(target_os = "macos") {
                "cmd-w"
            } else {
                "ctrl-w"
            },
        );

        // プロジェクトがないので、ウェルカム画面が閉じるとアプリが終わる。
        assert_eq!(windows(cx).len(), 0);
    }

    fn window_bounds(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Bounds<gpui_kit::Pixels> {
        cx.update_window(handle, |_, window, _| window.bounds())
            .unwrap()
    }

    #[gpui_kit::test]
    fn a_reopened_project_gets_the_size_it_was_closed_with(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        cx.update(|cx| crate::trust::TrustStore::trust(dir.clone(), cx));
        cx.update(|cx| open_project(&dir, cx)).unwrap();
        let project = windows(cx)[0];
        assert_eq!(window_bounds(cx, project).size, size(px(1200.), px(800.)));

        cx.simulate_window_resize(project, size(px(900.), px(700.)));
        cx.dispatch_action(project, CloseProject);
        let all = windows(cx);
        assert!(is_welcome(cx, all[0]));

        cx.update(|cx| open_project(&dir, cx)).unwrap();
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert_eq!(window_bounds(cx, all[0]).size, size(px(900.), px(700.)));
    }

    #[gpui_kit::test]
    fn a_project_saved_on_a_missing_display_opens_inside_the_current_one(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        cx.update(|cx| {
            WindowStateStore::record(
                dir.clone(),
                SavedWindow {
                    mode: WindowMode::Windowed,
                    bounds: Bounds::new(point(px(3000.), px(-500.)), size(px(1000.), px(600.))),
                    display: Some("DISCONNECTED".to_owned()),
                },
                cx,
            );
        });

        cx.update(|cx| open_project(&dir, cx)).unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        let display = cx.update(|cx| cx.primary_display().unwrap().visible_bounds());
        let bounds = window_bounds(cx, all[0]);
        assert_eq!(bounds.size, size(px(1000.), px(600.)));
        assert_eq!(bounds.right(), display.right());
        assert_eq!(bounds.top(), display.top());
    }

    #[gpui_kit::test]
    fn a_second_new_project_does_not_open_exactly_on_top_of_the_first(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let first = project_dir(temp.path(), "first");
        let second = project_dir(temp.path(), "second");

        cx.update(|cx| open_project(&first, cx)).unwrap();
        assert_eq!(windows(cx).len(), 1);
        cx.update(|cx| open_project(&second, cx)).unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 2);
        assert_ne!(
            window_bounds(cx, all[0]).origin,
            window_bounds(cx, all[1]).origin
        );
    }
}

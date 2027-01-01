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
mod stacking;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, DisplayId, Entity, Global, Menu, MenuItem,
    PathPromptOptions, SharedString, Size, Task, TaskExt as _, TitlebarOptions, WeakEntity, Window,
    WindowId, WindowOptions, actions, px, size,
};

use gpui_kit::component::TitleBar;
use gpui_kit::component::input::{GoToDefinition, ShowCompletions, ShowHover, ToggleCodeActions};

use crate::app_data::home_dir;
use crate::app_update::{self, Updater};
use crate::appearance;
use crate::call_hierarchy::ShowCallHierarchy;
use crate::command_line_tool;
use crate::editor_tabs::{
    CompleteStatement, DeleteLine, DuplicateLine, EditorTabs, ExpandSelection, FindUsages,
    FocusNextSplit, GoBack, GoForward, GoToImplementation, GoToLine, GoToTypeDefinition, JoinLines,
    MoveLineDown, MoveLineUp, MoveTabToNextSplit, NextChange, OrganizeImports, PreviousChange,
    ReformatCode, RenameSymbol, ShowStructure, ShrinkSelection, SplitDown, SplitRight,
    StartNewLine, StartNewLineBefore, ToggleBlockComment, ToggleBookmark, ToggleBreakpoint,
    ToggleCase, ToggleLineComment, TogglePreview, ToggleSplitPreview,
};
use crate::file_window::FileWindow;
use crate::keymap::{self, Keymap};
use crate::localization::{self, plural, tr, tr_format};
use crate::lsp::LanguageServers;
use crate::notifications::Notice;
use crate::open_source_licenses;
use crate::recent_projects::RecentProjectsStore;
use crate::settings::Settings;
use crate::terminal::Program;
use crate::unsaved_dialog;
use crate::welcome::{self, Welcome, first_run};
use crate::window_state::{SavedFileWindow, SavedWindow, WindowStateStore};
use crate::workbench::Workbench;
use crate::workbench::bookmarks::ShowBookmarks;
use crate::workbench::local_history::{ShowDeletedFiles, ShowLocalHistory};
use crate::workbench::todos::ShowTodos;
pub use open_paths::{launch, open_paths};
use placement::{OpenWindow, WindowSizes};
use registry::{AfterClose, WindowRegistry};
pub use settings_window::{choose_paths, uncover_dialogs};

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
        /// アプリの新しい版があるかを確かめる。
        CheckForUpdates,
        /// 設定の画面を開く。
        OpenSettings,
        /// アプリに組み込んだオープンソースのライセンス文を開く。
        ShowOpenSourceLicenses,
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
        /// 選んでいる実行の構成をデバッグする。止まっていれば再開する。
        StartDebugging,
        /// 止まっているデバッグを再開する。
        ResumeDebugging,
        /// 動いているデバッグを、いまの所で止める。
        PauseDebugging,
        /// 次の行まで進める。
        StepOver,
        /// 呼び出す関数の中に入る。
        StepInto,
        /// いまの関数を抜けるまで進める。
        StepOut,
        /// カーソルを囲むテストを実行する。なければ、ファイルのすべて。プロジェクトのウィンドウが受ける。
        RunTestAtCursor,
        /// カーソルを囲むテストをデバッグする。なければ、ファイルのすべて。
        DebugTestAtCursor,
        /// 前面のファイルのテストを実行する。
        RunFileTests,
        /// プロジェクトのすべてのテストを実行する。
        RunAllTests,
        /// 前の実行で失敗したテストだけを実行する。
        RerunFailedTests,
        /// テストの実行を止める。
        StopTests,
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
    /// 設定のウィンドウで覆ってはいけないもの。
    uncovered: settings_window::Uncovered,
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
        uncovered: settings_window::Uncovered::default(),
        shell,
    });
    open_paths::init(cx);
    cx.on_action(|_: &OpenProject, cx| prompt_for_project(cx));
    cx.on_action(|_: &OpenFiles, cx| prompt_for_files(cx));
    cx.on_action(|_: &InstallCommandLineTool, cx| cx.defer(install_command_line_tool));
    cx.on_action(|_: &CheckForUpdates, cx| cx.defer(check_for_updates));
    cx.on_action(|_: &OpenSettings, cx| cx.defer(settings_window::open));
    cx.on_action(|_: &ShowOpenSourceLicenses, cx| cx.defer(show_open_source_licenses));
    // アクションはウィンドウの更新の中で届き、その間はそのウィンドウを読み書きできない。
    // 確認を出すのも保存するのも、更新が終わってから行う。
    cx.on_action(|_: &Quit, cx| cx.defer(|cx| save_and_quit(Quitting::Exit, cx)));
    cx.set_menus(menus());
    // メニューのキーは、渡したときの割り当てで決まる。
    cx.observe_global::<Keymap>(|cx| cx.set_menus(menus()))
        .detach();
    cx.observe_global::<localization::Shown>(|cx| cx.set_menus(menus()))
        .detach();

    dock_menu::init(cx);
    if let Some(updater) = app_update::updater(cx) {
        cx.observe(&updater, |_, cx| cx.defer(tell_update)).detach();
    }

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
#[expect(clippy::too_many_lines, reason = "項目を並べた表")]
fn menus() -> [Menu; 8] {
    [
        Menu::new(APP_NAME).items([
            MenuItem::action(
                tr!(
                    "アップデートを確認…",
                    "Check for updates…",
                    "업데이트 확인…"
                ),
                CheckForUpdates,
            ),
            MenuItem::separator(),
            MenuItem::action(tr!("設定…", "Settings…", "설정…"), OpenSettings),
            MenuItem::separator(),
            MenuItem::action(
                tr!(
                    "オープンソースライセンス",
                    "Open source licenses",
                    "오픈 소스 라이선스"
                ),
                ShowOpenSourceLicenses,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr_format!("{APP_NAME} を終了", "Quit {APP_NAME}", "{APP_NAME} 종료"),
                Quit,
            ),
        ]),
        Menu::new(tr!("ファイル", "File", "파일")).items([
            MenuItem::action(tr!("開く…", "Open…", "열기…"), OpenProject),
            MenuItem::action(
                tr!("ファイルを開く…", "Open files…", "파일 열기…"),
                OpenFiles,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!("プロジェクトを閉じる", "Close project", "프로젝트 닫기"),
                CloseProject,
            ),
            MenuItem::action(
                tr!("ウィンドウを閉じる", "Close window", "창 닫기"),
                CloseWindow,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!(
                    "このプロジェクトの信頼を取り消す",
                    "Revoke project trust",
                    "프로젝트 신뢰 취소"
                ),
                RevokeTrust,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!(
                    "このプロジェクトの索引を消して作り直す",
                    "Clear and rebuild project indexes",
                    "프로젝트 색인 지우고 다시 만들기"
                ),
                ClearProjectIndexes,
            ),
            MenuItem::action(
                tr!(
                    "すべての索引を消す…",
                    "Clear all indexes…",
                    "모든 색인 지우기…"
                ),
                ClearAllIndexes,
            ),
        ]),
        view_menu(),
        Menu::new(tr!("移動", "Navigate", "탐색")).items([
            MenuItem::action(
                tr!("どこでも検索", "Search everywhere", "전체 검색"),
                SearchEverywhere,
            ),
            MenuItem::action(
                tr!("ファイルの中身を検索", "Find in files", "파일에서 찾기"),
                FindInFiles,
            ),
            MenuItem::action(
                tr!(
                    "ファイルの中身を置換",
                    "Replace in files",
                    "파일에서 바꾸기"
                ),
                ReplaceInFiles,
            ),
            MenuItem::action(
                tr!("最近のファイル", "Recent files", "최근 파일"),
                RecentFiles,
            ),
            MenuItem::separator(),
            MenuItem::action(tr!("戻る", "Back", "뒤로"), GoBack),
            MenuItem::action(tr!("進む", "Forward", "앞으로"), GoForward),
            MenuItem::separator(),
            MenuItem::action(
                tr!("宣言へ移動", "Go to declaration", "선언으로 이동"),
                GoToDefinition,
            ),
            MenuItem::action(
                tr!("実装へ移動", "Go to implementation", "구현으로 이동"),
                GoToImplementation,
            ),
            MenuItem::action(
                tr!("型定義へ移動", "Go to type definition", "타입 정의로 이동"),
                GoToTypeDefinition,
            ),
            MenuItem::action(
                tr!("使用箇所を検索", "Find usages", "사용 위치 찾기"),
                FindUsages,
            ),
            MenuItem::action(
                tr!("呼び出し階層", "Call hierarchy", "호출 계층 구조"),
                ShowCallHierarchy,
            ),
            MenuItem::action(tr!("行へ移動…", "Go to line…", "줄로 이동…"), GoToLine),
            MenuItem::action(
                tr!("ファイルの構造", "File structure", "파일 구조"),
                ShowStructure,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!("ブックマークを切り替え", "Toggle bookmark", "북마크 전환"),
                ToggleBookmark,
            ),
            MenuItem::action(
                tr!("ブックマークの一覧", "Bookmarks list", "북마크 목록"),
                ShowBookmarks,
            ),
            MenuItem::separator(),
            MenuItem::action(tr!("次の変更", "Next change", "다음 변경 사항"), NextChange),
            MenuItem::action(
                tr!("前の変更", "Previous change", "이전 변경 사항"),
                PreviousChange,
            ),
        ]),
        Menu::new(tr!("コード", "Code", "코드")).items([
            MenuItem::action(
                tr!(
                    "ステートメントを補完",
                    "Complete current statement",
                    "현재 문 완성"
                ),
                CompleteStatement,
            ),
            MenuItem::action(
                tr!("候補を表示", "Show completions", "자동 완성 표시"),
                ShowCompletions,
            ),
            MenuItem::action(
                tr!("説明を表示", "Show documentation", "설명 표시"),
                ShowHover,
            ),
            MenuItem::action(
                tr!(
                    "修正や変換の候補を表示",
                    "Show code actions",
                    "코드 작업 표시"
                ),
                ToggleCodeActions,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!("コードを整形", "Reformat code", "코드 서식 지정"),
                ReformatCode,
            ),
            MenuItem::action(
                tr!("インポートを整理", "Organize imports", "import 정리"),
                OrganizeImports,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!(
                    "行コメントの切り替え",
                    "Toggle line comment",
                    "줄 주석 전환"
                ),
                ToggleLineComment,
            ),
            MenuItem::action(
                tr!(
                    "ブロックコメントの切り替え",
                    "Toggle block comment",
                    "블록 주석 전환"
                ),
                ToggleBlockComment,
            ),
            MenuItem::separator(),
            MenuItem::action(tr!("行を複製", "Duplicate line", "줄 복제"), DuplicateLine),
            MenuItem::action(tr!("行を削除", "Delete line", "줄 삭제"), DeleteLine),
            MenuItem::action(
                tr!("行を上へ移動", "Move line up", "줄을 위로 이동"),
                MoveLineUp,
            ),
            MenuItem::action(
                tr!("行を下へ移動", "Move line down", "줄을 아래로 이동"),
                MoveLineDown,
            ),
            MenuItem::action(tr!("行を連結", "Join lines", "줄 합치기"), JoinLines),
            MenuItem::action(
                tr!("下に新しい行", "New line below", "아래에 새 줄"),
                StartNewLine,
            ),
            MenuItem::action(
                tr!("上に新しい行", "New line above", "위에 새 줄"),
                StartNewLineBefore,
            ),
            MenuItem::action(
                tr!("大文字・小文字の切り替え", "Toggle case", "대소문자 전환"),
                ToggleCase,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!("選択範囲を拡張", "Extend selection", "선택 영역 확장"),
                ExpandSelection,
            ),
            MenuItem::action(
                tr!("選択範囲を縮小", "Shrink selection", "선택 영역 축소"),
                ShrinkSelection,
            ),
        ]),
        Menu::new(tr!("リファクタリング", "Refactor", "리팩터링")).items([MenuItem::action(
            tr!("名前を変更…", "Rename…", "이름 바꾸기…"),
            RenameSymbol,
        )]),
        Menu::new(tr!("実行", "Run", "실행")).items([
            MenuItem::action(tr!("実行", "Run", "실행"), RunConfigured),
            MenuItem::action(tr!("デバッグ", "Debug", "디버그"), StartDebugging),
            MenuItem::action(tr!("停止", "Stop", "중지"), StopRunning),
            MenuItem::separator(),
            MenuItem::action(tr!("再開", "Resume", "재개"), ResumeDebugging),
            MenuItem::action(tr!("一時停止", "Pause", "일시 중지"), PauseDebugging),
            MenuItem::action(tr!("ステップオーバー", "Step over", "스텝 오버"), StepOver),
            MenuItem::action(tr!("ステップイン", "Step into", "스텝 인"), StepInto),
            MenuItem::action(tr!("ステップアウト", "Step out", "스텝 아웃"), StepOut),
            MenuItem::action(
                tr!(
                    "ブレークポイントを切り替え",
                    "Toggle breakpoint",
                    "브레이크포인트 전환"
                ),
                ToggleBreakpoint,
            ),
            MenuItem::separator(),
            MenuItem::action(
                tr!(
                    "カーソルの位置のテストを実行",
                    "Run test at cursor",
                    "커서 위치의 테스트 실행"
                ),
                RunTestAtCursor,
            ),
            MenuItem::action(
                tr!(
                    "カーソルの位置のテストをデバッグ",
                    "Debug test at cursor",
                    "커서 위치의 테스트 디버그"
                ),
                DebugTestAtCursor,
            ),
            MenuItem::action(
                tr!(
                    "ファイルのテストを実行",
                    "Run tests in file",
                    "파일의 테스트 실행"
                ),
                RunFileTests,
            ),
            MenuItem::action(
                tr!("すべてのテストを実行", "Run all tests", "모든 테스트 실행"),
                RunAllTests,
            ),
            MenuItem::action(
                tr!(
                    "失敗したテストだけを実行",
                    "Rerun failed tests",
                    "실패한 테스트만 다시 실행"
                ),
                RerunFailedTests,
            ),
            MenuItem::action(tr!("テストを停止", "Stop tests", "테스트 중지"), StopTests),
            MenuItem::separator(),
            MenuItem::action(
                tr!(
                    "実行の構成を編集…",
                    "Edit run configurations…",
                    "실행 구성 편집…"
                ),
                EditRunConfigurations,
            ),
        ]),
        Menu::new(tr!("ツール", "Tools", "도구")).items([MenuItem::action(
            tr!(
                "コマンドラインツールを入れる…",
                "Install command-line tool…",
                "명령줄 도구 설치…"
            ),
            InstallCommandLineTool,
        )]),
    ]
}

fn view_menu() -> Menu {
    Menu::new(tr!("表示", "View", "보기")).items([
        MenuItem::action(
            tr!(
                "開いているファイルをツリーで表示",
                "Select open file in tree",
                "열린 파일을 트리에서 표시"
            ),
            SelectOpenFile,
        ),
        MenuItem::action(tr!("TODO の一覧", "TODO list", "TODO 목록"), ShowTodos),
        MenuItem::action(
            tr!("ローカル履歴", "Local history", "로컬 기록"),
            ShowLocalHistory,
        ),
        MenuItem::action(
            tr!("削除したファイル", "Deleted files", "삭제된 파일"),
            ShowDeletedFiles,
        ),
        MenuItem::action(
            tr!(
                "エディタとプレビューの切り替え",
                "Toggle editor and preview",
                "편집기/미리보기 전환"
            ),
            TogglePreview,
        ),
        MenuItem::action(
            tr!(
                "エディタとプレビューを並べて表示",
                "Show editor and preview side by side",
                "편집기와 미리보기를 나란히 표시"
            ),
            ToggleSplitPreview,
        ),
        MenuItem::separator(),
        MenuItem::action(
            tr!(
                "エディタを右に分割",
                "Split editor right",
                "편집기를 오른쪽으로 분할"
            ),
            SplitRight,
        ),
        MenuItem::action(
            tr!(
                "エディタを下に分割",
                "Split editor down",
                "편집기를 아래로 분할"
            ),
            SplitDown,
        ),
        MenuItem::action(
            tr!("次の分割へ移動", "Go to next split", "다음 분할로 이동"),
            FocusNextSplit,
        ),
        MenuItem::action(
            tr!(
                "タブを次の分割へ移す",
                "Move tab to next split",
                "탭을 다음 분할로 옮기기"
            ),
            MoveTabToNextSplit,
        ),
        MenuItem::separator(),
        MenuItem::action(tr!("プロジェクト", "Project", "프로젝트"), ToggleProject),
        MenuItem::action("Git", ToggleGit),
        MenuItem::action(tr!("ターミナル", "Terminal", "터미널"), ToggleTerminal),
    ])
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
            open_welcome_on(display, None, false, cx);
        }),
        AfterClose::Quit => cx.quit(),
    }
}

/// 終えた後にすること。
#[derive(Clone, Copy, Debug)]
enum Quitting {
    Exit,
    /// 用意した新しい版に差し替えて、起動し直す。
    Update,
}

fn quit(quitting: Quitting, cx: &mut App) {
    if let Quitting::Update = quitting {
        let paths = open_places(cx);
        let replaced = app_update::updater(cx)
            .is_some_and(|updater| updater.update(cx, |updater, cx| updater.replace(&paths, cx)));
        if !replaced {
            // いまの版のまま使い続けられる。理由を見せる。
            show_update(cx);
            return;
        }
    }
    registry(cx).start_quitting();
    cx.quit();
}

/// 開いているプロジェクトと、単体のファイル。手前のウィンドウのものを最後にする（順に開くと、
/// 手前に戻る）。
fn open_places(cx: &App) -> Vec<PathBuf> {
    let views = &cx.global::<Windows>().views;
    let mut windows = cx.window_stack().unwrap_or_else(|| cx.windows());
    windows.reverse();
    windows
        .into_iter()
        .filter_map(|handle| views.get(&handle.window_id()))
        .flat_map(|view| match view {
            EditorWindow::Project(view) => view
                .upgrade()
                .map(|view| view.read(cx).root().to_path_buf())
                .into_iter()
                .collect(),
            EditorWindow::Files(_) => view.editor(cx).map_or_else(Vec::new, |editor| {
                editor.read(cx).paths().map(Path::to_path_buf).collect()
            }),
        })
        .collect()
}

/// アプリを終えると止まる、動いているものの名前。
pub fn running_work(cx: &App) -> Vec<&'static str> {
    let mut names = Vec::new();
    for view in cx.global::<Windows>().views.values() {
        if let EditorWindow::Project(view) = view
            && let Some(view) = view.upgrade()
        {
            for name in view.read(cx).running_work(cx) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    names
}

/// 未保存の変更を片付けてから、用意した新しい版に差し替えて起動し直す。
pub fn restart_to_update(cx: &mut App) {
    save_and_quit(Quitting::Update, cx);
}

/// 未保存のファイルを片付けた後に終える。GitHub に送っていない書きかけがあれば、捨てるかを確かめる。
fn quit_without_files(quitting: Quitting, cx: &mut App) {
    let drafts = cx
        .global::<Windows>()
        .views
        .iter()
        .find_map(|(window, view)| {
            view.editor(cx)
                .filter(|editor| editor.read(cx).has_drafts(cx))
                .and_then(|_| handle(*window, cx))
        });
    let Some(window) = drafts else {
        quit(quitting, cx);
        return;
    };
    window
        .update(cx, |_, window, cx| {
            window.activate_window();
            unsaved_dialog::confirm_discard(
                move |_, cx| cx.defer(move |cx| quit(quitting, cx)),
                window,
                cx,
            );
        })
        .ok();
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
fn save_and_quit(quitting: Quitting, cx: &mut App) {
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
        quit_if_saved(quitting, cx);
        return;
    }
    cx.spawn(async move |cx| {
        for flush in flushes {
            flush.await;
        }
        cx.update(|cx| quit_if_saved(quitting, cx));
    })
    .detach();
}

/// 未保存の変更がなければ終える。あれば、そのウィンドウを前面に出して保存するかを確かめる。
fn quit_if_saved(quitting: Quitting, cx: &mut App) {
    let unsaved = unsaved_windows(cx);
    let Some((first, _)) = unsaved.first().cloned() else {
        quit_without_files(quitting, cx);
        return;
    };
    let count: usize = unsaved
        .iter()
        .map(|(_, editor)| editor.read(cx).unsaved_count())
        .sum();
    let files = plural(count, "file has", "files have");
    first
        .update(cx, |_, window, cx| {
            window.activate_window();
            unsaved_dialog::confirm(
                tr_format!(
                    "{count} 件のファイルに未保存の変更があります",
                    "{count} {files} unsaved changes",
                    "저장하지 않은 변경 사항이 있는 파일이 {count}개 있습니다"
                ),
                tr!(
                    "保存しないで終了すると、変更は失われます。",
                    "Your changes will be lost if you quit without saving them.",
                    "저장하지 않고 종료하면 변경 사항을 잃게 됩니다."
                ),
                move |_, cx| {
                    let unsaved = unsaved.clone();
                    cx.defer(move |cx| save_all_and_quit(&unsaved, quitting, cx));
                },
                // このウィンドウの更新の中なので、外に出てから確かめる。
                move |_, cx| cx.defer(move |cx| quit_without_files(quitting, cx)),
                window,
                cx,
            );
        })
        .ok();
}

fn save_all_and_quit(
    unsaved: &[(AnyWindowHandle, Entity<EditorTabs>)],
    quitting: Quitting,
    cx: &mut App,
) {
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
            cx.update(|cx| quit_without_files(quitting, cx));
        }
    })
    .detach();
}

/// ウェルカム画面を開く。開いていれば前面に出す。
#[cfg(test)]
pub fn open_welcome(cx: &mut App) {
    open_welcome_on(None, None, false, cx);
}

/// 起動したときのウェルカム画面を開く。初めて使うときは、言語などを尋ねる。
fn open_first_welcome(cx: &mut App) {
    open_welcome_on(None, None, first_run::is_needed(cx), cx);
}

/// ウェルカム画面を `display`（`None` ならメインのディスプレイ）の中央に開く。
/// 開いていれば前面に出す。`error` があれば、画面の中で知らせる。
fn open_welcome_on(
    display: Option<DisplayId>,
    error: Option<SharedString>,
    is_first_run: bool,
    cx: &mut App,
) {
    if let Some(welcome) = registry(cx).welcome() {
        let view = cx.global::<Windows>().welcome.clone();
        if let (Some(view), Some(error)) = (view, error) {
            view.update(cx, |view, cx| view.show_error(error, cx)).ok();
        }
        activate(welcome, cx);
        return;
    }
    let options = window_options(
        &welcome_title(),
        placement::place(None, &displays(cx), display, WELCOME_SIZES, &[]),
        WELCOME_SIZES.min,
    );
    gpui_kit::open_window(options, cx, move |window, cx| {
        registry(cx).set_welcome(window.window_handle().window_id());
        appearance::follow_system(window, cx);
        tell_settings_problem(cx);
        let welcome = cx.new(|cx| {
            retitle_with_language(welcome_title, window, cx);
            Welcome::new(error, window, cx)
        });
        cx.global_mut::<Windows>().welcome = Some(welcome.downgrade());
        if is_first_run {
            // ダイアログは、ウィンドウができてから開ける。
            window.defer(cx, first_run::open);
        }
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
            tr!(
                "ディレクトリではありません",
                "Not a directory",
                "디렉터리가 아닙니다"
            ),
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
        let path = welcome::display_path(root, home_dir().as_deref());
        tr_format!(
            "{path} を開けません（{error}）。最近のプロジェクトから外しました",
            "Couldn't open {path} ({error}). It was removed from the recent projects",
            "{path}을(를) 열 수 없어({error}) 최근 프로젝트에서 제거했습니다"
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
        cx.defer(tell_update);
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
    let selection = choose_paths(
        PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr!("開く", "Open", "열기").into()),
        },
        cx,
    );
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
    let selection = choose_paths(
        PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr!("開く", "Open", "열기").into()),
        },
        cx,
    );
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
            tr!(
                "ホームディレクトリかアプリの場所が分からないため、\
                 コマンドラインツールを入れられません",
                "The command-line tool can't be installed because the location of \
                 the home directory or the app is unknown",
                "홈 디렉터리나 앱의 위치를 알 수 없어 명령줄 도구를 설치할 수 \
                 없습니다"
            )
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

/// 最も手前のウィンドウで、新しい版があるかを確かめる。
fn check_for_updates(cx: &mut App) {
    if let Some(updater) = app_update::updater(cx) {
        updater.update(cx, Updater::check);
        show_update(cx);
    }
}

/// 最も手前のウィンドウで、アップデートのダイアログを開く。
pub fn show_update(cx: &mut App) {
    let front = cx
        .window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .next();
    if let Some((updater, front)) = app_update::updater(cx).zip(front) {
        front
            .update(cx, |_, window, cx| {
                window.activate_window();
                app_update::open(&updater, window, cx);
            })
            .ok();
    }
}

/// アップデートの知らせがあれば、最も手前のエディタのあるウィンドウに出す。なければ、次に開いた
/// ときに出す（ウェルカム画面は、自分で状態を見せる）。
fn tell_update(cx: &mut App) {
    let Some((handle, view)) = front_editor_window(cx) else {
        return;
    };
    let notice = app_update::updater(cx)
        .and_then(|updater| updater.update(cx, |updater, _| updater.take_untold()));
    if let Some(notice) = notice {
        handle
            .update(cx, |_, window, cx| view.show_notice(notice, window, cx))
            .ok();
    }
}

fn show_open_source_licenses(cx: &mut App) {
    if let Some(file) = open_source_licenses::file(cx) {
        open_paths(vec![file.to_path_buf()], cx);
    } else {
        show_error(
            tr!(
                "ライセンス文はアプリに同梱するので、cargo run などで起動した\
                 開発用のビルドにはありません。macos/bundle.sh で組み立てたアプリで開いてください",
                "The licenses come bundled with the app, so a development build started with \
                 cargo run or similar doesn't have them. Open them from an app built with \
                 macos/bundle.sh",
                "라이선스는 앱에 포함되므로 cargo run 등으로 실행한 개발용 빌드에는 없습니다. \
                 macos/bundle.sh로 만든 앱에서 여세요"
            )
            .into(),
            cx,
        );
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
        open_welcome_on(None, Some(error), false, cx);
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
    if let Some(problem) = Settings::take_untold_problem(cx)
        .or_else(|| keymap::take_untold_problem(cx))
        .or_else(|| appearance::take_untold_problem(cx))
    {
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

fn welcome_title() -> String {
    tr_format!(
        "{APP_NAME} へようこそ",
        "Welcome to {APP_NAME}",
        "{APP_NAME} 시작하기"
    )
}

/// 画面の言語が変わるたびに、ウィンドウの題を付け直す。
fn retitle_with_language<V: 'static>(
    title: fn() -> String,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    cx.observe_global_in::<localization::Shown>(window, move |_, window, _| {
        window.set_window_title(&title());
    })
    .detach();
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
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, TestAppContext, VisualTestContext, point, px,
        size,
    };

    use super::{CloseProject, CloseWindow, EditRunConfigurations, open_project, open_welcome};
    use crate::localization::{self, Language};
    use crate::recent_projects::RecentProjectsStore;
    use crate::settings::Settings;
    use crate::terminal::Program;
    use crate::window_state::{FileWindowStateStore, SavedWindow, WindowMode, WindowStateStore};

    pub(super) fn setup(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::keymap::init);
        // 実際のユーザーデータには触れない。
        cx.update(|cx| RecentProjectsStore::init_with_file(None, cx));
        cx.update(|cx| crate::trust::TrustStore::init_with_file(None, cx));
        cx.update(|cx| WindowStateStore::init_with_file(None, cx));
        cx.update(|cx| FileWindowStateStore::init_with_file(None, cx));
        cx.update(|cx| crate::workbench::PaneStateStore::init_with_file(None, cx));
        cx.update(|cx| crate::workbench::SessionStore::init_with_file(None, cx));
        cx.update(|cx| crate::exclusions::ExclusionStore::init_with_file(None, cx));
        cx.update(|cx| crate::commit_panel::CommitPanelStore::init_with_file(None, cx));
        cx.update(|cx| crate::github::GithubStore::init_with_file(None, cx));
        cx.update(|cx| crate::test_runs::places::TestPlaceStore::init_with_file(None, cx));
        cx.update(|cx| crate::file_tree::SplitDirsStore::init_with_file(None, cx));
        cx.update(|cx| {
            crate::run_configurations::RunConfigurationStore::init_with_file(None, cx);
            crate::debugger::BreakpointStore::init_with_file(None, cx);
            crate::bookmarks::BookmarkStore::init_with_file(None, cx);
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
    fn open_windows_follow_the_chosen_language(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(|cx| Settings::init_with_file(None, cx));
        cx.update(localization::follow_settings);
        cx.update(open_welcome);
        let welcome = windows(cx)[0];
        cx.update(super::settings_window::open);
        let settings = windows(cx).into_iter().find(|it| *it != welcome).unwrap();
        cx.update_window(settings, |_, window, cx| {
            window.render_frame(cx);
            window.click("category:keymap", cx);
        })
        .unwrap();
        // 題と、操作の一覧の行。
        let shown = |cx: &mut TestAppContext| {
            let titles = [welcome, settings]
                .map(|handle| VisualTestContext::from_window(handle, cx).window_title());
            let row = cx
                .update_window(settings, |_, window, cx| {
                    window.render_frame(cx);
                    let row = window.find("operation:goToLine");
                    row.label().map(str::to_owned)
                })
                .unwrap();
            (titles, row.unwrap())
        };
        assert_eq!(shown(cx).1, "行へ移動…");

        cx.update(|cx| Settings::set_language(Some(Language::English), cx));
        cx.run_until_parked();

        let (titles, row) = shown(cx);
        assert_eq!(
            titles.map(Option::unwrap),
            ["Welcome to Taso Code", "Settings"]
        );
        assert_eq!(row, "Go to line…");
    }

    /// 開いた設定が手前に保たれているか。
    fn settings_float(cx: &mut TestAppContext, others: &[AnyWindowHandle]) -> bool {
        // フォーカスの移動は、描いたときに知らされる。
        for window in others {
            cx.update_window(*window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        cx.run_until_parked();
        cx.read(super::settings_window::floats)
    }

    #[gpui_kit::test]
    fn settings_stay_in_front_except_over_dialogs(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(|cx| Settings::init_with_file(None, cx));
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        cx.update(|cx| crate::trust::TrustStore::trust(dir.clone(), cx));
        cx.update(|cx| open_project(&dir, cx)).unwrap();
        let project = windows(cx)[0];
        cx.update(super::settings_window::open);
        let settings = windows(cx).into_iter().find(|it| *it != project).unwrap();
        cx.update_window(project, |_, window, _| window.activate_window())
            .unwrap();
        assert!(settings_float(cx, &[project]));

        // プロジェクトのダイアログが開いている間だけ、後ろに置く。
        cx.dispatch_action(project, EditRunConfigurations);
        assert!(!settings_float(cx, &[project]));
        cx.update_window(project, |_, window, cx| {
            window.render_frame(cx);
            window.click("cancel", cx);
        })
        .unwrap();
        crate::test_wait::wait_until(cx, |cx| settings_float(cx, &[project]));

        // ダイアログを出したままウィンドウが閉じても、手前に戻る。
        cx.dispatch_action(project, EditRunConfigurations);
        assert!(!settings_float(cx, &[project]));
        cx.update_window(project, |_, window, _| window.remove_window())
            .unwrap();
        assert!(settings_float(cx, &[settings]));
    }

    #[gpui_kit::test]
    fn settings_do_not_cover_the_trust_dialog_of_a_new_project(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(|cx| Settings::init_with_file(None, cx));
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        cx.update(open_welcome);
        cx.update(super::settings_window::open);
        assert_eq!(windows(cx).len(), 2);
        assert!(settings_float(cx, &[]));

        cx.update(|cx| open_project(&dir, cx)).unwrap();

        cx.run_until_parked();
        assert!(!settings_float(cx, &[]));
    }

    #[gpui_kit::test]
    fn settings_stay_behind_the_file_chooser(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(|cx| Settings::init_with_file(None, cx));
        cx.update(open_welcome);
        cx.update(super::settings_window::open);
        assert_eq!(windows(cx).len(), 2);
        assert!(settings_float(cx, &[]));

        cx.update(super::prompt_for_project);
        cx.run_until_parked();
        assert!(!settings_float(cx, &[]));

        cx.simulate_path_prompt_response(|_| None);
        assert!(settings_float(cx, &[]));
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

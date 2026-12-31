//! キーを割り当てられる操作の一覧と、組ごとのキー。
//!
//! VS Code の組は、公式の既定のキー（<https://code.visualstudio.com/docs/reference/default-keybindings>
//! と VS Code のソース）に合わせる。公式にキーのない操作は、VS Code の組のほかの操作と重ならなければ
//! `JetBrains` のキーを残し、重なるなら割り当てない。

use gpui_kit::Action;
use gpui_kit::component::input::{GoToDefinition, ShowCompletions, ShowHover, ToggleCodeActions};

use crate::call_hierarchy::ShowCallHierarchy;
use crate::debugger::panel as debug_panel;
use crate::editor_tabs::{
    self, AcceptCompletion, CompleteStatement, DeleteLine, DuplicateLine, ExpandSelection,
    FindUsages, FocusNextSplit, FocusPreviousSplit, GoBack, GoForward, GoToImplementation,
    GoToLine, GoToTypeDefinition, JoinLines, MoveLineDown, MoveLineUp, MoveTabToNextSplit,
    NextChange, OrganizeImports, PreviousChange, ReformatCode, RenameSymbol, RevertChange, Save,
    ShowStructure, ShrinkSelection, SplitDown, SplitRight, StartNewLine, StartNewLineBefore,
    ToggleBlockComment, ToggleBookmark, ToggleBreakpoint, ToggleCase, ToggleLineComment,
    TogglePreview, ToggleSplitPreview,
};
use crate::local_history;
use crate::localization::tr;
use crate::settings::KeymapScheme;
use crate::windows::{
    ClearAllIndexes, ClearProjectIndexes, CloseProject, CloseWindow, DebugTestAtCursor,
    EditRunConfigurations, FindInFiles, InstallCommandLineTool, OpenFiles, OpenProject,
    OpenSettings, PauseDebugging, Quit, RecentFiles, ReplaceInFiles, RerunFailedTests,
    ResumeDebugging, RevokeTrust, RunAllTests, RunConfigured, RunFileTests, RunTestAtCursor,
    SearchEverywhere, SelectOpenFile, ShowOpenSourceLicenses, StartDebugging, StepInto, StepOut,
    StepOver, StopRunning, StopTests, ToggleGit, ToggleProject, ToggleTerminal,
};
use crate::workbench::bookmarks::ShowBookmarks;
use crate::workbench::git_actions::{
    CommitFile, CompareChanges, CopyBranchName, CreateBranch, FetchRemotes, OpenGitPopup,
    PullBranch, PushBranch, RollBackChanges, ShowBranches, ShowFileHistory, ShowWorktrees,
    ToggleBlame, ToggleLinesStaged,
};
use crate::workbench::local_history::{ShowDeletedFiles, ShowLocalHistory};
use crate::workbench::ongoing::{AbortOperation, ContinueOperation, ResolveConflicts};
use crate::workbench::rebase::RebaseInteractively;
use crate::workbench::todos::ShowTodos;
use crate::{
    commit_panel, external_files, file_tree, file_window, git_log, github, rebase_dialog, run_tabs,
    settings, terminal, terminal_tabs,
};
use crate::{welcome, workbench};

/// すべてのウィンドウの最も外側の文脈（部品のルートのビュー）。文脈のない割り当てはどの文脈よりも
/// 優先されるので、どこでも効かせるものもここに割り当てる。
pub const ROOT: &str = "Root";
/// 部品のキー（⌘⌫ など）より優先するよう、部品と同じ深さの文脈に割り当てる。エディタの中の検索欄にも
/// 届くが、受ける側が、エディタにフォーカスがあるときだけ行う。
const EDITOR: &str = "EditorTabs > Input";
const EDITOR_TABS: &str = editor_tabs::CONTEXT;
/// ファイルの比較のタブ。
const DIFF: &str = "EditorTabs > Diff";
const WORKBENCH: &str = workbench::CONTEXT;
const FILE_WINDOW: &str = file_window::CONTEXT;
const TREE: &str = file_tree::CONTEXT;
/// ターミナルの中だけの文脈。VS Code のキーをシェルに渡す操作に、`JetBrains` のキーを残す。
const IN_TERMINAL: &str = "Workbench > Terminal";

/// ターミナルのツールウィンドウと、実行の出力の外。そこで使うキーと重なるものに使う。
pub const OUTSIDE_TERMINALS: &str = "Workbench && !Terminal && !TerminalTabs";

type KeyList = &'static [&'static str];

/// 操作が届く文脈と、そこで送るアクション。
pub struct Target {
    pub context: &'static str,
    pub action: Box<dyn Action>,
    jetbrains: KeyList,
    vscode: KeyList,
    /// vim の組でだけ、`JetBrains` と違うキーにするもの。
    vim: Option<KeyList>,
}

impl Target {
    /// vim の組でのキーを `keys` にする。
    fn vim(mut self, keys: KeyList) -> Self {
        self.vim = Some(keys);
        self
    }

    pub fn keys(&self, scheme: KeymapScheme) -> KeyList {
        match scheme {
            KeymapScheme::JetBrains => self.jetbrains,
            KeymapScheme::Vim => self.vim.unwrap_or(self.jetbrains),
            KeymapScheme::VsCode => self.vscode,
        }
    }

    /// 利用者が変えたキーを割り当てる文脈か。
    pub fn takes_overrides(&self) -> bool {
        self.context != IN_TERMINAL
    }
}

/// キーを割り当てられる操作。
pub struct Operation {
    /// 設定のファイルでの名前。保存に使うので変えない。
    pub id: &'static str,
    pub name: &'static str,
    /// どこでも検索から実行できるか。
    pub is_command: bool,
    pub targets: Vec<Target>,
}

impl Operation {
    /// 組での既定のキー。
    pub fn default_keys(&self, scheme: KeymapScheme) -> Vec<&'static str> {
        let mut keys = Vec::new();
        for key in self.targets.iter().flat_map(|target| target.keys(scheme)) {
            if !keys.contains(key) {
                keys.push(*key);
            }
        }
        keys
    }
}

/// 割り当てを変えられない、一覧や候補の中の移動。
pub struct Fixed {
    pub name: &'static str,
    pub context: &'static str,
    pub key: &'static str,
    pub action: Box<dyn Action>,
}

/// macOS では `macos`、ほかの OS では `other` のキー。
const fn os(macos: KeyList, other: KeyList) -> KeyList {
    if cfg!(target_os = "macos") {
        macos
    } else {
        other
    }
}

/// macOS にだけ割り当てる。
const fn macos(keys: KeyList) -> KeyList {
    os(keys, &[])
}

fn on(context: &'static str, action: impl Action, jetbrains: KeyList, vscode: KeyList) -> Target {
    Target {
        context,
        action: Box::new(action),
        jetbrains,
        vscode,
        vim: None,
    }
}

fn operation<const N: usize>(
    id: &'static str,
    name: &'static str,
    targets: [Target; N],
) -> Operation {
    Operation {
        id,
        name,
        is_command: false,
        targets: targets.into(),
    }
}

/// どこでも検索から実行できる操作。
fn command<const N: usize>(
    id: &'static str,
    name: &'static str,
    targets: [Target; N],
) -> Operation {
    Operation {
        is_command: true,
        ..operation(id, name, targets)
    }
}

/// エディタの操作。
fn edit(
    id: &'static str,
    name: &'static str,
    action: impl Action,
    jetbrains: KeyList,
    vscode: KeyList,
) -> Operation {
    command(id, name, [on(EDITOR, action, jetbrains, vscode)])
}

/// ファイルツリーの操作。
fn tree(
    id: &'static str,
    name: &'static str,
    action: impl Action,
    jetbrains: KeyList,
    vscode: KeyList,
) -> Operation {
    operation(id, name, [on(TREE, action, jetbrains, vscode)])
}

/// すべての操作。どこでも検索には、この順に出る。
pub fn operations() -> Vec<Operation> {
    let mut operations = editing();
    operations.extend(windows());
    operations.extend(git());
    operations.extend(switch_tabs());
    operations.extend(splits());
    operations.extend(tabs());
    operations.extend(file_tree_operations());
    operations
}

#[expect(clippy::too_many_lines, reason = "操作を並べた表")]
fn editing() -> Vec<Operation> {
    vec![
        // VS Code の ⇧⌘Enter は「上に新しい行」。
        edit(
            "completeStatement",
            tr!(
                "ステートメントを補完",
                "Complete current statement",
                "현재 문 완성"
            ),
            CompleteStatement,
            os(&["cmd-shift-enter"], &["ctrl-shift-enter"]),
            &[],
        ),
        edit(
            "reformatCode",
            tr!("コードを整形", "Reformat code", "코드 서식 지정"),
            ReformatCode,
            os(&["cmd-alt-l"], &["ctrl-alt-l"]),
            os(&["alt-shift-f"], &["ctrl-shift-i"]),
        ),
        edit(
            "organizeImports",
            tr!("インポートを整理", "Organize imports", "import 정리"),
            OrganizeImports,
            &["ctrl-alt-o"],
            &["alt-shift-o"],
        ),
        edit(
            "toggleLineComment",
            tr!(
                "行コメントの切り替え",
                "Toggle line comment",
                "줄 주석 전환"
            ),
            ToggleLineComment,
            os(&["cmd-/"], &["ctrl-/"]),
            os(&["cmd-/"], &["ctrl-/"]),
        ),
        edit(
            "toggleBlockComment",
            tr!(
                "ブロックコメントの切り替え",
                "Toggle block comment",
                "블록 주석 전환"
            ),
            ToggleBlockComment,
            os(&["cmd-alt-/"], &["ctrl-shift-/"]),
            os(&["alt-shift-a"], &["ctrl-shift-a"]),
        ),
        // macOS は、既定で ⌃Space を入力ソースの切り替えに使う。
        edit(
            "showCompletions",
            tr!("候補を表示", "Show completions", "자동 완성 표시"),
            ShowCompletions,
            &["ctrl-space", "alt-escape"],
            os(
                &["ctrl-space", "alt-escape", "cmd-i"],
                &["ctrl-space", "ctrl-i"],
            ),
        ),
        edit(
            "showHover",
            tr!("説明を表示", "Show documentation", "설명 표시"),
            ShowHover,
            os(&["f1", "ctrl-j"], &["f1"]),
            os(&["cmd-k cmd-i"], &["ctrl-k ctrl-i"]),
        ),
        // ⌘. は部品の既定のキー。
        edit(
            "showCodeActions",
            tr!(
                "修正や変換の候補を表示",
                "Show code actions",
                "코드 작업 표시"
            ),
            ToggleCodeActions,
            os(&["cmd-.", "alt-enter"], &["ctrl-.", "alt-enter"]),
            os(&["cmd-."], &["ctrl-."]),
        ),
        // ファイルツリーの名前の変更と同じキー。
        command(
            "renameSymbol",
            tr!("名前を変更…", "Rename…", "이름 바꾸기…"),
            [on(EDITOR_TABS, RenameSymbol, &["shift-f6", "f2"], &["f2"])],
        ),
        edit(
            "goToDefinition",
            tr!("宣言へ移動", "Go to declaration", "선언으로 이동"),
            GoToDefinition,
            os(&["cmd-b"], &["ctrl-b"]),
            &["f12"],
        ),
        edit(
            "goToImplementation",
            tr!("実装へ移動", "Go to implementation", "구현으로 이동"),
            GoToImplementation,
            os(&["cmd-alt-b"], &["ctrl-alt-b"]),
            os(&["cmd-f12"], &["ctrl-f12"]),
        ),
        // VS Code の公式にはキーがない。
        edit(
            "goToTypeDefinition",
            tr!("型定義へ移動", "Go to type definition", "타입 정의로 이동"),
            GoToTypeDefinition,
            &["ctrl-shift-b"],
            &["ctrl-shift-b"],
        ),
        edit(
            "findUsages",
            tr!("使用箇所を検索", "Find usages", "사용 위치 찾기"),
            FindUsages,
            &["alt-f7"],
            &["shift-f12"],
        ),
        edit(
            "callHierarchy",
            tr!("呼び出し階層", "Call hierarchy", "호출 계층 구조"),
            ShowCallHierarchy,
            &["ctrl-alt-h"],
            &["shift-alt-h"],
        ),
        edit(
            "goToLine",
            tr!("行へ移動…", "Go to line…", "줄로 이동…"),
            GoToLine,
            os(&["cmd-l"], &["ctrl-g"]),
            &["ctrl-g"],
        ),
        command(
            "fileStructure",
            tr!("ファイルの構造", "File structure", "파일 구조"),
            [on(
                EDITOR_TABS,
                ShowStructure,
                os(&["cmd-f12"], &["ctrl-f12"]),
                os(&["cmd-shift-o"], &["ctrl-shift-o"]),
            )],
        ),
        // VS Code は、移るだけの F5 と、変更前も見せる F3 を分けている。
        edit(
            "nextChange",
            tr!("次の変更", "Next change", "다음 변경 사항"),
            NextChange,
            &["ctrl-alt-shift-down"],
            &["alt-f3", "alt-f5"],
        ),
        edit(
            "previousChange",
            tr!("前の変更", "Previous change", "이전 변경 사항"),
            PreviousChange,
            &["ctrl-alt-shift-up"],
            &["alt-shift-f3", "alt-shift-f5"],
        ),
        // JetBrains の ⌥⌘Z は、ファイルのロールバックに使っている。
        edit(
            "revertChange",
            tr!(
                "カーソルの行の変更を元に戻す",
                "Revert change at cursor",
                "커서 위치의 변경 사항 되돌리기"
            ),
            RevertChange,
            &[],
            os(&["cmd-k cmd-r"], &["ctrl-k ctrl-r"]),
        ),
        command(
            "goBack",
            tr!("戻る", "Back", "뒤로"),
            [on(
                EDITOR_TABS,
                GoBack,
                os(&["cmd-alt-left", "cmd-["], &["ctrl-alt-left"]),
                os(&["ctrl--"], &["ctrl-alt--"]),
            )],
        ),
        command(
            "goForward",
            tr!("進む", "Forward", "앞으로"),
            [on(
                EDITOR_TABS,
                GoForward,
                os(&["cmd-alt-right", "cmd-]"], &["ctrl-alt-right"]),
                &["ctrl-shift--"],
            )],
        ),
        command(
            "recentFiles",
            tr!("最近のファイル", "Recent files", "최근 파일"),
            [
                on(WORKBENCH, RecentFiles, macos(&["cmd-e"]), &["ctrl-tab"]),
                on(IN_TERMINAL, RecentFiles, &[], macos(&["cmd-e"])),
            ],
        ),
        edit(
            "duplicateLine",
            tr!("行を複製", "Duplicate line", "줄 복제"),
            DuplicateLine,
            os(&["cmd-d"], &["ctrl-d"]),
            os(&["alt-shift-down"], &["ctrl-alt-shift-down"]),
        ),
        // JetBrains の Ctrl+Y は、macOS 以外の部品がやり直しに使っている。
        edit(
            "deleteLine",
            tr!("行を削除", "Delete line", "줄 삭제"),
            DeleteLine,
            os(&["cmd-backspace"], &["ctrl-shift-k"]),
            os(&["cmd-shift-k"], &["ctrl-shift-k"]),
        ),
        edit(
            "moveLineUp",
            tr!("行を上へ移動", "Move line up", "줄을 위로 이동"),
            MoveLineUp,
            &["alt-shift-up"],
            &["alt-up"],
        ),
        edit(
            "moveLineDown",
            tr!("行を下へ移動", "Move line down", "줄을 아래로 이동"),
            MoveLineDown,
            &["alt-shift-down"],
            &["alt-down"],
        ),
        edit(
            "joinLines",
            tr!("行を連結", "Join lines", "줄 합치기"),
            JoinLines,
            &["ctrl-shift-j"],
            os(&["ctrl-j"], &["ctrl-shift-j"]),
        ),
        edit(
            "startNewLine",
            tr!("下に新しい行", "New line below", "아래에 새 줄"),
            StartNewLine,
            &["shift-enter"],
            os(&["cmd-enter"], &["ctrl-enter"]),
        ),
        edit(
            "startNewLineBefore",
            tr!("上に新しい行", "New line above", "위에 새 줄"),
            StartNewLineBefore,
            os(&["cmd-alt-enter"], &["ctrl-alt-enter"]),
            os(&["cmd-shift-enter"], &["ctrl-shift-enter"]),
        ),
        edit(
            "toggleCase",
            tr!("大文字・小文字の切り替え", "Toggle case", "대소문자 전환"),
            ToggleCase,
            os(&["cmd-shift-u"], &["ctrl-shift-u"]),
            os(&["cmd-shift-u"], &["ctrl-shift-u"]),
        ),
        edit(
            "expandSelection",
            tr!("選択範囲を拡張", "Extend selection", "선택 영역 확장"),
            ExpandSelection,
            &["alt-up"],
            os(
                &["ctrl-shift-cmd-right", "ctrl-shift-right"],
                &["alt-shift-right"],
            ),
        ),
        edit(
            "shrinkSelection",
            tr!("選択範囲を縮小", "Shrink selection", "선택 영역 축소"),
            ShrinkSelection,
            &["alt-down"],
            os(
                &["ctrl-shift-cmd-left", "ctrl-shift-left"],
                &["alt-shift-left"],
            ),
        ),
        command(
            "save",
            tr!("保存", "Save", "저장"),
            [on(
                EDITOR_TABS,
                Save,
                os(&["cmd-s"], &["ctrl-s"]),
                os(&["cmd-s"], &["ctrl-s"]),
            )],
        ),
        close_tab(),
        // JetBrains には決まったキーがないので、VS Code と同じキーにする。
        command(
            "togglePreview",
            tr!(
                "エディタとプレビューの切り替え",
                "Toggle editor and preview",
                "편집기/미리보기 전환"
            ),
            [on(
                EDITOR_TABS,
                TogglePreview,
                os(&["cmd-shift-v"], &["ctrl-shift-v"]),
                os(&["cmd-shift-v"], &["ctrl-shift-v"]),
            )],
        ),
        command(
            "splitPreview",
            tr!(
                "エディタとプレビューを並べて表示",
                "Show editor and preview side by side",
                "편집기와 미리보기를 나란히 표시"
            ),
            [on(
                EDITOR_TABS,
                ToggleSplitPreview,
                &[],
                os(&["cmd-k v"], &["ctrl-k v"]),
            )],
        ),
    ]
}

/// エディタのあるウィンドウでは前面のタブを閉じる（タブがなければウィンドウを閉じる）。ツール
/// ウィンドウにフォーカスがあればそれを閉じ、ターミナル・実行・デバッグでは前面のタブを閉じる。
fn close_tab() -> Operation {
    let window = os(&["cmd-w"], &["ctrl-w"]);
    // Ctrl だけの組み合わせはシェルが使う。
    let terminal = os(&["cmd-w"], &["ctrl-shift-w"]);
    command(
        "closeTab",
        tr!("タブを閉じる", "Close tab", "탭 닫기"),
        [
            on(EDITOR_TABS, editor_tabs::CloseTab, window, window),
            on(WORKBENCH, editor_tabs::CloseTab, window, window),
            on(FILE_WINDOW, editor_tabs::CloseTab, window, window),
            on(
                terminal_tabs::CONTEXT,
                terminal_tabs::CloseTab,
                terminal,
                terminal,
            ),
            on(
                run_tabs::CONTEXT,
                terminal_tabs::CloseTab,
                terminal,
                terminal,
            ),
            on(
                debug_panel::CONTEXT,
                terminal_tabs::CloseTab,
                terminal,
                terminal,
            ),
        ],
    )
}

#[expect(clippy::too_many_lines, reason = "操作を並べた表")]
fn windows() -> Vec<Operation> {
    let open = os(&["cmd-o"], &["ctrl-o"]);
    let open_settings = os(&["cmd-,"], &["ctrl-,"]);
    let quit = os(&["cmd-q"], &["ctrl-q"]);
    let close = os(&["cmd-w"], &["ctrl-w"]);
    let close_vscode = os(&["cmd-w", "cmd-shift-w"], &["ctrl-w"]);
    vec![
        command(
            "run",
            tr!("実行", "Run", "실행"),
            [on(
                WORKBENCH,
                RunConfigured,
                macos(&["ctrl-r"]),
                &["ctrl-f5"],
            )],
        ),
        command(
            "stop",
            tr!("停止", "Stop", "중지"),
            [
                on(WORKBENCH, StopRunning, macos(&["cmd-f2"]), &["shift-f5"]),
                on(IN_TERMINAL, StopRunning, &[], macos(&["cmd-f2"])),
            ],
        ),
        command(
            "debug",
            tr!("デバッグ", "Debug", "디버그"),
            // ⌃D は、シェルでは入力の終わり、vim では下へ半画面。
            [on(
                OUTSIDE_TERMINALS,
                StartDebugging,
                macos(&["ctrl-d"]),
                &["f5"],
            )
            .vim(&[])],
        ),
        command(
            "resumeDebugging",
            tr!("デバッグを再開", "Resume debugging", "디버그 재개"),
            [on(WORKBENCH, ResumeDebugging, &["f9"], &[])],
        ),
        command(
            "pauseDebugging",
            tr!("デバッグを一時停止", "Pause debugging", "디버그 일시 중지"),
            [on(WORKBENCH, PauseDebugging, &[], &["f6"])],
        ),
        command(
            "stepOver",
            tr!("ステップオーバー", "Step over", "스텝 오버"),
            [on(WORKBENCH, StepOver, &["f8"], &["f10"])],
        ),
        command(
            "stepInto",
            tr!("ステップイン", "Step into", "스텝 인"),
            [on(WORKBENCH, StepInto, &["f7"], &["f11"])],
        ),
        command(
            "stepOut",
            tr!("ステップアウト", "Step out", "스텝 아웃"),
            [on(WORKBENCH, StepOut, &["shift-f8"], &["shift-f11"])],
        ),
        command(
            "toggleBreakpoint",
            tr!(
                "ブレークポイントを切り替え",
                "Toggle breakpoint",
                "브레이크포인트 전환"
            ),
            [on(
                EDITOR_TABS,
                ToggleBreakpoint,
                os(&["cmd-f8"], &["ctrl-f8"]),
                &["f9"],
            )],
        ),
        // JetBrains のキーは、Windows・Linux では「構成を実行」と同じ並びの F10。
        command(
            "runTestAtCursor",
            tr!(
                "カーソルの位置のテストを実行",
                "Run test at cursor",
                "커서 위치의 테스트 실행"
            ),
            [on(
                WORKBENCH,
                RunTestAtCursor,
                os(&["ctrl-shift-r"], &["ctrl-shift-f10"]),
                os(&["cmd-; c"], &["ctrl-; c"]),
            )],
        ),
        command(
            "debugTestAtCursor",
            tr!(
                "カーソルの位置のテストをデバッグ",
                "Debug test at cursor",
                "커서 위치의 테스트 디버그"
            ),
            [on(
                WORKBENCH,
                DebugTestAtCursor,
                macos(&["ctrl-shift-d"]),
                os(&["cmd-; cmd-c"], &["ctrl-; ctrl-c"]),
            )],
        ),
        command(
            "runFileTests",
            tr!(
                "ファイルのテストを実行",
                "Run tests in file",
                "파일의 테스트 실행"
            ),
            [on(
                WORKBENCH,
                RunFileTests,
                &[],
                os(&["cmd-; f"], &["ctrl-; f"]),
            )],
        ),
        command(
            "runAllTests",
            tr!("すべてのテストを実行", "Run all tests", "모든 테스트 실행"),
            [on(
                WORKBENCH,
                RunAllTests,
                &[],
                os(&["cmd-; a"], &["ctrl-; a"]),
            )],
        ),
        command(
            "rerunFailedTests",
            tr!(
                "失敗したテストだけを実行",
                "Rerun failed tests",
                "실패한 테스트만 다시 실행"
            ),
            [on(
                WORKBENCH,
                RerunFailedTests,
                &[],
                os(&["cmd-; e"], &["ctrl-; e"]),
            )],
        ),
        command(
            "stopTests",
            tr!("テストを停止", "Stop tests", "테스트 중지"),
            [on(
                WORKBENCH,
                StopTests,
                &[],
                os(&["cmd-; cmd-x"], &["ctrl-; ctrl-x"]),
            )],
        ),
        command(
            "editRunConfigurations",
            tr!(
                "実行の構成を編集…",
                "Edit run configurations…",
                "실행 구성 편집…"
            ),
            [on(WORKBENCH, EditRunConfigurations, &[], &[])],
        ),
        command(
            "toggleProject",
            tr!("プロジェクトのツリー", "Project tree", "프로젝트 트리"),
            [on(
                WORKBENCH,
                ToggleProject,
                macos(&["cmd-1"]),
                os(&["cmd-shift-e"], &["ctrl-shift-e"]),
            )],
        ),
        command(
            "findInFiles",
            tr!("ファイルの中身を検索", "Find in files", "파일에서 찾기"),
            [on(
                WORKBENCH,
                FindInFiles,
                macos(&["cmd-shift-f"]),
                os(&["cmd-shift-f"], &["ctrl-shift-f"]),
            )],
        ),
        command(
            "replaceInFiles",
            tr!(
                "ファイルの中身を置換",
                "Replace in files",
                "파일에서 바꾸기"
            ),
            [on(
                WORKBENCH,
                ReplaceInFiles,
                macos(&["cmd-shift-r"]),
                os(&["cmd-shift-h"], &["ctrl-shift-h"]),
            )],
        ),
        // JetBrains の macOS 以外のキー（F11）は、VS Code では「ステップイン」。
        command(
            "toggleBookmark",
            tr!("ブックマークを切り替え", "Toggle bookmark", "북마크 전환"),
            [on(
                EDITOR_TABS,
                ToggleBookmark,
                os(&["f3"], &["f11"]),
                macos(&["f3"]),
            )],
        ),
        command(
            "showBookmarks",
            tr!("ブックマークの一覧", "Bookmarks list", "북마크 목록"),
            [on(
                WORKBENCH,
                ShowBookmarks,
                os(&["cmd-f3"], &["shift-f11"]),
                macos(&["cmd-f3"]),
            )],
        ),
        command(
            "showTodos",
            tr!("TODO の一覧", "TODO list", "TODO 목록"),
            [on(WORKBENCH, ShowTodos, &[], &[])],
        ),
        command(
            "showLocalHistory",
            tr!("ローカル履歴", "Local history", "로컬 기록"),
            [on(WORKBENCH, ShowLocalHistory, &[], &[])],
        ),
        command(
            "showDeletedFiles",
            tr!("削除したファイル", "Deleted files", "삭제된 파일"),
            [on(WORKBENCH, ShowDeletedFiles, &[], &[])],
        ),
        command(
            "toggleGit",
            "Git",
            [
                on(WORKBENCH, ToggleGit, macos(&["cmd-9"]), &["ctrl-shift-g"]),
                on(IN_TERMINAL, ToggleGit, &[], macos(&["cmd-9"])),
            ],
        ),
        command(
            "toggleTerminal",
            tr!("ターミナル", "Terminal", "터미널"),
            [
                on(WORKBENCH, ToggleTerminal, &["alt-f12"], &["ctrl-`"]),
                on(IN_TERMINAL, ToggleTerminal, &[], &["alt-f12"]),
            ],
        ),
        command(
            "refreshGithub",
            tr!(
                "GitHub から読み直す",
                "Refresh from GitHub",
                "GitHub에서 새로 고침"
            ),
            [on(
                github::CONTEXT,
                github::Refresh,
                os(&["cmd-r"], &["f5"]),
                // VS Code の F5 は、デバッグ。
                os(&["cmd-r"], &["ctrl-r"]),
            )],
        ),
        command(
            "selectOpenFile",
            tr!(
                "開いているファイルをツリーで表示",
                "Select open file in tree",
                "열린 파일을 트리에서 표시"
            ),
            [on(WORKBENCH, SelectOpenFile, &["alt-f1"], &["alt-f1"])],
        ),
        command(
            "clearProjectIndexes",
            tr!(
                "このプロジェクトの索引を消して作り直す",
                "Clear and rebuild project indexes",
                "프로젝트 색인 지우고 다시 만들기"
            ),
            [on(WORKBENCH, ClearProjectIndexes, &[], &[])],
        ),
        command(
            "clearAllIndexes",
            tr!(
                "すべての索引を消す…",
                "Clear all indexes…",
                "모든 색인 지우기…"
            ),
            [on(WORKBENCH, ClearAllIndexes, &[], &[])],
        ),
        // VS Code の macOS の ⌘O は、ファイルとフォルダのどちらも開く。
        command(
            "openProject",
            tr!("プロジェクトを開く…", "Open project…", "프로젝트 열기…"),
            [on(
                ROOT,
                OpenProject,
                open,
                os(&["cmd-o"], &["ctrl-k ctrl-o"]),
            )],
        ),
        command(
            "openFiles",
            tr!("ファイルを開く…", "Open files…", "파일 열기…"),
            [on(ROOT, OpenFiles, &[], os(&[], &["ctrl-o"]))],
        ),
        command(
            "closeProject",
            tr!("プロジェクトを閉じる", "Close project", "프로젝트 닫기"),
            [on(
                WORKBENCH,
                CloseProject,
                &[],
                os(&["cmd-k f"], &["ctrl-k f"]),
            )],
        ),
        command(
            "openSettings",
            tr!("設定…", "Settings…", "설정…"),
            [on(ROOT, OpenSettings, open_settings, open_settings)],
        ),
        command(
            "installCommandLineTool",
            tr!(
                "コマンドラインツールを入れる…",
                "Install command-line tool…",
                "명령줄 도구 설치…"
            ),
            [on(ROOT, InstallCommandLineTool, &[], &[])],
        ),
        command(
            "showOpenSourceLicenses",
            tr!(
                "オープンソースライセンス",
                "Open source licenses",
                "오픈 소스 라이선스"
            ),
            [on(ROOT, ShowOpenSourceLicenses, &[], &[])],
        ),
        // JetBrains ではファイルと操作で画面が分かれるが、ここでは 1 つの検索で探せる。
        operation(
            "searchEverywhere",
            tr!("どこでも検索", "Search everywhere", "전체 검색"),
            [on(
                WORKBENCH,
                SearchEverywhere,
                macos(&["cmd-shift-a", "cmd-shift-o"]),
                os(
                    &["cmd-p", "cmd-shift-p", "f1"],
                    &["ctrl-p", "ctrl-shift-p", "f1"],
                ),
            )],
        ),
        operation(
            "revokeTrust",
            tr!(
                "このプロジェクトの信頼を取り消す",
                "Revoke project trust",
                "프로젝트 신뢰 취소"
            ),
            [on(WORKBENCH, RevokeTrust, &[], &[])],
        ),
        operation(
            "closeWindow",
            tr!("ウィンドウを閉じる", "Close window", "창 닫기"),
            [
                on(welcome::CONTEXT, CloseWindow, close, close_vscode),
                on(settings::view::CONTEXT, CloseWindow, close, close_vscode),
                on(WORKBENCH, CloseWindow, &[], macos(&["cmd-shift-w"])),
                on(FILE_WINDOW, CloseWindow, &[], macos(&["cmd-shift-w"])),
            ],
        ),
        operation(
            "quit",
            tr!("アプリを終了", "Quit", "앱 종료"),
            [on(ROOT, Quit, quit, quit)],
        ),
    ]
}

/// Git の操作。VS Code には、選択した行のステージのほかは、公式の既定のキーがない。
#[expect(clippy::too_many_lines, reason = "操作を並べた表")]
fn git() -> Vec<Operation> {
    // Linux の Ctrl+V は貼り付けなので、JetBrains の Windows・Linux と同じキーにする。
    let popup = os(&["ctrl-v"], &["alt-`"]);
    let rollback = macos(&["cmd-alt-z"]);
    let pull = macos(&["cmd-t"]);
    let diff = macos(&["cmd-d"]);
    vec![
        command(
            "gitPopup",
            tr!(
                "Git: 操作のポップアップ…",
                "Git: Operations popup…",
                "Git: 작업 팝업…"
            ),
            // vim の Ctrl+V は、矩形の選択。
            [on(WORKBENCH, OpenGitPopup, popup, popup).vim(os(&["ctrl-shift-v"], &["alt-`"]))],
        ),
        // VS Code の ⌘K は、続けて押すキーの 1 つ目。
        command(
            "gitCommit",
            tr!("Git: コミット…", "Git: Commit…", "Git: 커밋…"),
            [on(
                WORKBENCH,
                workbench::OpenCommitPanel,
                macos(&["cmd-k"]),
                &[],
            )],
        ),
        command(
            "gitCommitFile",
            tr!(
                "Git: ファイルのコミット…",
                "Git: Commit file…",
                "Git: 파일 커밋…"
            ),
            [on(WORKBENCH, CommitFile, &[], &[])],
        ),
        command(
            "gitStash",
            tr!(
                "Git: 変更のスタッシュ…",
                "Git: Stash changes…",
                "Git: 변경 사항 스태시…"
            ),
            [on(WORKBENCH, workbench::StashChanges, &[], &[])],
        ),
        command(
            "gitUnstash",
            tr!(
                "Git: 変更のスタッシュ解除…",
                "Git: Unstash changes…",
                "Git: 변경 사항 스태시 해제…"
            ),
            [on(WORKBENCH, workbench::ShowStashes, &[], &[])],
        ),
        command(
            "gitPull",
            tr!("Git: プル", "Git: Pull", "Git: 풀"),
            // ⌘T は、ターミナルでは新しいタブ。
            [on(OUTSIDE_TERMINALS, PullBranch, pull, pull)],
        ),
        // VS Code の ⇧⌘K は、行の削除。
        command(
            "gitPush",
            tr!("Git: プッシュ…", "Git: Push…", "Git: 푸시…"),
            [on(WORKBENCH, PushBranch, macos(&["cmd-shift-k"]), &[])],
        ),
        command(
            "gitFetch",
            tr!("Git: フェッチ", "Git: Fetch", "Git: 페치"),
            [on(WORKBENCH, FetchRemotes, &[], &[])],
        ),
        command(
            "gitRollback",
            tr!("Git: ロールバック…", "Git: Roll back…", "Git: 롤백…"),
            [on(WORKBENCH, RollBackChanges, rollback, rollback)],
        ),
        // ⌘D は、エディタとツリーでは複製。
        command(
            "gitDiff",
            tr!("Git: 差分を表示", "Git: Show diff", "Git: 차이 보기"),
            [
                on(git_log::CONTEXT, CompareChanges, diff, diff),
                on(commit_panel::LIST, CompareChanges, diff, diff),
                on(WORKBENCH, CompareChanges, &[], &[]),
            ],
        ),
        // JetBrains の「Git に追加」と、VS Code の「選択した範囲をステージする」のキー。
        command(
            "gitToggleLines",
            tr!(
                "Git: 選択した行のステージの切り替え",
                "Git: Toggle staging of selected lines",
                "Git: 선택한 줄의 스테이지 전환"
            ),
            [on(
                DIFF,
                ToggleLinesStaged,
                os(&["cmd-alt-a"], &["ctrl-alt-a"]),
                os(&["cmd-k cmd-alt-s"], &["ctrl-k ctrl-alt-s"]),
            )],
        ),
        command(
            "gitHistory",
            tr!(
                "Git: ファイルの履歴を表示",
                "Git: Show file history",
                "Git: 파일 기록 보기"
            ),
            [on(WORKBENCH, ShowFileHistory, &[], &[])],
        ),
        command(
            "gitBlame",
            tr!(
                "Git: Blame の注釈の切り替え",
                "Git: Toggle blame annotations",
                "Git: Blame 주석 전환"
            ),
            [on(WORKBENCH, ToggleBlame, &[], &[])],
        ),
        command(
            "gitBranches",
            tr!("Git: ブランチ…", "Git: Branches…", "Git: 브랜치…"),
            [on(WORKBENCH, ShowBranches, &[], &[])],
        ),
        command(
            "gitNewBranch",
            tr!(
                "Git: 新しいブランチ…",
                "Git: New branch…",
                "Git: 새 브랜치…"
            ),
            [on(WORKBENCH, CreateBranch, &[], &[])],
        ),
        command(
            "gitResolveConflicts",
            tr!(
                "Git: 競合を解決…",
                "Git: Resolve conflicts…",
                "Git: 충돌 해결…"
            ),
            [on(WORKBENCH, ResolveConflicts, &[], &[])],
        ),
        command(
            "gitContinue",
            tr!(
                "Git: マージやリベースなどを続ける",
                "Git: Continue merge, rebase, etc.",
                "Git: 병합·리베이스 등 계속"
            ),
            [on(WORKBENCH, ContinueOperation, &[], &[])],
        ),
        command(
            "gitAbort",
            tr!(
                "Git: マージやリベースなどを中止…",
                "Git: Abort merge, rebase, etc.…",
                "Git: 병합·리베이스 등 중단…"
            ),
            [on(WORKBENCH, AbortOperation, &[], &[])],
        ),
        command(
            "gitInteractiveRebase",
            tr!(
                "Git: 選んだコミットから対話的にリベース…",
                "Git: Interactive rebase from selected commit…",
                "Git: 선택한 커밋부터 대화형 리베이스…"
            ),
            [on(WORKBENCH, RebaseInteractively, &[], &[])],
        ),
        command(
            "gitWorktrees",
            tr!("Git: ワークツリー…", "Git: Worktrees…", "Git: 워크트리…"),
            [on(WORKBENCH, ShowWorktrees, &[], &[])],
        ),
        command(
            "gitCopyBranchName",
            tr!(
                "Git: ブランチ名をコピー",
                "Git: Copy branch name",
                "Git: 브랜치 이름 복사"
            ),
            [on(WORKBENCH, CopyBranchName, &[], &[])],
        ),
    ]
}

/// タブを切り替える操作。どのタブの並びでも、同じキーを使う。
fn switch_tabs() -> [Operation; 2] {
    [next_tab(), previous_tab()]
}

fn next_tab() -> Operation {
    // Ctrl+Tab は、ターミナルと実行ではシェルに譲る。VS Code では、最近のファイルに使う。
    let editor = os(&["cmd-shift-]", "ctrl-tab"], &["ctrl-pagedown", "ctrl-tab"]);
    let vscode = os(&["cmd-shift-]", "cmd-alt-right"], &["ctrl-pagedown"]);
    let terminal = os(&["cmd-shift-]"], &["ctrl-pagedown"]);
    operation(
        "nextTab",
        tr!("次のタブ", "Next tab", "다음 탭"),
        [
            on(EDITOR_TABS, editor_tabs::NextTab, editor, vscode),
            // ツリーなどにフォーカスがあるときも、エディタのタブを切り替える。
            on(OUTSIDE_TERMINALS, editor_tabs::NextTab, editor, vscode),
            on(FILE_WINDOW, editor_tabs::NextTab, editor, vscode),
            on(
                terminal_tabs::CONTEXT,
                terminal_tabs::NextTab,
                terminal,
                terminal,
            ),
            on(
                run_tabs::CONTEXT,
                terminal_tabs::NextTab,
                terminal,
                terminal,
            ),
            on(
                debug_panel::CONTEXT,
                terminal_tabs::NextTab,
                editor,
                terminal,
            ),
        ],
    )
}

fn previous_tab() -> Operation {
    let editor = os(
        &["cmd-shift-[", "ctrl-shift-tab"],
        &["ctrl-pageup", "ctrl-shift-tab"],
    );
    let vscode = os(&["cmd-shift-[", "cmd-alt-left"], &["ctrl-pageup"]);
    let terminal = os(&["cmd-shift-["], &["ctrl-pageup"]);
    operation(
        "previousTab",
        tr!("前のタブ", "Previous tab", "이전 탭"),
        [
            on(EDITOR_TABS, editor_tabs::PreviousTab, editor, vscode),
            // ツリーなどにフォーカスがあるときも、エディタのタブを切り替える。
            on(OUTSIDE_TERMINALS, editor_tabs::PreviousTab, editor, vscode),
            on(FILE_WINDOW, editor_tabs::PreviousTab, editor, vscode),
            on(
                terminal_tabs::CONTEXT,
                terminal_tabs::PreviousTab,
                terminal,
                terminal,
            ),
            on(
                run_tabs::CONTEXT,
                terminal_tabs::PreviousTab,
                terminal,
                terminal,
            ),
            on(
                debug_panel::CONTEXT,
                terminal_tabs::PreviousTab,
                editor,
                terminal,
            ),
        ],
    )
}

/// エディタの分割の操作。
fn splits() -> [Operation; 5] {
    let split = |id, name, action: Target| command(id, name, [action]);
    [
        split(
            "splitRight",
            tr!(
                "エディタを右に分割",
                "Split editor right",
                "편집기를 오른쪽으로 분할"
            ),
            on(EDITOR_TABS, SplitRight, &[], os(&["cmd-\\"], &["ctrl-\\"])),
        ),
        split(
            "splitDown",
            tr!(
                "エディタを下に分割",
                "Split editor down",
                "편집기를 아래로 분할"
            ),
            on(
                EDITOR_TABS,
                SplitDown,
                &[],
                os(&["cmd-k cmd-\\"], &["ctrl-k ctrl-\\"]),
            ),
        ),
        split(
            "focusNextSplit",
            tr!("次の分割へ移動", "Go to next split", "다음 분할로 이동"),
            on(
                EDITOR_TABS,
                FocusNextSplit,
                &["alt-tab"],
                os(&["cmd-k cmd-right"], &["ctrl-k ctrl-right"]),
            ),
        ),
        split(
            "focusPreviousSplit",
            tr!("前の分割へ移動", "Go to previous split", "이전 분할로 이동"),
            on(
                EDITOR_TABS,
                FocusPreviousSplit,
                &["alt-shift-tab"],
                os(&["cmd-k cmd-left"], &["ctrl-k ctrl-left"]),
            ),
        ),
        split(
            "moveTabToNextSplit",
            tr!(
                "タブを次の分割へ移す",
                "Move tab to next split",
                "탭을 다음 분할로 옮기기"
            ),
            on(
                EDITOR_TABS,
                MoveTabToNextSplit,
                &[],
                os(&["cmd-ctrl-right"], &["ctrl-alt-right"]),
            ),
        ),
    ]
}

/// ターミナル・Git のログの操作。
fn tabs() -> Vec<Operation> {
    // Ctrl+C・Ctrl+V・Ctrl+T はシェルが使う。
    let copy = os(&["cmd-c"], &["ctrl-shift-c"]);
    let paste = os(&["cmd-v"], &["ctrl-shift-v"]);
    // VS Code の ⌃⇧` は、フォーカスがターミナルの中にあるときの操作なのでシェルに譲る。
    let new = os(&["cmd-t"], &["ctrl-shift-t"]);
    let commit = os(&["cmd-enter"], &["ctrl-enter"]);
    let find = os(&["cmd-f"], &["ctrl-f"]);
    vec![
        operation(
            "newTerminal",
            tr!(
                "ターミナル: 新しいタブ",
                "Terminal: New tab",
                "터미널: 새 탭"
            ),
            [on(terminal_tabs::CONTEXT, terminal_tabs::NewTab, new, new)],
        ),
        operation(
            "terminalCopy",
            tr!("ターミナル: コピー", "Terminal: Copy", "터미널: 복사"),
            [on(terminal::CONTEXT, terminal::Copy, copy, copy)],
        ),
        operation(
            "terminalPaste",
            tr!(
                "ターミナル: 貼り付け",
                "Terminal: Paste",
                "터미널: 붙여넣기"
            ),
            [on(terminal::CONTEXT, terminal::Paste, paste, paste)],
        ),
        operation(
            "searchCommits",
            tr!(
                "Git のログ: 検索欄へ移動",
                "Git log: Go to search field",
                "Git 로그: 검색란으로 이동"
            ),
            [on(git_log::CONTEXT, git_log::FocusSearch, find, find)],
        ),
        operation(
            "searchGithub",
            tr!(
                "GitHub の一覧: 検索欄へ移動",
                "GitHub list: Go to search field",
                "GitHub 목록: 검색란으로 이동"
            ),
            [on(github::LIST, github::FocusSearch, find, find)],
        ),
        operation(
            "commitChanges",
            tr!("コミットを実行", "Commit changes", "변경 사항 커밋"),
            [
                on(commit_panel::CONTEXT, commit_panel::Commit, commit, commit),
                // メッセージの欄では、部品の改行の割り当てより優先する。
                on("CommitPanel > Input", commit_panel::Commit, commit, commit),
            ],
        ),
    ]
}

#[expect(clippy::too_many_lines, reason = "操作を並べた表")]
fn file_tree_operations() -> Vec<Operation> {
    use file_tree::ToggleSelected;
    use file_tree::actions::{
        Copy, CopyPath, CopyRelativePath, Cut, Duplicate, MoveToTrash, NewDirectory, NewFile,
        Paste, Redo, Rename, SelectAll, Undo,
    };

    let new = os(&["cmd-n"], &["ctrl-n"]);
    let cut = os(&["cmd-x"], &["ctrl-x"]);
    let copy = os(&["cmd-c"], &["ctrl-c"]);
    let paste = os(&["cmd-v"], &["ctrl-v"]);
    let duplicate = os(&["cmd-d"], &["ctrl-d"]);
    let select_all = os(&["cmd-a"], &["ctrl-a"]);
    let undo = os(&["cmd-z"], &["ctrl-z"]);
    let redo = os(&["cmd-shift-z"], &["ctrl-shift-z"]);
    let trash = os(&["delete", "cmd-backspace"], &["delete"]);
    vec![
        tree(
            "treeOpen",
            tr!(
                "ツリー: 開く・展開する",
                "Tree: Open or expand",
                "트리: 열기/펼치기"
            ),
            ToggleSelected,
            &["enter"],
            os(&["cmd-down"], &["enter"]),
        ),
        tree(
            "treeRename",
            tr!("ツリー: 名前を変更…", "Tree: Rename…", "트리: 이름 바꾸기…"),
            Rename,
            &["shift-f6", "f2"],
            os(&["enter"], &["f2"]),
        ),
        tree(
            "treeNewFile",
            tr!(
                "ツリー: 新しいファイル…",
                "Tree: New file…",
                "트리: 새 파일…"
            ),
            NewFile,
            new,
            new,
        ),
        tree(
            "treeNewDirectory",
            tr!(
                "ツリー: 新しいディレクトリ…",
                "Tree: New directory…",
                "트리: 새 디렉터리…"
            ),
            NewDirectory,
            &[],
            &[],
        ),
        tree(
            "treeCut",
            tr!("ツリー: 切り取り", "Tree: Cut", "트리: 잘라내기"),
            Cut,
            cut,
            cut,
        ),
        tree(
            "treeCopy",
            tr!("ツリー: コピー", "Tree: Copy", "트리: 복사"),
            Copy,
            copy,
            copy,
        ),
        tree(
            "treePaste",
            tr!("ツリー: 貼り付け", "Tree: Paste", "트리: 붙여넣기"),
            Paste,
            paste,
            paste,
        ),
        tree(
            "treeDuplicate",
            tr!("ツリー: 複製", "Tree: Duplicate", "트리: 복제"),
            Duplicate,
            duplicate,
            duplicate,
        ),
        tree(
            "treeMoveToTrash",
            tr!(
                "ツリー: ゴミ箱に移す…",
                "Tree: Move to Trash…",
                "트리: 휴지통으로 이동…"
            ),
            MoveToTrash,
            trash,
            trash,
        ),
        tree(
            "treeSelectAll",
            tr!("ツリー: すべて選択", "Tree: Select all", "트리: 모두 선택"),
            SelectAll,
            select_all,
            select_all,
        ),
        tree(
            "treeUndo",
            tr!("ツリー: 取り消す", "Tree: Undo", "트리: 실행 취소"),
            Undo,
            undo,
            undo,
        ),
        tree(
            "treeRedo",
            tr!("ツリー: やり直す", "Tree: Redo", "트리: 다시 실행"),
            Redo,
            redo,
            redo,
        ),
        tree(
            "treeCopyPath",
            tr!("ツリー: パスをコピー", "Tree: Copy path", "트리: 경로 복사"),
            CopyPath,
            os(&["cmd-shift-c"], &["ctrl-shift-c"]),
            os(&["cmd-alt-c"], &["ctrl-alt-c"]),
        ),
        tree(
            "treeCopyRelativePath",
            tr!(
                "ツリー: 相対パスをコピー",
                "Tree: Copy relative path",
                "트리: 상대 경로 복사"
            ),
            CopyRelativePath,
            &[],
            os(&["cmd-alt-shift-c"], &["ctrl-alt-shift-c"]),
        ),
    ]
}

/// 割り当てを変えられないもの。どの組でも同じ。
#[expect(clippy::too_many_lines, reason = "操作を並べた表")]
pub fn fixed() -> Vec<Fixed> {
    use file_tree::actions::{ExtendNext, ExtendPrevious, SelectOnlyCurrent};

    fn fixed(
        name: &'static str,
        context: &'static str,
        key: &'static str,
        action: impl Action,
    ) -> Fixed {
        Fixed {
            name,
            context,
            key,
            action: Box::new(action),
        }
    }

    let tree = |key, action: Box<dyn Action>| Fixed {
        name: tr!(
            "ツリーの行の選択",
            "Row selection in the tree",
            "트리의 행 선택"
        ),
        context: TREE,
        key,
        action,
    };
    let log = tr!(
        "Git のログの行の選択",
        "Row selection in the Git log",
        "Git 로그의 행 선택"
    );
    let commit = tr!(
        "コミットの画面の行の選択",
        "Row selection in the commit panel",
        "커밋 패널의 행 선택"
    );
    let pull = tr!(
        "プルリクエストの変更の行の選択",
        "Row selection in pull request changes",
        "풀 리퀘스트 변경 사항의 행 선택"
    );
    let github = tr!(
        "GitHub の一覧の行の選択",
        "Row selection in the GitHub list",
        "GitHub 목록의 행 선택"
    );
    let rebase = tr!(
        "リベースするコミットの選択と並べ替え",
        "Selecting and moving commits to rebase",
        "리베이스할 커밋 선택 및 이동"
    );
    let versions = tr!(
        "ローカル履歴の版の選択",
        "Version selection in local history",
        "로컬 기록의 버전 선택"
    );
    let external = tr!(
        "外部ファイルの行の操作",
        "Row actions in external files",
        "외부 파일의 행 작업"
    );
    let delete = if cfg!(target_os = "macos") {
        "cmd-backspace"
    } else {
        "delete"
    };
    let categories = tr!(
        "設定の分類の選択",
        "Settings category selection",
        "설정 분류 선택"
    );
    vec![
        fixed(
            tr!("補完の候補の確定", "Accept completion", "자동 완성 적용"),
            EDITOR,
            "tab",
            AcceptCompletion,
        ),
        tree("up", Box::new(file_tree::SelectPrevious)),
        tree("down", Box::new(file_tree::SelectNext)),
        tree("right", Box::new(file_tree::ExpandOrDescend)),
        tree("left", Box::new(file_tree::CollapseOrAscend)),
        tree("shift-up", Box::new(ExtendPrevious)),
        tree("shift-down", Box::new(ExtendNext)),
        tree("escape", Box::new(SelectOnlyCurrent)),
        tree("home", Box::new(file_tree::SelectFirst)),
        tree("end", Box::new(file_tree::SelectLast)),
        fixed(log, git_log::CONTEXT, "up", git_log::SelectPrevious),
        fixed(log, git_log::CONTEXT, "down", git_log::SelectNext),
        fixed(log, git_log::CONTEXT, "enter", git_log::Activate),
        fixed(pull, github::CHANGES_LIST, "up", git_log::SelectPrevious),
        fixed(pull, github::CHANGES_LIST, "down", git_log::SelectNext),
        fixed(pull, github::CHANGES_LIST, "enter", git_log::Activate),
        fixed(commit, commit_panel::LIST, "up", git_log::SelectPrevious),
        fixed(commit, commit_panel::LIST, "down", git_log::SelectNext),
        fixed(commit, commit_panel::LIST, "enter", git_log::Activate),
        fixed(github, github::LIST, "up", git_log::SelectPrevious),
        fixed(github, github::LIST, "down", git_log::SelectNext),
        fixed(github, github::LIST, "enter", git_log::Activate),
        fixed(rebase, rebase_dialog::LIST, "up", git_log::SelectPrevious),
        fixed(rebase, rebase_dialog::LIST, "down", git_log::SelectNext),
        fixed(rebase, rebase_dialog::LIST, "alt-up", rebase_dialog::MoveUp),
        fixed(
            rebase,
            rebase_dialog::LIST,
            "alt-down",
            rebase_dialog::MoveDown,
        ),
        fixed(
            versions,
            local_history::view::CONTEXT,
            "up",
            git_log::SelectPrevious,
        ),
        fixed(
            versions,
            local_history::view::CONTEXT,
            "down",
            git_log::SelectNext,
        ),
        fixed(
            external,
            external_files::CONTEXT,
            "up",
            external_files::SelectPrevious,
        ),
        fixed(
            external,
            external_files::CONTEXT,
            "down",
            external_files::SelectNext,
        ),
        fixed(
            external,
            external_files::CONTEXT,
            "enter",
            external_files::OpenSelected,
        ),
        fixed(
            external,
            external_files::CONTEXT,
            delete,
            external_files::DeleteSelected,
        ),
        fixed(
            tr!(
                "変更のステージの切り替え",
                "Stage or unstage changes",
                "변경 사항 스테이지 전환"
            ),
            git_log::change_list::CONTEXT,
            "space",
            git_log::change_list::ToggleStaged,
        ),
        fixed(
            categories,
            settings::view::CATEGORIES,
            "up",
            settings::view::SelectPrevious,
        ),
        fixed(
            categories,
            settings::view::CATEGORIES,
            "down",
            settings::view::SelectNext,
        ),
    ]
}

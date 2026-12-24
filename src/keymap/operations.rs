//! キーを割り当てられる操作の一覧と、組ごとのキー。
//!
//! VS Code の組は、公式の既定のキー（<https://code.visualstudio.com/docs/reference/default-keybindings>
//! と VS Code のソース）に合わせる。公式にキーのない操作は、VS Code の組のほかの操作と重ならなければ
//! `JetBrains` のキーを残し、重なるなら割り当てない。

use gpui_kit::Action;
use gpui_kit::component::input::{GoToDefinition, ShowCompletions, ShowHover, ToggleCodeActions};

use crate::editor_tabs::{
    self, AcceptCompletion, CompleteStatement, DeleteLine, DuplicateLine, ExpandSelection,
    FindUsages, GoBack, GoForward, GoToLine, JoinLines, MoveLineDown, MoveLineUp, ReformatCode,
    RenameSymbol, Save, ShrinkSelection, StartNewLine, StartNewLineBefore, ToggleBlockComment,
    ToggleCase, ToggleLineComment, TogglePreview,
};
use crate::settings::KeymapScheme;
use crate::windows::{
    ClearAllIndexes, ClearProjectIndexes, CloseProject, CloseWindow, EditRunConfigurations,
    FindInFiles, InstallCommandLineTool, OpenFiles, OpenProject, OpenSettings, Quit, RecentFiles,
    ReplaceInFiles, RevokeTrust, RunConfigured, SearchEverywhere, SelectOpenFile, StopRunning,
    ToggleGit, ToggleProject, ToggleTerminal,
};
use crate::{file_tree, file_window, git_log, run_tabs, settings, terminal, terminal_tabs};
use crate::{welcome, workbench};

/// すべてのウィンドウの最も外側の文脈（部品のルートのビュー）。文脈のない割り当てはどの文脈よりも
/// 優先されるので、どこでも効かせるものもここに割り当てる。
pub const ROOT: &str = "Root";
/// 部品のキー（⌘⌫ など）より優先するよう、部品と同じ深さの文脈に割り当てる。エディタの中の検索欄にも
/// 届くが、受ける側が、エディタにフォーカスがあるときだけ行う。
const EDITOR: &str = "EditorTabs > Input";
const EDITOR_TABS: &str = editor_tabs::CONTEXT;
const WORKBENCH: &str = workbench::CONTEXT;
const FILE_WINDOW: &str = file_window::CONTEXT;
const TREE: &str = file_tree::CONTEXT;
/// ターミナルの中だけの文脈。VS Code のキーをシェルに渡す操作に、`JetBrains` のキーを残す。
const IN_TERMINAL: &str = "Workbench > Terminal";

type KeyList = &'static [&'static str];

/// 操作が届く文脈と、そこで送るアクション。
pub struct Target {
    pub context: &'static str,
    pub action: Box<dyn Action>,
    jetbrains: KeyList,
    vscode: KeyList,
}

impl Target {
    pub fn keys(&self, scheme: KeymapScheme) -> KeyList {
        match scheme {
            KeymapScheme::JetBrains => self.jetbrains,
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
            "ステートメントを補完",
            CompleteStatement,
            os(&["cmd-shift-enter"], &["ctrl-shift-enter"]),
            &[],
        ),
        edit(
            "reformatCode",
            "コードを整形",
            ReformatCode,
            os(&["cmd-alt-l"], &["ctrl-alt-l"]),
            os(&["alt-shift-f"], &["ctrl-shift-i"]),
        ),
        edit(
            "toggleLineComment",
            "行コメントの切り替え",
            ToggleLineComment,
            os(&["cmd-/"], &["ctrl-/"]),
            os(&["cmd-/"], &["ctrl-/"]),
        ),
        edit(
            "toggleBlockComment",
            "ブロックコメントの切り替え",
            ToggleBlockComment,
            os(&["cmd-alt-/"], &["ctrl-shift-/"]),
            os(&["alt-shift-a"], &["ctrl-shift-a"]),
        ),
        // macOS は、既定で ⌃Space を入力ソースの切り替えに使う。
        edit(
            "showCompletions",
            "候補を表示",
            ShowCompletions,
            &["ctrl-space", "alt-escape"],
            os(
                &["ctrl-space", "alt-escape", "cmd-i"],
                &["ctrl-space", "ctrl-i"],
            ),
        ),
        edit(
            "showHover",
            "説明を表示",
            ShowHover,
            os(&["f1", "ctrl-j"], &["f1"]),
            os(&["cmd-k cmd-i"], &["ctrl-k ctrl-i"]),
        ),
        // ⌘. は部品の既定のキー。
        edit(
            "showCodeActions",
            "修正や変換の候補を表示",
            ToggleCodeActions,
            os(&["cmd-.", "alt-enter"], &["ctrl-.", "alt-enter"]),
            os(&["cmd-."], &["ctrl-."]),
        ),
        // ファイルツリーの名前の変更と同じキー。
        command(
            "renameSymbol",
            "名前を変更…",
            [on(EDITOR_TABS, RenameSymbol, &["shift-f6", "f2"], &["f2"])],
        ),
        edit(
            "goToDefinition",
            "宣言へ移動",
            GoToDefinition,
            os(&["cmd-b"], &["ctrl-b"]),
            &["f12"],
        ),
        edit(
            "findUsages",
            "使用箇所を検索",
            FindUsages,
            &["alt-f7"],
            &["shift-f12"],
        ),
        edit(
            "goToLine",
            "行へ移動…",
            GoToLine,
            os(&["cmd-l"], &["ctrl-g"]),
            &["ctrl-g"],
        ),
        command(
            "goBack",
            "戻る",
            [on(
                EDITOR_TABS,
                GoBack,
                os(&["cmd-alt-left", "cmd-["], &["ctrl-alt-left"]),
                os(&["ctrl--"], &["ctrl-alt--"]),
            )],
        ),
        command(
            "goForward",
            "進む",
            [on(
                EDITOR_TABS,
                GoForward,
                os(&["cmd-alt-right", "cmd-]"], &["ctrl-alt-right"]),
                &["ctrl-shift--"],
            )],
        ),
        command(
            "recentFiles",
            "最近のファイル",
            [
                on(WORKBENCH, RecentFiles, macos(&["cmd-e"]), &["ctrl-tab"]),
                on(IN_TERMINAL, RecentFiles, &[], macos(&["cmd-e"])),
            ],
        ),
        edit(
            "duplicateLine",
            "行を複製",
            DuplicateLine,
            os(&["cmd-d"], &["ctrl-d"]),
            os(&["alt-shift-down"], &["ctrl-alt-shift-down"]),
        ),
        // JetBrains の Ctrl+Y は、macOS 以外の部品がやり直しに使っている。
        edit(
            "deleteLine",
            "行を削除",
            DeleteLine,
            os(&["cmd-backspace"], &["ctrl-shift-k"]),
            os(&["cmd-shift-k"], &["ctrl-shift-k"]),
        ),
        edit(
            "moveLineUp",
            "行を上へ移動",
            MoveLineUp,
            &["alt-shift-up"],
            &["alt-up"],
        ),
        edit(
            "moveLineDown",
            "行を下へ移動",
            MoveLineDown,
            &["alt-shift-down"],
            &["alt-down"],
        ),
        edit(
            "joinLines",
            "行を連結",
            JoinLines,
            &["ctrl-shift-j"],
            os(&["ctrl-j"], &["ctrl-shift-j"]),
        ),
        edit(
            "startNewLine",
            "下に新しい行",
            StartNewLine,
            &["shift-enter"],
            os(&["cmd-enter"], &["ctrl-enter"]),
        ),
        edit(
            "startNewLineBefore",
            "上に新しい行",
            StartNewLineBefore,
            os(&["cmd-alt-enter"], &["ctrl-alt-enter"]),
            os(&["cmd-shift-enter"], &["ctrl-shift-enter"]),
        ),
        edit(
            "toggleCase",
            "大文字・小文字の切り替え",
            ToggleCase,
            os(&["cmd-shift-u"], &["ctrl-shift-u"]),
            os(&["cmd-shift-u"], &["ctrl-shift-u"]),
        ),
        edit(
            "expandSelection",
            "選択範囲を拡張",
            ExpandSelection,
            &["alt-up"],
            os(
                &["ctrl-shift-cmd-right", "ctrl-shift-right"],
                &["alt-shift-right"],
            ),
        ),
        edit(
            "shrinkSelection",
            "選択範囲を縮小",
            ShrinkSelection,
            &["alt-down"],
            os(
                &["ctrl-shift-cmd-left", "ctrl-shift-left"],
                &["alt-shift-left"],
            ),
        ),
        command(
            "save",
            "保存",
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
            "マークダウンのエディタとプレビューの切り替え",
            [on(
                EDITOR_TABS,
                TogglePreview,
                os(&["cmd-shift-v"], &["ctrl-shift-v"]),
                os(&["cmd-shift-v"], &["ctrl-shift-v"]),
            )],
        ),
    ]
}

/// エディタのあるウィンドウでは前面のタブを閉じる（タブがなければウィンドウを閉じる）。ターミナルと
/// 実行のタブも同じ操作にして、フォーカスのある側に効かせる。
fn close_tab() -> Operation {
    let window = os(&["cmd-w"], &["ctrl-w"]);
    // Ctrl だけの組み合わせはシェルが使う。
    let terminal = os(&["cmd-w"], &["ctrl-shift-w"]);
    command(
        "closeTab",
        "タブを閉じる",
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
            "実行",
            [on(
                WORKBENCH,
                RunConfigured,
                macos(&["ctrl-r"]),
                &["ctrl-f5"],
            )],
        ),
        command(
            "stop",
            "停止",
            [
                on(WORKBENCH, StopRunning, macos(&["cmd-f2"]), &["shift-f5"]),
                on(IN_TERMINAL, StopRunning, &[], macos(&["cmd-f2"])),
            ],
        ),
        command(
            "editRunConfigurations",
            "実行の構成を編集…",
            [on(WORKBENCH, EditRunConfigurations, &[], &[])],
        ),
        command(
            "toggleProject",
            "プロジェクトのツリー",
            [on(
                WORKBENCH,
                ToggleProject,
                macos(&["cmd-1"]),
                os(&["cmd-shift-e"], &["ctrl-shift-e"]),
            )],
        ),
        command(
            "findInFiles",
            "ファイルの中身を検索",
            [on(
                WORKBENCH,
                FindInFiles,
                macos(&["cmd-shift-f"]),
                os(&["cmd-shift-f"], &["ctrl-shift-f"]),
            )],
        ),
        command(
            "replaceInFiles",
            "ファイルの中身を置換",
            [on(
                WORKBENCH,
                ReplaceInFiles,
                macos(&["cmd-shift-r"]),
                os(&["cmd-shift-h"], &["ctrl-shift-h"]),
            )],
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
            "ターミナル",
            [
                on(WORKBENCH, ToggleTerminal, &["alt-f12"], &["ctrl-`"]),
                on(IN_TERMINAL, ToggleTerminal, &[], &["alt-f12"]),
            ],
        ),
        command(
            "selectOpenFile",
            "開いているファイルをツリーで表示",
            [on(WORKBENCH, SelectOpenFile, &["alt-f1"], &["alt-f1"])],
        ),
        command(
            "clearProjectIndexes",
            "このプロジェクトの索引を消して作り直す",
            [on(WORKBENCH, ClearProjectIndexes, &[], &[])],
        ),
        command(
            "clearAllIndexes",
            "すべての索引を消す…",
            [on(WORKBENCH, ClearAllIndexes, &[], &[])],
        ),
        // VS Code の macOS の ⌘O は、ファイルとフォルダのどちらも開く。
        command(
            "openProject",
            "プロジェクトを開く…",
            [on(
                ROOT,
                OpenProject,
                open,
                os(&["cmd-o"], &["ctrl-k ctrl-o"]),
            )],
        ),
        command(
            "openFiles",
            "ファイルを開く…",
            [on(ROOT, OpenFiles, &[], os(&[], &["ctrl-o"]))],
        ),
        command(
            "closeProject",
            "プロジェクトを閉じる",
            [on(
                WORKBENCH,
                CloseProject,
                &[],
                os(&["cmd-k f"], &["ctrl-k f"]),
            )],
        ),
        command(
            "openSettings",
            "設定…",
            [on(ROOT, OpenSettings, open_settings, open_settings)],
        ),
        command(
            "installCommandLineTool",
            "コマンドラインツールを入れる…",
            [on(ROOT, InstallCommandLineTool, &[], &[])],
        ),
        // JetBrains ではファイルと操作で画面が分かれるが、ここでは 1 つの検索で探せる。
        operation(
            "searchEverywhere",
            "どこでも検索",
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
            "このプロジェクトの信頼を取り消す",
            [on(WORKBENCH, RevokeTrust, &[], &[])],
        ),
        operation(
            "closeWindow",
            "ウィンドウを閉じる",
            [
                on(welcome::CONTEXT, CloseWindow, close, close_vscode),
                on(settings::view::CONTEXT, CloseWindow, close, close_vscode),
                on(WORKBENCH, CloseWindow, &[], macos(&["cmd-shift-w"])),
                on(FILE_WINDOW, CloseWindow, &[], macos(&["cmd-shift-w"])),
            ],
        ),
        operation("quit", "アプリを終了", [on(ROOT, Quit, quit, quit)]),
    ]
}

/// タブの切り替え・ターミナル・Git のログの操作。
fn tabs() -> Vec<Operation> {
    let next = os(&["cmd-shift-]"], &["ctrl-pagedown"]);
    let previous = os(&["cmd-shift-["], &["ctrl-pageup"]);
    // Ctrl+C・Ctrl+V・Ctrl+T はシェルが使う。
    let copy = os(&["cmd-c"], &["ctrl-shift-c"]);
    let paste = os(&["cmd-v"], &["ctrl-shift-v"]);
    // VS Code の ⌃⇧` は、フォーカスがターミナルの中にあるときの操作なのでシェルに譲る。
    let new = os(&["cmd-t"], &["ctrl-shift-t"]);
    let find = os(&["cmd-f"], &["ctrl-f"]);
    vec![
        operation(
            "nextTab",
            "次のタブ",
            [
                on(
                    EDITOR_TABS,
                    editor_tabs::NextTab,
                    next,
                    os(&["cmd-shift-]", "cmd-alt-right"], &["ctrl-pagedown"]),
                ),
                on(terminal_tabs::CONTEXT, terminal_tabs::NextTab, next, next),
                on(run_tabs::CONTEXT, terminal_tabs::NextTab, next, next),
            ],
        ),
        operation(
            "previousTab",
            "前のタブ",
            [
                on(
                    EDITOR_TABS,
                    editor_tabs::PreviousTab,
                    previous,
                    os(&["cmd-shift-[", "cmd-alt-left"], &["ctrl-pageup"]),
                ),
                on(
                    terminal_tabs::CONTEXT,
                    terminal_tabs::PreviousTab,
                    previous,
                    previous,
                ),
                on(
                    run_tabs::CONTEXT,
                    terminal_tabs::PreviousTab,
                    previous,
                    previous,
                ),
            ],
        ),
        operation(
            "newTerminal",
            "ターミナル: 新しいタブ",
            [on(terminal_tabs::CONTEXT, terminal_tabs::NewTab, new, new)],
        ),
        operation(
            "terminalCopy",
            "ターミナル: コピー",
            [on(terminal::CONTEXT, terminal::Copy, copy, copy)],
        ),
        operation(
            "terminalPaste",
            "ターミナル: 貼り付け",
            [on(terminal::CONTEXT, terminal::Paste, paste, paste)],
        ),
        operation(
            "searchCommits",
            "Git のログ: 検索欄へ移動",
            [on(git_log::CONTEXT, git_log::FocusSearch, find, find)],
        ),
    ]
}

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
            "ツリー: 開く・展開する",
            ToggleSelected,
            &["enter"],
            os(&["cmd-down"], &["enter"]),
        ),
        tree(
            "treeRename",
            "ツリー: 名前を変更…",
            Rename,
            &["shift-f6", "f2"],
            os(&["enter"], &["f2"]),
        ),
        tree("treeNewFile", "ツリー: 新しいファイル…", NewFile, new, new),
        tree(
            "treeNewDirectory",
            "ツリー: 新しいディレクトリ…",
            NewDirectory,
            &[],
            &[],
        ),
        tree("treeCut", "ツリー: 切り取り", Cut, cut, cut),
        tree("treeCopy", "ツリー: コピー", Copy, copy, copy),
        tree("treePaste", "ツリー: 貼り付け", Paste, paste, paste),
        tree(
            "treeDuplicate",
            "ツリー: 複製",
            Duplicate,
            duplicate,
            duplicate,
        ),
        tree(
            "treeMoveToTrash",
            "ツリー: ゴミ箱に移す…",
            MoveToTrash,
            trash,
            trash,
        ),
        tree(
            "treeSelectAll",
            "ツリー: すべて選択",
            SelectAll,
            select_all,
            select_all,
        ),
        tree("treeUndo", "ツリー: 取り消す", Undo, undo, undo),
        tree("treeRedo", "ツリー: やり直す", Redo, redo, redo),
        tree(
            "treeCopyPath",
            "ツリー: パスをコピー",
            CopyPath,
            os(&["cmd-shift-c"], &["ctrl-shift-c"]),
            os(&["cmd-alt-c"], &["ctrl-alt-c"]),
        ),
        tree(
            "treeCopyRelativePath",
            "ツリー: 相対パスをコピー",
            CopyRelativePath,
            &[],
            os(&["cmd-alt-shift-c"], &["ctrl-alt-shift-c"]),
        ),
    ]
}

/// 割り当てを変えられないもの。どの組でも同じ。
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
        name: "ツリーの行の選択",
        context: TREE,
        key,
        action,
    };
    let log = "Git のログの行の選択";
    vec![
        fixed("補完の候補の確定", EDITOR, "tab", AcceptCompletion),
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
        fixed(
            "変更のステージの切り替え",
            git_log::change_list::CONTEXT,
            "space",
            git_log::change_list::ToggleStaged,
        ),
    ]
}

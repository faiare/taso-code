//! 名前で探して実行できる操作。

use gpui_kit::Action;
use gpui_kit::component::input::{GoToDefinition, ShowCompletions, ShowHover, ToggleCodeActions};

use crate::editor_tabs::{
    CloseTab, CompleteStatement, DeleteLine, DuplicateLine, ExpandSelection, FindUsages, GoBack,
    GoForward, GoToLine, JoinLines, MoveLineDown, MoveLineUp, ReformatCode, RenameSymbol, Save,
    ShrinkSelection, StartNewLine, StartNewLineBefore, ToggleBlockComment, ToggleCase,
    ToggleLineComment, TogglePreview,
};
use crate::windows::{
    ClearAllIndexes, ClearProjectIndexes, CloseProject, EditRunConfigurations, FindInFiles,
    InstallCommandLineTool, OpenFiles, OpenProject, OpenSettings, RecentFiles, ReplaceInFiles,
    RunConfigured, SelectOpenFile, StopRunning, ToggleGit, ToggleProject, ToggleTerminal,
};

/// 操作の名前と、そのアクション。エディタにフォーカスを置いて送る。
pub fn commands() -> Vec<(&'static str, Box<dyn Action>)> {
    vec![
        ("ステートメントを補完", Box::new(CompleteStatement)),
        ("コードを整形", Box::new(ReformatCode)),
        ("行コメントの切り替え", Box::new(ToggleLineComment)),
        ("ブロックコメントの切り替え", Box::new(ToggleBlockComment)),
        ("候補を表示", Box::new(ShowCompletions)),
        ("説明を表示", Box::new(ShowHover)),
        ("修正や変換の候補を表示", Box::new(ToggleCodeActions)),
        ("名前を変更…", Box::new(RenameSymbol)),
        ("宣言へ移動", Box::new(GoToDefinition)),
        ("使用箇所を検索", Box::new(FindUsages)),
        ("行へ移動…", Box::new(GoToLine)),
        ("戻る", Box::new(GoBack)),
        ("進む", Box::new(GoForward)),
        ("最近のファイル", Box::new(RecentFiles)),
        ("行を複製", Box::new(DuplicateLine)),
        ("行を削除", Box::new(DeleteLine)),
        ("行を上へ移動", Box::new(MoveLineUp)),
        ("行を下へ移動", Box::new(MoveLineDown)),
        ("行を連結", Box::new(JoinLines)),
        ("下に新しい行", Box::new(StartNewLine)),
        ("上に新しい行", Box::new(StartNewLineBefore)),
        ("大文字・小文字の切り替え", Box::new(ToggleCase)),
        ("選択範囲を拡張", Box::new(ExpandSelection)),
        ("選択範囲を縮小", Box::new(ShrinkSelection)),
        ("保存", Box::new(Save)),
        ("タブを閉じる", Box::new(CloseTab)),
        (
            "マークダウンのエディタとプレビューの切り替え",
            Box::new(TogglePreview),
        ),
        ("実行", Box::new(RunConfigured)),
        ("停止", Box::new(StopRunning)),
        ("実行の構成を編集…", Box::new(EditRunConfigurations)),
        ("プロジェクトのツリー", Box::new(ToggleProject)),
        ("ファイルの中身を検索", Box::new(FindInFiles)),
        ("ファイルの中身を置換", Box::new(ReplaceInFiles)),
        ("Git", Box::new(ToggleGit)),
        ("ターミナル", Box::new(ToggleTerminal)),
        ("開いているファイルをツリーで表示", Box::new(SelectOpenFile)),
        (
            "このプロジェクトの索引を消して作り直す",
            Box::new(ClearProjectIndexes),
        ),
        ("すべての索引を消す…", Box::new(ClearAllIndexes)),
        ("プロジェクトを開く…", Box::new(OpenProject)),
        ("ファイルを開く…", Box::new(OpenFiles)),
        ("プロジェクトを閉じる", Box::new(CloseProject)),
        ("設定…", Box::new(OpenSettings)),
        (
            "コマンドラインツールを入れる…",
            Box::new(InstallCommandLineTool),
        ),
    ]
}

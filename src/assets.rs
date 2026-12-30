//! アプリが使うアセット。
//!
//! gpui-kit の既定の `Assets` に、ファイルの種類と Git を表すアイコンだけを足す。
//! Lucide のアイコンを丸ごと埋め込む `AllAssets` は、バイナリが 1 MiB 増えるので使わない。

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

gpui_kit::assets::icon_assets!(
    AppIcons,
    [
        // Git のツールウィンドウとタイトルバー。
        Cloud,
        CloudDownload,
        GitBranch,
        GitCommitHorizontal,
        GitGraph,
        ListFilter,
        ListTree,
        RotateCcwClock,
        Tag,
        // GitHub のツールウィンドウ。
        CircleDot,
        GitMerge,
        GitPullRequest,
        GitPullRequestClosed,
        GitPullRequestDraft,
        MessageSquare,
        // ファイルの種類。
        FileArchive,
        FileBraces,
        FileCode,
        FileCog,
        FileImage,
        FileLock,
        FileMusic,
        FileSpreadsheet,
        FileTerminal,
        FileType,
        FileVideoCamera,
        ShieldAlert,
        // プロジェクトのツールウィンドウ。
        ChevronsDownUp,
        LocateFixed,
        // 外部ファイルのツールウィンドウ。
        FolderInput,
        // ファイルの構造。
        Box,
        SquareFunction,
        Variable,
        // 使用箇所のツールウィンドウ。
        TextSearch,
        // 呼び出し階層のツールウィンドウ。
        Workflow,
        // ブックマークのツールウィンドウ。
        Bookmark,
        // TODO のツールウィンドウ。
        ListTodo,
        // 通知のツールウィンドウ。
        Trash,
        // デバッグ。
        ArrowDownToDot,
        ArrowUpFromDot,
        Bug,
        Pause,
        RedoDot,
        StepForward,
        // テストのツールウィンドウ。
        FlaskConical,
    ]
);

/// ブレークポイントの印。Lucide には、塗りつぶした丸がない。
pub const BREAKPOINT: &str = "icons/taso-breakpoint.svg";
pub const BREAKPOINT_DISABLED: &str = "icons/taso-breakpoint-disabled.svg";
pub const BREAKPOINT_CONDITIONAL: &str = "icons/taso-breakpoint-conditional.svg";

/// 行の左の、テストを実行するボタン。小さくても見分けられるよう、塗りつぶす。
pub const RUN_TEST: &str = "icons/taso-run-test.svg";

/// ブックマークの印。小さくても見分けられるよう、塗りつぶす。
pub const BOOKMARK: &str = "icons/taso-bookmark.svg";

/// アプリに自分で足すアイコン。
const OWN_ICONS: [(&str, &[u8]); 5] = [
    (BREAKPOINT, include_bytes!("assets/breakpoint.svg")),
    (
        BREAKPOINT_DISABLED,
        include_bytes!("assets/breakpoint-disabled.svg"),
    ),
    (
        BREAKPOINT_CONDITIONAL,
        include_bytes!("assets/breakpoint-conditional.svg"),
    ),
    (RUN_TEST, include_bytes!("assets/run-test.svg")),
    (BOOKMARK, include_bytes!("assets/bookmark.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = OWN_ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        if let Some(bytes) = AppIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(AppIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;

    use super::Assets;

    #[test]
    fn default_assets_are_still_available() {
        let path = IconName::ChevronRight.path();
        assert!(matches!(Assets.load(&path), Ok(Some(_))));
    }

    #[test]
    fn list_includes_file_type_icons_without_duplicates() {
        let paths = Assets.list("icons/").unwrap();
        let code = IconName::FileCode.path();
        assert_eq!(paths.iter().filter(|path| **path == code).count(), 1);
    }
}

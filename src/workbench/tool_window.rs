use gpui_kit::SharedString;
use gpui_kit::assets::IconName;

use super::layout::DockSide;

/// 辺に置いてアイコンで開閉するツールウィンドウ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolWindow {
    Project,
    Notifications,
    Git,
    Terminal,
    Run,
    Problems,
    Usages,
    Search,
}

impl ToolWindow {
    /// 起動時のアイコンの並びと置き場所。
    pub const DEFAULT_PLACEMENT: [(Self, DockSide); 8] = [
        (Self::Project, DockSide::Left),
        (Self::Notifications, DockSide::Right),
        (Self::Git, DockSide::Bottom),
        (Self::Terminal, DockSide::Bottom),
        (Self::Run, DockSide::Bottom),
        (Self::Problems, DockSide::Bottom),
        (Self::Usages, DockSide::Bottom),
        (Self::Search, DockSide::Bottom),
    ];

    pub fn title(self) -> SharedString {
        match self {
            Self::Project => "プロジェクト",
            Self::Notifications => "通知",
            Self::Git => "Git",
            Self::Terminal => "ターミナル",
            Self::Run => "実行",
            Self::Problems => "問題",
            Self::Usages => "使用箇所",
            Self::Search => "検索",
        }
        .into()
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Project => IconName::Folder,
            Self::Notifications => IconName::Bell,
            Self::Git => IconName::GitGraph,
            Self::Terminal => IconName::SquareTerminal,
            Self::Run => IconName::Play,
            Self::Problems => IconName::CircleAlert,
            Self::Usages => IconName::TextSearch,
            Self::Search => IconName::Search,
        }
    }

    /// `ElementId` と保存に使う、ツールウィンドウごとに一意な名前。
    pub fn key(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Notifications => "notifications",
            Self::Git => "git",
            Self::Terminal => "terminal",
            Self::Run => "run",
            Self::Problems => "problems",
            Self::Usages => "usages",
            Self::Search => "search",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::DEFAULT_PLACEMENT
            .into_iter()
            .map(|(tool, _)| tool)
            .find(|tool| tool.key() == key)
    }
}

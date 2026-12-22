use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{App, IntoElement, ParentElement as _, SharedString, Styled as _};

use super::layout::DockSide;

/// 辺に置いてアイコンで開閉するツールウィンドウ。
///
/// プロジェクトと Git 以外の中身はまだサンプルで、それぞれの機能を実装するときに置き換える。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolWindow {
    Project,
    Notifications,
    Git,
    Terminal,
    Problems,
}

impl ToolWindow {
    /// 起動時のアイコンの並びと置き場所。
    pub const DEFAULT_PLACEMENT: [(Self, DockSide); 5] = [
        (Self::Project, DockSide::Left),
        (Self::Notifications, DockSide::Right),
        (Self::Git, DockSide::Bottom),
        (Self::Terminal, DockSide::Bottom),
        (Self::Problems, DockSide::Bottom),
    ];

    pub fn title(self) -> SharedString {
        match self {
            Self::Project => "プロジェクト",
            Self::Notifications => "通知",
            Self::Git => "Git",
            Self::Terminal => "ターミナル",
            Self::Problems => "問題",
        }
        .into()
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Project => IconName::Folder,
            Self::Notifications => IconName::Bell,
            Self::Git => IconName::GitGraph,
            Self::Terminal => IconName::SquareTerminal,
            Self::Problems => IconName::CircleAlert,
        }
    }

    /// `ElementId` と保存に使う、ツールウィンドウごとに一意な名前。
    pub fn key(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Notifications => "notifications",
            Self::Git => "git",
            Self::Terminal => "terminal",
            Self::Problems => "problems",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::DEFAULT_PLACEMENT
            .into_iter()
            .map(|(tool, _)| tool)
            .find(|tool| tool.key() == key)
    }

    /// まだ実装していないツールウィンドウの、仮の中身。
    pub fn render_sample(self, cx: &App) -> impl IntoElement {
        v_flex()
            .size_full()
            .px_3()
            .py_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(format!("{}を表示する予定のサンプルです", self.title()))
    }
}

use gpui_kit::component::{ActiveTheme as _, IconName, v_flex};
use gpui_kit::{App, IntoElement, ParentElement as _, SharedString, Styled as _};

use super::layout::DockSide;

/// 辺に置いてアイコンで開閉するツールウィンドウ。
///
/// 中身はまだサンプルで、それぞれの機能を実装するときに置き換える。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolWindow {
    Project,
    Notifications,
    Terminal,
    Problems,
}

impl ToolWindow {
    /// 起動時のアイコンの並びと置き場所。
    pub const DEFAULT_PLACEMENT: [(Self, DockSide); 4] = [
        (Self::Project, DockSide::Left),
        (Self::Notifications, DockSide::Right),
        (Self::Terminal, DockSide::Bottom),
        (Self::Problems, DockSide::Bottom),
    ];

    pub fn title(self) -> SharedString {
        match self {
            Self::Project => "プロジェクト",
            Self::Notifications => "通知",
            Self::Terminal => "ターミナル",
            Self::Problems => "問題",
        }
        .into()
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Project => IconName::Folder,
            Self::Notifications => IconName::Bell,
            Self::Terminal => IconName::SquareTerminal,
            Self::Problems => IconName::CircleAlert,
        }
    }

    /// `ElementId` に使う、ツールウィンドウごとに一意な名前。
    pub fn key(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Notifications => "notifications",
            Self::Terminal => "terminal",
            Self::Problems => "problems",
        }
    }

    pub fn render_content(self, cx: &App) -> impl IntoElement {
        let description = match self {
            Self::Project => "プロジェクトのファイルツリーを表示する予定のサンプルです",
            Self::Notifications => "通知を表示する予定のサンプルです",
            Self::Terminal => "ターミナルを表示する予定のサンプルです",
            Self::Problems => "LSP の診断を表示する予定のサンプルです",
        };
        v_flex()
            .size_full()
            .px_3()
            .py_2()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(description)
    }
}

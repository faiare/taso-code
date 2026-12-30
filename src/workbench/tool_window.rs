use gpui_kit::SharedString;
use gpui_kit::assets::IconName;

use super::layout::DockSide;
use crate::localization::tr;

/// 辺に置いてアイコンで開閉するツールウィンドウ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolWindow {
    Project,
    Commit,
    PullRequests,
    Issues,
    ExternalFiles,
    Bookmarks,
    Notifications,
    Git,
    Terminal,
    Run,
    Debug,
    Tests,
    Problems,
    Usages,
    Calls,
    Search,
    Todo,
}

impl ToolWindow {
    /// 起動時のアイコンの並びと置き場所。
    pub const DEFAULT_PLACEMENT: [(Self, DockSide); 17] = [
        (Self::Project, DockSide::Left),
        (Self::Commit, DockSide::Left),
        (Self::PullRequests, DockSide::Left),
        (Self::Issues, DockSide::Left),
        (Self::ExternalFiles, DockSide::Left),
        (Self::Bookmarks, DockSide::Left),
        (Self::Notifications, DockSide::Right),
        (Self::Git, DockSide::Bottom),
        (Self::Terminal, DockSide::Bottom),
        (Self::Run, DockSide::Bottom),
        (Self::Debug, DockSide::Bottom),
        (Self::Tests, DockSide::Bottom),
        (Self::Problems, DockSide::Bottom),
        (Self::Usages, DockSide::Bottom),
        (Self::Calls, DockSide::Bottom),
        (Self::Search, DockSide::Bottom),
        (Self::Todo, DockSide::Bottom),
    ];

    pub fn title(self) -> SharedString {
        match self {
            Self::Project => tr!("プロジェクト", "Project", "프로젝트"),
            Self::Commit => tr!("コミット", "Commit", "커밋"),
            Self::PullRequests => tr!("プルリクエスト", "Pull requests", "풀 리퀘스트"),
            Self::Issues => tr!("issue", "Issues", "이슈"),
            Self::ExternalFiles => tr!("外部ファイル", "External files", "외부 파일"),
            Self::Bookmarks => tr!("ブックマーク", "Bookmarks", "북마크"),
            Self::Notifications => tr!("通知", "Notifications", "알림"),
            Self::Git => "Git",
            Self::Terminal => tr!("ターミナル", "Terminal", "터미널"),
            Self::Run => tr!("実行", "Run", "실행"),
            Self::Debug => tr!("デバッグ", "Debug", "디버그"),
            Self::Tests => tr!("テスト", "Tests", "테스트"),
            Self::Problems => tr!("問題", "Problems", "문제"),
            Self::Usages => tr!("使用箇所", "Usages", "사용 위치"),
            Self::Calls => tr!("呼び出し階層", "Call hierarchy", "호출 계층 구조"),
            Self::Search => tr!("検索", "Search", "검색"),
            Self::Todo => "TODO",
        }
        .into()
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Project => IconName::Folder,
            Self::Commit => IconName::GitCommitHorizontal,
            Self::PullRequests => IconName::GitPullRequest,
            Self::Issues => IconName::CircleDot,
            Self::ExternalFiles => IconName::FolderInput,
            Self::Bookmarks => IconName::Bookmark,
            Self::Notifications => IconName::Bell,
            Self::Git => IconName::GitGraph,
            Self::Terminal => IconName::SquareTerminal,
            Self::Run => IconName::Play,
            Self::Debug => IconName::Bug,
            Self::Tests => IconName::FlaskConical,
            Self::Problems => IconName::CircleAlert,
            Self::Usages => IconName::TextSearch,
            Self::Calls => IconName::Workflow,
            Self::Search => IconName::Search,
            Self::Todo => IconName::ListTodo,
        }
    }

    /// `ElementId` と保存に使う、ツールウィンドウごとに一意な名前。
    pub fn key(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Commit => "commit",
            Self::PullRequests => "pull-requests",
            Self::Issues => "issues",
            Self::ExternalFiles => "external-files",
            Self::Bookmarks => "bookmarks",
            Self::Notifications => "notifications",
            Self::Git => "git",
            Self::Terminal => "terminal",
            Self::Run => "run",
            Self::Debug => "debug",
            Self::Tests => "tests",
            Self::Problems => "problems",
            Self::Usages => "usages",
            Self::Calls => "call-hierarchy",
            Self::Search => "search",
            Self::Todo => "todo",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::DEFAULT_PLACEMENT
            .into_iter()
            .map(|(tool, _)| tool)
            .find(|tool| tool.key() == key)
    }
}

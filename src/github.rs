//! GitHub の issue とプルリクエスト。
//!
//! 通信は利用者の `gh` に任せ（[`client`]）、アプリは認証情報を持たない。信頼したプロジェクトでだけ使う。

#![expect(dead_code, reason = "画面を実装し終えたら外す")]

mod body;
mod changes;
pub mod client;
mod create;
mod detail;
mod fields;
mod guidance;
mod label;
mod list;
mod page;
mod saved;
mod state;

use gpui_kit::actions;

pub use changes::LIST as CHANGES_LIST;
pub use list::ItemList;
pub use page::{Page, PageKey};
pub use saved::GithubStore;
pub use state::{Github, GithubEvent};

actions!(
    github,
    [
        /// 見せている一覧か詳細を、GitHub から読み直す。
        Refresh,
        /// 一覧の検索欄に移る。
        FocusSearch,
    ]
);

/// 一覧のツールウィンドウと、詳細・作成のタブのキーの文脈。
pub const CONTEXT: &str = "GitHub";
/// 一覧のツールウィンドウだけのキーの文脈。[`CONTEXT`] と同じ要素に付ける。
pub const LIST: &str = "GitHubList";

/// issue かプルリクエストか。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Issue,
    PullRequest,
}

/// GitHub のリポジトリ。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepositoryId {
    pub owner: String,
    pub name: String,
}

impl RepositoryId {
    /// `所有者/リポジトリ` を読む。
    pub fn parse(text: &str) -> Option<Self> {
        let (owner, name) = text.split_once('/')?;
        Some(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// 同じリポジトリか。GitHub は、大文字と小文字を区別しない。
    pub fn is_same(&self, other: &Self) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }
}

/// 1 件の issue かプルリクエスト。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemId {
    pub repository: RepositoryId,
    pub kind: ItemKind,
    pub number: u64,
}

impl ItemId {
    /// GitHub のページ。応答にある URL は使わず、決まった形から作る。
    pub fn url(&self) -> String {
        let RepositoryId { owner, name } = &self.repository;
        let kind = match self.kind {
            ItemKind::Issue => "issues",
            ItemKind::PullRequest => "pull",
        };
        let number = self.number;
        format!("https://github.com/{owner}/{name}/{kind}/{number}")
    }
}

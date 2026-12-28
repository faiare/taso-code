//! GitHub の issue とプルリクエスト。
//!
//! 通信は利用者の `gh` に任せ（[`client`]）、アプリは認証情報を持たない。信頼したプロジェクトでだけ使う。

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
mod visible;

use gpui_kit::{SharedString, actions};
use jiff::Timestamp;
use jiff::tz::TimeZone;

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

/// 応答の日時を、利用者の時間帯で書く。読めなければ、そのまま出す。
fn date_time(text: &str) -> SharedString {
    text.parse::<Timestamp>().map_or_else(
        |_| text.to_owned().into(),
        |time| {
            time.to_zoned_datetime(TimeZone::system())
                .strftime("%Y/%m/%d %H:%M")
                .to_string()
                .into()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::date_time;

    #[test]
    fn a_date_that_can_not_be_read_is_shown_as_it_is() {
        let date = date_time("2026-12-27T17:05:43Z");
        // 時間帯で日と時が変わるので、変わらない所だけを見る。
        assert!(date.starts_with("2026/12/2"), "{date}");
        assert_eq!(date.len(), "2026/12/27 17:05".len());
        assert_eq!(date_time("yesterday"), "yesterday");
        assert_eq!(date_time(""), "");
    }
}

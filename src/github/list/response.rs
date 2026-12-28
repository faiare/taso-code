//! 一覧の問い合わせと、応答の読み取り。

use gpui_kit::SharedString;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Value, json};

use super::filter::search_name;
use crate::github::client::{Failure, Request, Result};
use crate::github::label::Label;
use crate::github::{ItemKind, RepositoryId};
use crate::localization::tr;

/// 1 ページの件数。
pub const PAGE_SIZE: usize = 30;

/// 検索は、リポジトリがなくても 0 件を返し、改名する前の名前では何も見つけない。どちらも
/// `repository` で見分ける。
const ISSUES: &str =
    "query($owner: String!, $name: String!, $search: String!, $first: Int!, $after: String) {
  repository(owner: $owner, name: $name) { nameWithOwner }
  search(type: ISSUE_ADVANCED, query: $search, first: $first, after: $after) {
    issueCount
    pageInfo { hasNextPage endCursor }
    nodes {
      ... on Issue {
        number title updatedAt state stateReason
        author { __typename login }
        labels(first: 10) { nodes { name color } }
        assignees(first: 5) { nodes { login } }
        comments { totalCount }
      }
    }
  }
}";

const PULL_REQUESTS: &str =
    "query($owner: String!, $name: String!, $search: String!, $first: Int!, $after: String) {
  repository(owner: $owner, name: $name) { nameWithOwner }
  search(type: ISSUE_ADVANCED, query: $search, first: $first, after: $after) {
    issueCount
    pageInfo { hasNextPage endCursor }
    nodes {
      ... on PullRequest {
        number title updatedAt state isDraft reviewDecision totalCommentsCount
        author { __typename login }
        labels(first: 10) { nodes { name color } }
        assignees(first: 5) { nodes { login } }
        commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
      }
    }
  }
}";

/// `after` の続きの 1 ページを読む問い合わせ。
pub fn request(
    kind: ItemKind,
    repository: &RepositoryId,
    search: &str,
    after: Option<&str>,
) -> Request {
    Request::GraphQl {
        query: match kind {
            ItemKind::Issue => ISSUES,
            ItemKind::PullRequest => PULL_REQUESTS,
        },
        variables: json!({
            "owner": repository.owner,
            "name": repository.name,
            "search": search,
            "first": PAGE_SIZE,
            "after": after,
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemState {
    Open,
    Draft,
    Merged,
    Closed,
    /// 対応しない・重複として閉じた issue。
    NotPlanned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Review {
    #[serde(rename = "REVIEW_REQUIRED")]
    Required,
    Approved,
    ChangesRequested,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    Running,
    Passed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub title: SharedString,
    pub state: ItemState,
    /// 消えた利用者なら `None`。
    pub author: Option<Person>,
    pub updated: SharedString,
    pub labels: Vec<Label>,
    pub assignees: Vec<SharedString>,
    pub comments: u64,
    pub review: Option<Review>,
    pub checks: Option<Checks>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub login: SharedString,
    /// 検索で使う名前。
    pub search_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemPage {
    /// GitHub での今の名前。
    pub repository: Option<RepositoryId>,
    /// 条件に合う、すべてのページの件数。
    pub count: usize,
    /// 次のページを読むためのしるし。
    pub next: Option<String>,
    pub items: Vec<Item>,
}

/// 応答を読む。`now` と時間帯は、日時の書き方に使う。
pub fn read(data: Value, now: Timestamp, zone: &TimeZone) -> Result<ItemPage> {
    let data: Data = serde_json::from_value(data).map_err(|error| {
        eprintln!("GitHub の一覧の応答を読めません: {error}");
        Failure::Other(
            tr!(
                "GitHub の応答を読めません",
                "Couldn't read the response from GitHub",
                "GitHub의 응답을 읽을 수 없습니다"
            )
            .to_owned(),
        )
    })?;
    let PageInfo {
        has_next_page,
        end_cursor,
    } = data.search.page_info;
    Ok(ItemPage {
        repository: RepositoryId::parse(&data.repository.name_with_owner),
        count: data.search.issue_count,
        next: end_cursor.filter(|_| has_next_page),
        items: data
            .search
            .nodes
            .into_iter()
            .flatten()
            .map(|node| node.into_item(now, zone))
            .collect(),
    })
}

/// 日時。今年のものは年を省く。
fn date(time: Timestamp, now: Timestamp, zone: &TimeZone) -> SharedString {
    let (time, now) = (
        time.to_zoned_datetime(zone.clone()),
        now.to_zoned_datetime(zone.clone()),
    );
    let format = if time.year() == now.year() {
        "%m/%d %H:%M"
    } else {
        "%Y/%m/%d"
    };
    time.strftime(format).to_string().into()
}

#[derive(Deserialize)]
struct Data {
    repository: Repository,
    search: Search,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Search {
    issue_count: usize,
    page_info: PageInfo,
    /// 見られなくなったものは `null` で届く。
    nodes: Vec<Option<Node>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
struct Login {
    #[serde(rename = "__typename", default)]
    kind: String,
    login: SharedString,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comments {
    total_count: u64,
}

#[derive(Deserialize)]
struct LastCommit {
    commit: Commit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    state: String,
}

/// issue かプルリクエスト。片方にしかない欄は `Option`。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    number: u64,
    title: SharedString,
    updated_at: String,
    state: String,
    state_reason: Option<String>,
    #[serde(default)]
    is_draft: bool,
    review_decision: Option<Review>,
    author: Option<Login>,
    labels: Option<Nodes<Label>>,
    assignees: Nodes<Login>,
    comments: Option<Comments>,
    total_comments_count: Option<u64>,
    commits: Option<Nodes<LastCommit>>,
}

impl Node {
    fn into_item(self, now: Timestamp, zone: &TimeZone) -> Item {
        let state = match (self.state.as_str(), self.state_reason.as_deref()) {
            ("MERGED", _) => ItemState::Merged,
            ("CLOSED", Some("NOT_PLANNED" | "DUPLICATE")) => ItemState::NotPlanned,
            ("CLOSED", _) => ItemState::Closed,
            _ if self.is_draft => ItemState::Draft,
            _ => ItemState::Open,
        };
        let checks = self
            .commits
            .and_then(|commits| commits.nodes.into_iter().next_back())
            .and_then(|last| last.commit.status_check_rollup)
            .map(|rollup| match rollup.state.as_str() {
                "SUCCESS" => Checks::Passed,
                "FAILURE" | "ERROR" => Checks::Failed,
                _ => Checks::Running,
            });
        Item {
            number: self.number,
            title: self.title,
            state,
            author: self.author.map(|author| Person {
                search_name: search_name(&author.login, author.kind == "Bot"),
                login: author.login,
            }),
            updated: self
                .updated_at
                .parse()
                .map_or_else(|_| SharedString::default(), |time| date(time, now, zone)),
            labels: self.labels.map_or_else(Vec::new, |labels| labels.nodes),
            assignees: self
                .assignees
                .nodes
                .into_iter()
                .map(|assignee| assignee.login)
                .collect(),
            comments: self
                .total_comments_count
                .or(self.comments.map(|comments| comments.total_count))
                .unwrap_or_default(),
            review: self
                .review_decision
                .filter(|review| *review != Review::Unknown),
            checks,
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use jiff::tz::TimeZone;
    use serde_json::{Value, json};

    use super::{Checks, Item, ItemPage, ItemState, Review, read};

    fn page(nodes: &Value) -> ItemPage {
        let data = json!({
            "repository": { "nameWithOwner": "me/new-name" },
            "search": {
                "issueCount": 1234,
                "pageInfo": { "hasNextPage": true, "endCursor": "abc" },
                "nodes": nodes,
            }
        });
        let now: Timestamp = "2026-12-28T00:00:00Z".parse().unwrap();
        read(data, now, &TimeZone::UTC).unwrap()
    }

    fn item(changes: &Value) -> Item {
        let mut node = json!({
            "number": 7, "title": "題", "updatedAt": "2026-12-27T17:05:43Z", "state": "OPEN",
            "author": { "__typename": "User", "login": "me" },
            "labels": { "nodes": [] }, "assignees": { "nodes": [] },
        });
        for (key, value) in changes.as_object().unwrap() {
            node[key] = value.clone();
        }
        page(&json!([node])).items.remove(0)
    }

    #[test]
    fn a_pull_request_is_read_with_its_review_and_checks() {
        let item = item(&json!({
            "isDraft": true, "reviewDecision": "CHANGES_REQUESTED", "totalCommentsCount": 4,
            "author": { "__typename": "Bot", "login": "dependabot" },
            "labels": { "nodes": [{ "name": "bug", "color": "ff0000" }] },
            "assignees": { "nodes": [{ "login": "a" }, { "login": "b" }] },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "ERROR" } } }] },
        }));
        assert_eq!(item.state, ItemState::Draft);
        assert_eq!(item.review, Some(Review::ChangesRequested));
        assert_eq!(item.checks, Some(Checks::Failed));
        assert_eq!(item.comments, 4);
        assert_eq!(item.updated, "12/27 17:05");
        let author = item.author.unwrap();
        assert_eq!(author.login, "dependabot");
        assert_eq!(author.search_name, "app/dependabot");
        assert_eq!(item.labels[0].name, "bug");
        assert_eq!(item.assignees, ["a", "b"]);
    }

    #[test]
    fn every_review_decision_is_read() {
        for (decision, expected) in [
            ("REVIEW_REQUIRED", Review::Required),
            ("APPROVED", Review::Approved),
            ("CHANGES_REQUESTED", Review::ChangesRequested),
        ] {
            let item = item(&json!({ "reviewDecision": decision }));
            assert_eq!(item.review, Some(expected), "{decision}");
        }
    }

    #[test]
    fn missing_and_unknown_values_are_left_out() {
        let item = item(&json!({
            "author": null, "reviewDecision": "SOMETHING_NEW", "labels": null,
            "updatedAt": "2025-01-02T00:00:00Z", "comments": { "totalCount": 2 },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": null } }] },
        }));
        assert_eq!(item.author, None);
        assert_eq!(item.review, None);
        assert_eq!(item.checks, None);
        assert_eq!(item.comments, 2);
        assert_eq!(item.updated, "2025/01/02");
    }

    #[test]
    fn states_are_told_apart() {
        for (state, reason, expected) in [
            ("OPEN", Value::Null, ItemState::Open),
            ("OPEN", json!("REOPENED"), ItemState::Open),
            ("CLOSED", json!("COMPLETED"), ItemState::Closed),
            ("CLOSED", json!("NOT_PLANNED"), ItemState::NotPlanned),
            ("CLOSED", json!("DUPLICATE"), ItemState::NotPlanned),
            ("MERGED", Value::Null, ItemState::Merged),
        ] {
            let item = item(&json!({ "state": state, "stateReason": reason }));
            assert_eq!(item.state, expected, "{state}");
        }
        // 下書きのまま閉じたものは、閉じたものとして出す。
        let closed = item(&json!({ "state": "CLOSED", "isDraft": true }));
        assert_eq!(closed.state, ItemState::Closed);
    }

    #[test]
    fn a_page_has_the_total_the_next_mark_and_the_present_name() {
        let page = page(&json!([]));
        assert_eq!(page.count, 1234);
        assert_eq!(page.next.as_deref(), Some("abc"));
        assert_eq!(page.repository.unwrap().name, "new-name");
        assert!(read(json!({}), Timestamp::now(), &TimeZone::UTC).is_err());
    }
}

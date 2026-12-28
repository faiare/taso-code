//! 詳細の問い合わせと、応答の形。

use gpui_kit::SharedString;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::github::client::{Failure, Request, Result};
use crate::github::label::Label;
use crate::github::{ItemId, ItemKind};
use crate::localization::tr;

/// 1 回に読む会話の数。
pub const PAGE: usize = 50;
/// 1 回に読める上限（GitHub の決まり）。
const MAX_PAGE: usize = 100;

macro_rules! item_query {
    ($field:literal, $timeline:expr, $($item:tt)*) => {
        concat!(
            "query($owner: String!, $name: String!, $number: Int!, $first: Int!, $after: String) { \
             repository(owner: $owner, name: $name) { item: ",
            $field,
            "(number: $number) { ",
            $($item)*,
            " timelineItems(first: $first, after: $after, itemTypes: ",
            $timeline,
            " ... on IssueComment { id body createdAt author { login } } } } } } }"
        )
    };
}

/// issue の会話の種類と、応答の始まり。
macro_rules! comments {
    () => {
        "[ISSUE_COMMENT]) { filteredCount pageInfo { hasNextPage endCursor } nodes { __typename"
    };
}

/// プルリクエストの会話の種類と、応答の始まり。
macro_rules! comments_and_reviews {
    () => {
        "[ISSUE_COMMENT, PULL_REQUEST_REVIEW]) { filteredCount \
         pageInfo { hasNextPage endCursor } nodes { __typename \
         ... on PullRequestReview { id body createdAt submittedAt state author { login } \
         comments { totalCount } }"
    };
}

macro_rules! common_fields {
    () => {
        "id title body state createdAt author { login } labels(first: 50) { nodes { name color } } \
         assignees(first: 20) { nodes { login } } milestone { title } "
    };
}

const ISSUE: &str = item_query!(
    "issue",
    comments!(),
    concat!(common_fields!(), "stateReason")
);
const ISSUE_CONVERSATION: &str = item_query!("issue", comments!(), "");
const PULL_REQUEST: &str = item_query!(
    "pullRequest",
    comments_and_reviews!(),
    concat!(
        common_fields!(),
        "isDraft baseRefName headRefName isCrossRepository headRepositoryOwner { login } \
         additions deletions changedFiles mergeable \
         reviewRequests(first: 20) { nodes { requestedReviewer { ... on User { login } \
         ... on Bot { login } ... on Mannequin { login } ... on Team { name } } } } \
         latestOpinionatedReviews(first: 20) { nodes { author { login } state } } \
         latestReviews(first: 20) { nodes { author { login } state } } \
         commits(last: 1) { nodes { commit { statusCheckRollup { state \
         contexts(first: 100) { totalCount nodes { __typename \
         ... on CheckRun { databaseId name conclusion } \
         ... on StatusContext { context state targetUrl } } } } } } }"
    )
);
const PULL_REQUEST_CONVERSATION: &str = item_query!("pullRequest", comments_and_reviews!(), "");

/// コメントの投稿。
pub const ADD_COMMENT: &str = "mutation($subject: ID!, $body: String!) { \
     addComment(input: { subjectId: $subject, body: $body }) { commentEdge { node { id } } } }";

/// `id` の全体と、会話の初めの `count` 件（上限まで）を読む。
pub fn item(id: &ItemId, count: usize) -> Request {
    let query = match id.kind {
        ItemKind::Issue => ISSUE,
        ItemKind::PullRequest => PULL_REQUEST,
    };
    request(query, id, count.clamp(PAGE, MAX_PAGE), None)
}

/// `after` の後の会話を読む。
pub fn conversation(id: &ItemId, after: &str) -> Request {
    let query = match id.kind {
        ItemKind::Issue => ISSUE_CONVERSATION,
        ItemKind::PullRequest => PULL_REQUEST_CONVERSATION,
    };
    request(query, id, PAGE, Some(after))
}

fn request(query: &'static str, id: &ItemId, first: usize, after: Option<&str>) -> Request {
    Request::GraphQl {
        query,
        variables: json!({
            "owner": id.repository.owner,
            "name": id.repository.name,
            "number": id.number,
            "first": first,
            "after": after,
        }),
    }
}

/// [`item`] の応答を読む。
pub fn read_item(kind: ItemKind, answer: Result<Value>) -> Result<Item> {
    let data = answer?;
    let value = &data["repository"]["item"];
    let mut item = Item::deserialize(value).map_err(unreadable)?;
    item.conversation_count = item.timeline_items.filtered_count;
    if kind == ItemKind::PullRequest {
        item.pull = Some(Pull::deserialize(value).map_err(unreadable)?);
    }
    Ok(item)
}

/// [`conversation`] の応答を読む。
pub fn read_conversation(answer: Result<Value>) -> Result<Timeline> {
    let data = answer?;
    Conversation::deserialize(&data["repository"]["item"])
        .map(|conversation| conversation.timeline_items)
        .map_err(unreadable)
}

#[expect(clippy::needless_pass_by_value, reason = "`map_err` に渡す")]
fn unreadable(error: serde_json::Error) -> Failure {
    eprintln!("GitHub の応答を読めません: {error}");
    Failure::Other(
        tr!(
            "GitHub の応答を読めません",
            "Couldn't read the response from GitHub",
            "GitHub의 응답을 읽을 수 없습니다"
        )
        .to_owned(),
    )
}

/// 一覧の中身。消えたものや見えないものは `null` で届く。
#[derive(Deserialize)]
#[serde(bound = "T: Deserialize<'de>")]
pub struct Nodes<T> {
    nodes: Vec<Option<T>>,
}

impl<T> Default for Nodes<T> {
    fn default() -> Self {
        Self { nodes: Vec::new() }
    }
}

impl<T> Nodes<T> {
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.nodes.iter().flatten()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Actor {
    pub login: SharedString,
}

/// `actor` の名前。消えたアカウントは、GitHub と同じ `ghost` にする。
pub fn login(actor: Option<&Actor>) -> SharedString {
    actor.map_or_else(|| "ghost".into(), |actor| actor.login.clone())
}

#[derive(Deserialize)]
pub struct Milestone {
    pub title: SharedString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum State {
    Open,
    Closed,
    Merged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StateReason {
    NotPlanned,
    Duplicate,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// 投稿の宛先にする ID。
    pub id: String,
    pub title: SharedString,
    pub body: String,
    pub state: State,
    pub state_reason: Option<StateReason>,
    pub created_at: String,
    pub author: Option<Actor>,
    pub labels: Option<Nodes<Label>>,
    pub assignees: Nodes<Actor>,
    pub milestone: Option<Milestone>,
    pub timeline_items: Timeline,
    /// 読んでいないものも含めた、会話の数。
    #[serde(skip)]
    pub conversation_count: usize,
    /// プルリクエストのときだけ。
    #[serde(skip)]
    pub pull: Option<Pull>,
}

/// プルリクエストだけにあるもの。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pull {
    pub is_draft: bool,
    base_ref_name: String,
    head_ref_name: String,
    is_cross_repository: bool,
    head_repository_owner: Option<Actor>,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub mergeable: Mergeable,
    review_requests: Option<Nodes<ReviewRequest>>,
    latest_opinionated_reviews: Option<Nodes<LatestReview>>,
    latest_reviews: Option<Nodes<LatestReview>>,
    commits: Nodes<PullCommit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Mergeable {
    #[serde(rename = "MERGEABLE")]
    Clean,
    Conflicting,
    /// GitHub がまだ確かめている。
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewRequest {
    requested_reviewer: Option<Reviewer>,
}

/// 利用者は `login`、チームは `name`。
#[derive(Deserialize)]
struct Reviewer {
    login: Option<SharedString>,
    name: Option<SharedString>,
}

#[derive(Deserialize)]
struct LatestReview {
    author: Option<Actor>,
    state: ReviewState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
    /// 自分の、まだ送っていないレビュー。
    #[serde(other)]
    Pending,
}

#[derive(Deserialize)]
struct PullCommit {
    commit: Commit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    status_check_rollup: Option<Checks>,
}

#[derive(Deserialize)]
pub struct Checks {
    pub state: CheckState,
    contexts: Contexts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CheckState {
    Success,
    Failure,
    Error,
    #[serde(other)]
    Pending,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contexts {
    total_count: usize,
    nodes: Vec<Option<Check>>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Check {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        database_id: Option<u64>,
        name: SharedString,
        conclusion: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        context: SharedString,
        state: CheckState,
        target_url: Option<String>,
    },
}

/// 失敗した検査。
#[derive(Debug, PartialEq)]
pub struct FailedCheck {
    pub name: SharedString,
    pub url: Option<String>,
}

impl Pull {
    /// 元と先のブランチ。フォークからなら、元に所有者を付ける。
    pub fn branches(&self) -> (SharedString, SharedString) {
        let head = if self.is_cross_repository {
            let owner = login(self.head_repository_owner.as_ref());
            format!("{owner}:{}", self.head_ref_name)
        } else {
            self.head_ref_name.clone()
        };
        (head.into(), self.base_ref_name.clone().into())
    }

    /// レビュー担当者と結果。まだレビューしていなければ `None`。
    pub fn reviewers(&self) -> Vec<(SharedString, Option<ReviewState>)> {
        let requested = self.review_requests.iter().flat_map(Nodes::iter);
        let requested = requested.filter_map(|request| {
            let reviewer = request.requested_reviewer.as_ref()?;
            let name = reviewer.login.clone().or_else(|| reviewer.name.clone())?;
            Some((name, None))
        });
        // 承認か変更の要求の後にコメントしても、結果は変わらない。
        let reviews = [&self.latest_opinionated_reviews, &self.latest_reviews]
            .into_iter()
            .flatten()
            .flat_map(Nodes::iter)
            .map(|review| (login(review.author.as_ref()), Some(review.state)));
        let mut reviewers: Vec<(SharedString, Option<ReviewState>)> = Vec::new();
        for (name, state) in requested.chain(reviews) {
            if !reviewers.iter().any(|(known, _)| *known == name) {
                reviewers.push((name, state));
            }
        }
        reviewers
    }

    pub fn checks(&self) -> Option<&Checks> {
        self.commits
            .iter()
            .last()?
            .commit
            .status_check_rollup
            .as_ref()
    }
}

impl Checks {
    pub fn count(&self) -> usize {
        self.contexts.total_count
    }

    pub fn failed(&self, id: &ItemId) -> Vec<FailedCheck> {
        let checks = self.contexts.nodes.iter().flatten();
        checks
            .filter_map(|check| match check {
                Check::CheckRun {
                    database_id,
                    name,
                    conclusion,
                } => matches!(
                    conclusion.as_deref()?,
                    "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" | "STARTUP_FAILURE"
                )
                .then(|| FailedCheck {
                    name: name.clone(),
                    url: database_id.map(|run| {
                        let (owner, name) = (&id.repository.owner, &id.repository.name);
                        format!("https://github.com/{owner}/{name}/runs/{run}")
                    }),
                }),
                Check::StatusContext {
                    context,
                    state,
                    target_url,
                } => matches!(state, CheckState::Failure | CheckState::Error).then(|| {
                    FailedCheck {
                        name: context.clone(),
                        // 外のサービスのページなので、形は決まっていない。
                        url: target_url.as_deref().and_then(crate::github::body::web_url),
                    }
                }),
            })
            .collect()
    }
}

/// 会話だけを読んだ応答。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Conversation {
    timeline_items: Timeline,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    filtered_count: usize,
    page_info: PageInfo,
    nodes: Vec<Option<Event>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

impl Timeline {
    /// 続きを読むときに渡す位置。続きがなければ `None`。
    pub fn next(&self) -> Option<String> {
        let page = &self.page_info;
        page.end_cursor.clone().filter(|_| page.has_next_page)
    }

    pub fn into_events(self) -> impl Iterator<Item = Event> {
        self.nodes.into_iter().flatten()
    }
}

/// 会話の 1 件。
#[derive(Deserialize)]
#[serde(tag = "__typename")]
pub enum Event {
    #[serde(rename_all = "camelCase")]
    IssueComment {
        id: String,
        body: String,
        created_at: String,
        author: Option<Actor>,
    },
    #[serde(rename_all = "camelCase")]
    PullRequestReview {
        id: String,
        body: String,
        created_at: String,
        submitted_at: Option<String>,
        state: ReviewState,
        author: Option<Actor>,
        comments: Count,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Count {
    pub total_count: usize,
}

/// 応答の日時を、利用者の地域のものにする。
pub fn date(text: &str) -> SharedString {
    text.parse::<Timestamp>().map_or_else(
        |_| SharedString::default(),
        |time| {
            TimeZone::system()
                .to_datetime(time)
                .strftime("%Y/%m/%d %H:%M")
                .to_string()
                .into()
        },
    )
}

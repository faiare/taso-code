//! 変更とレビューの問い合わせと、応答の読み取り。

use gpui_kit::SharedString;
use gpui_kit::component::diff::{DiffLineRange, DiffSide};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::git::ChangeKind;
use crate::github::ItemId;
use crate::github::client::{Failure, Request, Result};
use crate::localization::tr;

/// 1 回に読むファイルの数（GitHub の上限）。
pub const FILES_PER_PAGE: usize = 100;
/// GitHub が返すファイルの数の上限。
pub const MAX_FILES: usize = 3000;

const HEAD: &str = "\
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) { pullRequest(number: $number) { headRefOid } }
}";

const THREADS: &str = "\
query($owner: String!, $name: String!, $number: Int!, $after: String, $overview: Boolean!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      headRefOid
      ... @include(if: $overview) { id title changedFiles viewerDidAuthor }
      reviews(states: PENDING, first: 1) { nodes { id comments { totalCount } } }
      reviewThreads(first: 50, after: $after) {
        pageInfo { hasNextPage endCursor }
        nodes {
          id isResolved isOutdated path line startLine originalLine originalStartLine
          diffSide startDiffSide subjectType viewerCanReply
          comments(first: 50) {
            totalCount
            nodes { id author { login } body createdAt state }
          }
        }
      }
    }
  }
}";

const ADD_REVIEW: &str = "\
mutation($input: AddPullRequestReviewInput!) {
  addPullRequestReview(input: $input) { pullRequestReview { id } }
}";

const ADD_THREAD: &str = "\
mutation($input: AddPullRequestReviewThreadInput!) {
  addPullRequestReviewThread(input: $input) { thread { id } }
}";

const ADD_REPLY: &str = "\
mutation($input: AddPullRequestReviewThreadReplyInput!) {
  addPullRequestReviewThreadReply(input: $input) { comment { state } }
}";

const SUBMIT_REVIEW: &str = "\
mutation($input: SubmitPullRequestReviewInput!) {
  submitPullRequestReview(input: $input) { pullRequestReview { id } }
}";

/// プルリクエストの、読み始めたときの状態。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    /// GraphQL の ID。
    pub id: String,
    pub title: SharedString,
    /// 見ている版。
    #[serde(rename = "headRefOid")]
    pub head: String,
    pub changed_files: usize,
    /// 自分のプルリクエストか。承認と変更の要求はできない。
    #[serde(rename = "viewerDidAuthor")]
    pub is_own: bool,
}

/// 変更されたファイル。
#[derive(Clone, Debug, PartialEq)]
pub struct ChangedFile {
    pub path: SharedString,
    pub old_path: Option<SharedString>,
    /// この版の変更に含まれなければ `None`（前の版へのコメントだけがある）。
    pub kind: Option<ChangeKind>,
    pub additions: usize,
    pub deletions: usize,
    /// 見出しのない hunk。バイナリや大きなファイルでは、GitHub が省く。
    pub patch: Option<SharedString>,
}

/// GitHub にためてあり、まだ送っていない、自分のレビュー。1 つのプルリクエストに 1 つだけある。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingReview {
    pub id: String,
    pub comments: usize,
}

/// 行へのコメントと、その返信。
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: SharedString,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub path: SharedString,
    /// いまの版での最後の行。その行がなくなっていれば `None`。
    pub line: Option<usize>,
    pub start_line: Option<usize>,
    /// 書いたときの版での行。
    pub original_line: Option<usize>,
    pub original_start_line: Option<usize>,
    diff_side: Side,
    start_diff_side: Option<Side>,
    subject_type: Subject,
    pub viewer_can_reply: bool,
    pub comments: Comments,
}

impl Thread {
    /// 付いている行の側。ファイル全体へのコメントなら `None`。
    pub fn side(&self) -> Option<DiffSide> {
        (self.subject_type == Subject::Line).then(|| self.diff_side.into())
    }

    /// いまの版での行の範囲（始まりと終わり）。
    pub fn lines(&self) -> Option<(usize, usize)> {
        let line = self.line?;
        Some((self.start(self.start_line, line), line))
    }

    /// 書いたときの版での行の範囲。
    pub fn original_lines(&self) -> Option<(usize, usize)> {
        let line = self.original_line?;
        Some((self.start(self.original_start_line, line), line))
    }

    /// 両側にまたがる範囲は、行の番号を比べられないので、終わりの行だけにする。
    fn start(&self, start: Option<usize>, line: usize) -> usize {
        match start {
            Some(start)
                if self
                    .start_diff_side
                    .is_none_or(|side| side == self.diff_side) =>
            {
                start
            }
            _ => line,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comments {
    pub total_count: usize,
    pub nodes: Vec<Comment>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: SharedString,
    /// 消えた利用者なら `None`。
    pub author: Option<Author>,
    pub body: SharedString,
    pub created_at: String,
    state: CommentState,
}

impl Comment {
    /// GitHub にためてあり、まだ送っていないか。
    pub fn is_pending(&self) -> bool {
        self.state == CommentState::Pending
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Author {
    pub login: SharedString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Side {
    Left,
    Right,
}

impl From<Side> for DiffSide {
    fn from(side: Side) -> Self {
        match side {
            Side::Left => Self::Original,
            Side::Right => Self::Modified,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Subject {
    Line,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum CommentState {
    Pending,
    Submitted,
}

/// スレッドの 1 ページ。
pub struct ThreadsPage {
    /// 読んだときの、プルリクエストの最新の版。
    pub head: String,
    pub pending: Option<PendingReview>,
    pub threads: Vec<Thread>,
    /// 続きがあれば、その位置。
    pub next: Option<String>,
}

/// レビューの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Comment,
    Approve,
    RequestChanges,
}

impl Verdict {
    fn event(self) -> &'static str {
        match self {
            Self::Comment => "COMMENT",
            Self::Approve => "APPROVE",
            Self::RequestChanges => "REQUEST_CHANGES",
        }
    }
}

/// 行への新しいコメント。
#[derive(Clone, Debug, PartialEq)]
pub struct NewThread {
    pub range: DiffLineRange,
    pub body: String,
}

impl NewThread {
    fn json(&self) -> Value {
        let range = &self.range;
        let mut json = json!({
            "path": range.path().as_ref(),
            "line": range.end(),
            "side": side(range.end_side()),
            "body": self.body,
        });
        // 1 行だけなら、始まりを付けると断られる。
        if (range.start(), range.side()) != (range.end(), range.end_side()) {
            json["startLine"] = range.start().into();
            json["startSide"] = side(range.side()).into();
        }
        json
    }
}

fn side(side: DiffSide) -> &'static str {
    match side {
        DiffSide::Original => "LEFT",
        DiffSide::Modified => "RIGHT",
    }
}

fn target(id: &ItemId) -> Value {
    json!({
        "owner": id.repository.owner,
        "name": id.repository.name,
        "number": id.number,
    })
}

/// いちばん新しい版。
pub fn head(id: &ItemId) -> Request {
    Request::GraphQl {
        query: HEAD,
        variables: target(id),
    }
}

/// 変更されたファイルの `page` ページ目（1 から）。
pub fn files(id: &ItemId, page: usize) -> Request {
    let (owner, name) = (&id.repository.owner, &id.repository.name);
    let number = id.number;
    Request::Get {
        path: format!(
            "repos/{owner}/{name}/pulls/{number}/files?per_page={FILES_PER_PAGE}&page={page}"
        ),
    }
}

/// 状態と、スレッドの最初のページ。
pub fn start(id: &ItemId) -> Request {
    threads_with(id, None, true)
}

/// スレッドの、`after` の次のページ。
pub fn threads(id: &ItemId, after: Option<&str>) -> Request {
    threads_with(id, after, false)
}

fn threads_with(id: &ItemId, after: Option<&str>, overview: bool) -> Request {
    let mut variables = target(id);
    variables["after"] = after.into();
    variables["overview"] = overview.into();
    Request::GraphQl {
        query: THREADS,
        variables,
    }
}

/// `commit` の版へのレビュー。`review` がなければ、送らずに GitHub にためる。
pub fn add_review(
    pull_request: &str,
    commit: &str,
    threads: &[NewThread],
    review: Option<(Verdict, &str)>,
) -> Request {
    let threads: Vec<Value> = threads.iter().map(NewThread::json).collect();
    let mut input = json!({
        "pullRequestId": pull_request,
        "commitOID": commit,
        "threads": threads,
    });
    if let Some((verdict, body)) = review {
        input["event"] = verdict.event().into();
        if !body.is_empty() {
            input["body"] = body.into();
        }
    }
    mutation(ADD_REVIEW, &input)
}

/// GitHub にためてあるレビュー `review` に、行へのコメントを足す。
pub fn add_thread(review: &str, thread: &NewThread) -> Request {
    let mut input = thread.json();
    input["pullRequestReviewId"] = review.into();
    mutation(ADD_THREAD, &input)
}

/// `review` があれば、そのレビューにためる。なければ、その場で送る。
pub fn add_reply(thread: &str, body: &str, review: Option<&str>) -> Request {
    let mut input = json!({ "pullRequestReviewThreadId": thread, "body": body });
    if let Some(review) = review {
        input["pullRequestReviewId"] = review.into();
    }
    mutation(ADD_REPLY, &input)
}

pub fn submit_review(review: &str, verdict: Verdict, body: &str) -> Request {
    let mut input = json!({ "pullRequestReviewId": review, "event": verdict.event() });
    if !body.is_empty() {
        input["body"] = body.into();
    }
    mutation(SUBMIT_REVIEW, &input)
}

fn mutation(query: &'static str, input: &Value) -> Request {
    Request::GraphQl {
        query,
        variables: json!({ "input": input }),
    }
}

pub fn read_head(mut data: Value) -> Result<String> {
    decode(data["repository"]["pullRequest"]["headRefOid"].take())
}

pub fn read_start(data: Value) -> Result<(Overview, ThreadsPage)> {
    let overview =
        Overview::deserialize(&data["repository"]["pullRequest"]).map_err(|_| unreadable())?;
    Ok((overview, read_threads(data)?))
}

/// 変更されたファイルの 1 ページ。
pub struct FilesPage {
    pub files: Vec<ChangedFile>,
    /// ファイルごとの、読んだ版。応答から分かるものだけ。
    versions: Vec<String>,
}

impl FilesPage {
    /// `head` の版のものか。応答から分からなければ `None`。1 つの応答は、1 つの版からできている。
    pub fn is_of(&self, head: &str) -> Option<bool> {
        let is_same = self.versions.iter().all(|version| version == head);
        (!self.versions.is_empty()).then_some(is_same)
    }
}

pub fn read_files(data: Value) -> Result<FilesPage> {
    #[derive(Deserialize)]
    struct File {
        filename: SharedString,
        previous_filename: Option<SharedString>,
        status: String,
        additions: usize,
        deletions: usize,
        patch: Option<SharedString>,
        contents_url: Option<String>,
    }
    let files: Vec<File> = decode(data)?;
    let versions = files
        .iter()
        // 消したファイルの URL は、消す前の版を指す。
        .filter(|file| matches!(file.status.as_str(), "added" | "modified" | "renamed"))
        .filter_map(|file| {
            let (_, version) = file.contents_url.as_ref()?.rsplit_once("?ref=")?;
            Some(version.to_owned())
        })
        .collect();
    let files = files
        .into_iter()
        .map(|file| {
            let kind = match file.status.as_str() {
                "added" => ChangeKind::Added,
                "removed" => ChangeKind::Deleted,
                "modified" => ChangeKind::Modified,
                "renamed" => ChangeKind::Renamed,
                "copied" => ChangeKind::Copied,
                _ => ChangeKind::Other,
            };
            ChangedFile {
                path: file.filename,
                old_path: file.previous_filename,
                kind: Some(kind),
                additions: file.additions,
                deletions: file.deletions,
                patch: file.patch,
            }
        })
        .collect();
    Ok(FilesPage { files, versions })
}

pub fn read_threads(mut data: Value) -> Result<ThreadsPage> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Page {
        head_ref_oid: String,
        reviews: Reviews,
        review_threads: Threads,
    }
    #[derive(Deserialize)]
    struct Reviews {
        nodes: Vec<Review>,
    }
    #[derive(Deserialize)]
    struct Review {
        id: String,
        comments: Count,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Count {
        total_count: usize,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Threads {
        page_info: PageInfo,
        nodes: Vec<Thread>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PageInfo {
        has_next_page: bool,
        end_cursor: Option<String>,
    }
    let page: Page = decode(data["repository"]["pullRequest"].take())?;
    let info = page.review_threads.page_info;
    Ok(ThreadsPage {
        head: page.head_ref_oid,
        pending: page
            .reviews
            .nodes
            .into_iter()
            .next()
            .map(|review| PendingReview {
                id: review.id,
                comments: review.comments.total_count,
            }),
        threads: page.review_threads.nodes,
        next: info.end_cursor.filter(|_| info.has_next_page),
    })
}

/// [`add_review`] で作ったレビューの ID。
pub fn read_review_id(data: &Value) -> Result<String> {
    data["addPullRequestReview"]["pullRequestReview"]["id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(unreadable)
}

/// [`add_reply`] が、送られずに GitHub にたまったか。
pub fn is_reply_pending(data: &Value) -> bool {
    data["addPullRequestReviewThreadReply"]["comment"]["state"] == "PENDING"
}

fn decode<T: DeserializeOwned>(data: Value) -> Result<T> {
    serde_json::from_value(data).map_err(|_| unreadable())
}

fn unreadable() -> Failure {
    Failure::Other(
        tr!(
            "GitHub の応答を読めません",
            "Couldn't read the response from GitHub",
            "GitHub의 응답을 읽을 수 없습니다"
        )
        .to_owned(),
    )
}

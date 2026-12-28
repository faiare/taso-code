//! issue・プルリクエストを作り、ラベルなどを付ける。
//!
//! 作るのは 1 度だけで、失敗しても送り直さない。作った後の設定が失敗しても、作れたことは伝える。

use gpui_kit::AsyncApp;
use serde_json::{Value, json};

use crate::github::client::{self, Failure, Request};
use crate::github::fields::{self, Choice, Field};
use crate::github::{ItemId, ItemKind, RepositoryId};
use crate::localization::tr;
use crate::trust::Trust;

const CREATE_ISSUE: &str = "mutation($repository:ID!,$title:String!,$body:String!,\
    $template:String){created:createIssue(input:{repositoryId:$repository,title:$title,\
    body:$body,issueTemplate:$template}){item:issue{id number}}}";

const CREATE_PULL_REQUEST: &str = "mutation($repository:ID!,$title:String!,$body:String!,\
    $base:String!,$head:String!,$headRepository:ID,$draft:Boolean!){\
    created:createPullRequest(input:{repositoryId:$repository,title:$title,body:$body,\
    baseRefName:$base,headRefName:$head,headRepositoryId:$headRepository,draft:$draft}){\
    item:pullRequest{id number}}}";

const REPOSITORY_ID: &str =
    "query($owner:String!,$name:String!){repository(owner:$owner,name:$name){id}}";

/// 作るもの。
#[derive(Clone, Debug)]
pub struct Draft {
    pub repository: RepositoryId,
    /// リポジトリの GraphQL の ID。
    pub repository_id: String,
    pub title: String,
    pub body: String,
    pub target: Target,
    /// 付ける項目。
    pub fields: Vec<(Field, Vec<Choice>)>,
}

#[derive(Clone, Debug)]
pub enum Target {
    Issue {
        /// GitHub にラベルと担当を付けさせる雛形の名前。自分で付ける権限がないときに使う。
        template: Option<String>,
    },
    PullRequest {
        base: String,
        head_repository: RepositoryId,
        head: String,
        draft: bool,
    },
}

/// 作れたもの。
#[derive(Debug, PartialEq)]
pub struct Created {
    pub id: ItemId,
    /// 付けられなかった項目と、その理由。
    pub missed: Vec<(Field, Failure)>,
}

pub async fn create(draft: Draft, trust: &Trust, cx: &mut AsyncApp) -> client::Result<Created> {
    let (kind, request) = match &draft.target {
        Target::Issue { template } => (
            ItemKind::Issue,
            Request::GraphQl {
                query: CREATE_ISSUE,
                variables: json!({
                    "repository": draft.repository_id,
                    "title": draft.title,
                    "body": draft.body,
                    "template": template,
                }),
            },
        ),
        Target::PullRequest {
            base,
            head_repository,
            head,
            draft: is_draft,
        } => {
            let owner = &head_repository.owner;
            let same_owner = owner.eq_ignore_ascii_case(&draft.repository.owner);
            // 同じ所有者のフォークは、所有者の名前では見分けられない。
            let head_id = if same_owner && !head_repository.is_same(&draft.repository) {
                Some(repository_id(head_repository, trust, cx).await?)
            } else {
                None
            };
            let variables = json!({
                "repository": draft.repository_id,
                "title": draft.title,
                "body": draft.body,
                "base": base,
                "head": if same_owner { head.clone() } else { format!("{owner}:{head}") },
                "headRepository": head_id,
                "draft": is_draft,
            });
            (
                ItemKind::PullRequest,
                Request::GraphQl {
                    query: CREATE_PULL_REQUEST,
                    variables,
                },
            )
        }
    };
    let data = cx.update(|cx| client::send(request, trust, cx)).await?;
    let item = &data["created"]["item"];
    let (Some(node), Some(number)) = (item["id"].as_str(), item["number"].as_u64()) else {
        return Err(unreadable());
    };
    let mut missed = Vec::new();
    for (field, choices) in &draft.fields {
        let saved = fields::save(*field, node.to_owned(), &[], choices, trust, cx).await;
        if let Err(unsaved) = saved {
            missed.push((*field, unsaved.failure));
        }
    }
    Ok(Created {
        id: ItemId {
            repository: draft.repository,
            kind,
            number,
        },
        missed,
    })
}

async fn repository_id(
    repository: &RepositoryId,
    trust: &Trust,
    cx: &mut AsyncApp,
) -> client::Result<String> {
    let request = Request::GraphQl {
        query: REPOSITORY_ID,
        variables: json!({ "owner": repository.owner, "name": repository.name }),
    };
    let data: Value = cx.update(|cx| client::send(request, trust, cx)).await?;
    data["repository"]["id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(unreadable)
}

pub fn unreadable() -> Failure {
    Failure::Other(
        tr!(
            "GitHub の応答を読めません",
            "Couldn't read the response from GitHub",
            "GitHub의 응답을 읽을 수 없습니다"
        )
        .to_owned(),
    )
}

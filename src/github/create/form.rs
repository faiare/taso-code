//! 作成の画面に要る、リポジトリの設定と雛形。

use serde_json::{Value, json};

use crate::github::client::Request;
use crate::github::fields::Choice;
use crate::github::{ItemKind, RepositoryId};

const ISSUE: &str = "query($owner:String!,$name:String!){\
    repository(owner:$owner,name:$name){id viewerPermission \
    issueTemplates{name title body \
    labels(first:20){nodes{id name color description}} assignees(first:10){nodes{id login name}}} \
    object(expression:\"HEAD:.github/ISSUE_TEMPLATE\"){... on Tree{entries{name}}}}}";

const PULL_REQUEST: &str = "query($owner:String!,$name:String!){viewer{login} \
    repository(owner:$owner,name:$name){id viewerPermission defaultBranchRef{name} \
    pullRequestTemplates{filename body}}}";

/// 作成の画面に要るもの。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    /// リポジトリの GraphQL の ID。
    pub repository_id: String,
    /// ラベル・担当・レビュー担当者を付ける権限があるか。
    pub can_triage: bool,
    pub templates: Vec<Template>,
    /// フォーム形式（YAML）の雛形があるか。API では作れないので、GitHub で開く。
    pub has_forms: bool,
    /// リポジトリの既定のブランチ。
    pub default_branch: Option<String>,
    /// ログインしている利用者。プルリクエストのときだけ読む。
    pub viewer: Option<String>,
}

/// マークダウンの雛形。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Template {
    pub name: String,
    pub title: String,
    pub body: String,
    pub labels: Vec<Choice>,
    pub assignees: Vec<Choice>,
}

pub fn request(repository: &RepositoryId, kind: ItemKind) -> Request {
    Request::GraphQl {
        query: match kind {
            ItemKind::Issue => ISSUE,
            ItemKind::PullRequest => PULL_REQUEST,
        },
        variables: json!({ "owner": repository.owner, "name": repository.name }),
    }
}

impl Form {
    /// 応答を読む。リポジトリの ID がなければ `None`。
    pub fn parse(data: &Value) -> Option<Self> {
        let repository = &data["repository"];
        let issue = items(&repository["issueTemplates"]).map(|node| Template {
            name: text(&node["name"]),
            title: text(&node["title"]),
            body: text(&node["body"]),
            labels: items(&node["labels"]["nodes"])
                .filter_map(Choice::label)
                .collect(),
            assignees: items(&node["assignees"]["nodes"])
                .filter_map(Choice::user)
                .collect(),
        });
        let pull_request = items(&repository["pullRequestTemplates"]).map(|node| Template {
            name: text(&node["filename"]),
            body: text(&node["body"]),
            ..Template::default()
        });
        Some(Self {
            repository_id: repository["id"].as_str()?.to_owned(),
            can_triage: matches!(
                repository["viewerPermission"].as_str(),
                Some("TRIAGE" | "WRITE" | "MAINTAIN" | "ADMIN")
            ),
            templates: issue.chain(pull_request).collect(),
            has_forms: items(&repository["object"]["entries"])
                .filter_map(|entry| entry["name"].as_str())
                .any(is_form),
            default_branch: repository["defaultBranchRef"]["name"]
                .as_str()
                .map(str::to_owned),
            viewer: data["viewer"]["login"].as_str().map(str::to_owned),
        })
    }
}

/// `.github/ISSUE_TEMPLATE` の `name` が、フォーム形式の雛形か。`config.yml` は選ぶ画面の設定。
fn is_form(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(stem, extension)| matches!(extension, "yml" | "yaml") && stem != "config")
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// 雛形は、CRLF で書かれていることがある。
fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Form, is_form};

    #[test]
    fn issue_templates_and_forms_are_read() {
        let form = Form::parse(&json!({ "repository": {
            "id": "R",
            "viewerPermission": "TRIAGE",
            "issueTemplates": [{
                "name": "Bug", "title": null, "body": "a\r\nb",
                "labels": { "nodes": [
                    { "id": "L", "name": "bug", "color": "ff0000", "description": null }
                ] },
                "assignees": { "nodes": [{ "id": "U", "login": "me", "name": null }] },
            }],
            "object": { "entries": [{ "name": "bug.md" }, { "name": "config.yml" }] },
        } }))
        .unwrap();

        assert!(form.can_triage);
        assert!(!form.has_forms);
        let [template] = form.templates.as_slice() else {
            panic!("{form:?}");
        };
        assert_eq!(
            (template.title.as_str(), template.body.as_str()),
            ("", "a\nb")
        );
        assert_eq!((template.labels.len(), template.assignees.len()), (1, 1));
    }

    #[test]
    fn a_repository_without_templates_or_permission_is_read() {
        let form = Form::parse(&json!({
            "viewer": { "login": "me" },
            "repository": {
                "id": "R", "viewerPermission": "READ",
                "defaultBranchRef": { "name": "trunk" }, "pullRequestTemplates": [],
            },
        }))
        .unwrap();

        assert!(!form.can_triage);
        assert_eq!(form.templates, []);
        assert_eq!(form.default_branch.as_deref(), Some("trunk"));
        assert_eq!(form.viewer.as_deref(), Some("me"));
        assert_eq!(Form::parse(&json!({ "repository": null })), None);
    }

    #[test]
    fn only_yaml_other_than_the_settings_is_a_form() {
        assert!(is_form("bug.yml"));
        assert!(is_form("bug.yaml"));
        assert!(!is_form("config.yml"));
        assert!(!is_form("bug.md"));
        assert!(!is_form("yml"));
    }
}

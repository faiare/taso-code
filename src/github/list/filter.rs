//! 一覧の絞り込みの条件と、GitHub の検索の構文への変換。

use crate::github::{ItemKind, RepositoryId};
use crate::localization::tr;

/// 自分を指す、検索での書き方。
pub const ME: &str = "@me";
/// 検索で、GitHub App の名前の前に付けるもの。応答の `login` には付かない。
const APP: &str = "app/";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StateFilter {
    #[default]
    Open,
    /// プルリクエストだけ。
    Merged,
    /// プルリクエストでは、マージせずに閉じたもの。
    Closed,
    All,
}

impl StateFilter {
    pub fn choices(kind: ItemKind) -> &'static [Self] {
        match kind {
            ItemKind::Issue => &[Self::Open, Self::Closed, Self::All],
            ItemKind::PullRequest => &[Self::Open, Self::Merged, Self::Closed, Self::All],
        }
    }

    pub fn label(self, kind: ItemKind) -> &'static str {
        match (self, kind) {
            (Self::Open, _) => tr!("未解決", "Open", "열림"),
            (Self::Merged, _) => tr!("マージ済み", "Merged", "병합됨"),
            (Self::Closed, ItemKind::Issue) => tr!("解決済み", "Closed", "닫힘"),
            (Self::Closed, ItemKind::PullRequest) => tr!(
                "マージせずにクローズ",
                "Closed without merging",
                "병합하지 않고 닫힘"
            ),
            (Self::All, _) => tr!("すべて", "All", "전체"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewFilter {
    None,
    Required,
    Approved,
    ChangesRequested,
}

impl ReviewFilter {
    pub const ALL: [Self; 4] = [
        Self::None,
        Self::Required,
        Self::Approved,
        Self::ChangesRequested,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => tr!("レビューなし", "No reviews", "리뷰 없음"),
            Self::Required => tr!("レビューが必要", "Review required", "리뷰 필요"),
            Self::Approved => tr!("承認済み", "Approved", "승인됨"),
            Self::ChangesRequested => tr!("変更の依頼あり", "Changes requested", "변경 요청됨"),
        }
    }

    fn term(self) -> &'static str {
        match self {
            Self::None => "review:none",
            Self::Required => "review:required",
            Self::Approved => "review:approved",
            Self::ChangesRequested => "review:changes_requested",
        }
    }
}

/// すべての条件に合うものだけを出す。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub state: StateFilter,
    /// 検索で使う名前（[`search_name`]）。
    pub author: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    /// プルリクエストだけ。
    pub review: Option<ReviewFilter>,
    /// 題か本文に含む語。
    pub text: String,
}

impl Filter {
    /// GitHub の検索の文。新しく変わった順に並べる。
    pub fn search(&self, kind: ItemKind, repository: &RepositoryId) -> String {
        let RepositoryId { owner, name } = repository;
        let mut terms = vec![format!("repo:{}", quoted(&format!("{owner}/{name}")))];
        terms.push(
            match kind {
                ItemKind::Issue => "is:issue",
                ItemKind::PullRequest => "is:pr",
            }
            .to_owned(),
        );
        match (self.state, kind) {
            (StateFilter::Open, _) => terms.push("is:open".to_owned()),
            (StateFilter::Merged, _) => terms.push("is:merged".to_owned()),
            (StateFilter::Closed, ItemKind::Issue) => terms.push("is:closed".to_owned()),
            (StateFilter::Closed, ItemKind::PullRequest) => {
                terms.push("is:closed is:unmerged".to_owned());
            }
            (StateFilter::All, _) => {}
        }
        if let Some(author) = &self.author {
            terms.push(format!("author:{}", quoted(author)));
        }
        if let Some(assignee) = &self.assignee {
            terms.push(format!("assignee:{}", quoted(assignee)));
        }
        terms.extend(
            self.labels
                .iter()
                .map(|label| format!("label:{}", quoted(label))),
        );
        if let Some(review) = self.review {
            terms.push(review.term().to_owned());
        }
        let words = words(&self.text);
        if !words.is_empty() {
            terms.extend(words);
            terms.push("in:title,body".to_owned());
        }
        terms.push("sort:updated-desc".to_owned());
        terms.join(" ")
    }
}

/// 検索の条件の値として `value` を囲む。
///
/// GitHub の検索は、引用符の中の `\"` を引用符として読まない。囲みの外に出られないよう、
/// 引用符とバックスラッシュは空白にする。
fn quoted(value: &str) -> String {
    let safe = value.replace(|c: char| matches!(c, '"' | '\\') || c.is_control(), " ");
    let words: Vec<&str> = safe.split_whitespace().collect();
    format!("\"{}\"", words.join(" "))
}

/// `text` の語。1 語ずつ囲み、`is:closed` や `OR` のような語も、そのままの文字として探させる。
///
/// 記号だけの語は、あると何も見つからなくなるので除く。
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| matches!(c, '"' | '\\') || c.is_whitespace() || c.is_control())
        .filter(|word| word.contains(char::is_alphanumeric))
        .map(quoted)
        .collect()
}

/// 応答の `login` を、検索で使う名前にする。
pub fn search_name(login: &str, is_app: bool) -> String {
    if is_app {
        format!("{APP}{login}")
    } else {
        login.to_owned()
    }
}

/// 利用者の打った名前を、検索で使う名前にする。`@octocat` のようにも書ける。
pub fn typed_name(text: &str) -> String {
    let text = text.trim();
    if text.eq_ignore_ascii_case(ME) {
        ME.to_owned()
    } else {
        text.trim_start_matches('@').to_owned()
    }
}

/// 検索で使う名前の、画面での書き方。
pub fn shown_name(name: &str) -> &str {
    if name == ME {
        tr!("自分", "Me", "나")
    } else {
        name.strip_prefix(APP).unwrap_or(name)
    }
}

#[cfg(test)]
mod tests {
    use super::{Filter, ME, ReviewFilter, StateFilter, search_name, shown_name, typed_name};
    use crate::github::{ItemKind, RepositoryId};

    fn search(kind: ItemKind, filter: &Filter) -> String {
        filter.search(kind, &RepositoryId::parse("me/repo").unwrap())
    }

    /// `text` から作った、語の部分。
    fn words(text: &str) -> String {
        let search = search(
            ItemKind::Issue,
            &Filter {
                state: StateFilter::All,
                text: text.into(),
                ..Filter::default()
            },
        );
        search
            .strip_prefix("repo:\"me/repo\" is:issue ")
            .and_then(|rest| rest.strip_suffix("sort:updated-desc"))
            .unwrap()
            .trim()
            .to_owned()
    }

    #[test]
    fn open_items_are_searched_by_default() {
        assert_eq!(
            search(ItemKind::Issue, &Filter::default()),
            "repo:\"me/repo\" is:issue is:open sort:updated-desc"
        );
        assert_eq!(
            search(ItemKind::PullRequest, &Filter::default()),
            "repo:\"me/repo\" is:pr is:open sort:updated-desc"
        );
    }

    #[test]
    fn closed_pull_requests_do_not_include_merged_ones() {
        let of = |kind, state| {
            search(
                kind,
                &Filter {
                    state,
                    ..Filter::default()
                },
            )
        };
        assert!(of(ItemKind::Issue, StateFilter::Closed).contains(" is:closed sort:"));
        assert!(
            of(ItemKind::PullRequest, StateFilter::Closed).contains(" is:closed is:unmerged sort:")
        );
        assert!(of(ItemKind::PullRequest, StateFilter::Merged).contains(" is:merged sort:"));
        assert!(of(ItemKind::PullRequest, StateFilter::All).contains(" is:pr sort:"));
    }

    #[test]
    fn every_condition_is_joined() {
        let filter = Filter {
            state: StateFilter::Open,
            author: Some(ME.into()),
            assignee: Some("app/robot".into()),
            labels: vec!["good first issue".into(), "bug".into()],
            review: Some(ReviewFilter::ChangesRequested),
            text: "ログイン page".into(),
        };
        assert_eq!(
            search(ItemKind::PullRequest, &filter),
            "repo:\"me/repo\" is:pr is:open author:\"@me\" assignee:\"app/robot\" \
             label:\"good first issue\" label:\"bug\" review:changes_requested \
             \"ログイン\" \"page\" in:title,body sort:updated-desc"
        );
    }

    #[test]
    fn typed_words_are_never_read_as_conditions() {
        for (text, expected) in [
            ("", ""),
            ("  ", ""),
            ("is:closed", "\"is:closed\" in:title,body"),
            ("a OR b", "\"a\" \"OR\" \"b\" in:title,body"),
            ("-label:bug", "\"-label:bug\" in:title,body"),
            ("(a)", "\"(a)\" in:title,body"),
            (
                "x\" is:closed \"y",
                "\"x\" \"is:closed\" \"y\" in:title,body",
            ),
            ("x\\\" repo:a/b", "\"x\" \"repo:a/b\" in:title,body"),
            ("fix - \" ( bug", "\"fix\" \"bug\" in:title,body"),
        ] {
            assert_eq!(words(text), expected, "{text}");
        }
    }

    #[test]
    fn names_cannot_leave_the_quotes() {
        let filter = Filter {
            author: Some("a\" is:closed author:\"b".into()),
            labels: vec!["x\\\" repo:a/b\n".into()],
            ..Filter::default()
        };
        assert_eq!(
            search(ItemKind::Issue, &filter),
            "repo:\"me/repo\" is:issue is:open author:\"a is:closed author: b\" \
             label:\"x repo:a/b\" sort:updated-desc"
        );
    }

    #[test]
    fn names_are_converted_between_the_response_the_search_and_the_screen() {
        assert_eq!(search_name("dependabot", true), "app/dependabot");
        assert_eq!(search_name("octocat", false), "octocat");
        assert_eq!(typed_name(" @octocat "), "octocat");
        assert_eq!(typed_name("@Me"), ME);
        assert_eq!(shown_name("app/dependabot"), "dependabot");
        assert_eq!(shown_name("octocat"), "octocat");
        assert_eq!(shown_name(ME), "自分");
    }
}

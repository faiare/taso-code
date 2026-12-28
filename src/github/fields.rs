//! ラベル・担当・レビュー担当者を、GitHub から探して複数選ぶ部品。作成の画面と、すでにあるものの編集で使う。
//!
//! 部品は選ぶだけで、変更は送らない。編集では、[`Chosen`] を受けて [`save`] で送る。

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandItem, CommandState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, h_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, Context, Entity, EventEmitter, Focusable as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, WeakEntity, Window,
    div, prelude::FluentBuilder as _, px, rems,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::client::{self, Failure, Request};
use super::label::Label;
use super::visible::visible;
use super::{ItemKind, RepositoryId};
use crate::localization::{tr, tr_format};
use crate::trust::Trust;

/// 1 度に読む候補の数。続きは、語を打って絞り込む。
const LIMIT: usize = 50;

/// 語を打ち終えてから、GitHub に尋ねるまでの待ち。
const SEARCH_DELAY: Duration = Duration::from_millis(250);

const LABELS: &str = "query($owner:String!,$name:String!,$query:String!,$first:Int!){\
    repository(owner:$owner,name:$name){\
    found:labels(first:$first,query:$query,orderBy:{field:NAME,direction:ASC}){\
    totalCount nodes{id name color description}}}}";

const USERS: &str = "query($owner:String!,$name:String!,$query:String!,$first:Int!){\
    repository(owner:$owner,name:$name){\
    found:assignableUsers(first:$first,query:$query){totalCount nodes{id login name}}}}";

const ADD_LABELS: &str = "mutation($id:ID!,$ids:[ID!]!){\
    addLabelsToLabelable(input:{labelableId:$id,labelIds:$ids}){clientMutationId}}";

const REMOVE_LABELS: &str = "mutation($id:ID!,$ids:[ID!]!){\
    removeLabelsFromLabelable(input:{labelableId:$id,labelIds:$ids}){clientMutationId}}";

const ADD_ASSIGNEES: &str = "mutation($id:ID!,$ids:[ID!]!){\
    addAssigneesToAssignable(input:{assignableId:$id,assigneeIds:$ids}){clientMutationId}}";

const REMOVE_ASSIGNEES: &str = "mutation($id:ID!,$ids:[ID!]!){\
    removeAssigneesFromAssignable(input:{assignableId:$id,assigneeIds:$ids}){clientMutationId}}";

const REQUEST_REVIEWS: &str = "mutation($id:ID!,$users:[ID!]!,$bots:[ID!]!,$teams:[ID!]!,\
    $union:Boolean!){requestReviews(input:{pullRequestId:$id,userIds:$users,botIds:$bots,\
    teamIds:$teams,union:$union}){clientMutationId}}";

/// 選ぶ項目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Labels,
    Assignees,
    Reviewers,
}

impl Field {
    /// 画面の要素の ID に使う名前。
    fn key(self) -> &'static str {
        match self {
            Self::Labels => "labels",
            Self::Assignees => "assignees",
            Self::Reviewers => "reviewers",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Labels => tr!("ラベル", "Labels", "라벨"),
            Self::Assignees => tr!("担当", "Assignees", "담당자"),
            Self::Reviewers => tr!("レビュー担当者", "Reviewers", "리뷰어"),
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Labels => tr!("ラベルを検索", "Search labels", "라벨 검색"),
            Self::Assignees | Self::Reviewers => {
                tr!("ユーザーを検索", "Search users", "사용자 검색")
            }
        }
    }
}

/// 選べるもの。`id` は GraphQL の ID。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub value: ChoiceValue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceValue {
    Label {
        label: Label,
        description: Option<String>,
    },
    User {
        login: String,
        name: Option<String>,
    },
    /// レビューを頼んである、GitHub のアプリ。候補には出さない。
    Bot {
        login: String,
    },
    /// レビューを頼んであるチーム。候補には出さない。
    Team {
        name: String,
    },
}

impl Choice {
    /// 応答のラベル（`id name color description`）を読む。
    pub fn label(node: &Value) -> Option<Self> {
        Some(Self {
            id: text(node, "id")?,
            value: ChoiceValue::Label {
                label: Label::deserialize(node).ok()?,
                description: text(node, "description"),
            },
        })
    }

    /// 応答のユーザー（`id login name`）を読む。
    pub fn user(node: &Value) -> Option<Self> {
        Some(Self {
            id: text(node, "id")?,
            value: ChoiceValue::User {
                login: text(node, "login")?,
                name: text(node, "name"),
            },
        })
    }

    /// 応答の、レビューを頼んだ相手（`__typename` と `id`、`login` か `name`）を読む。
    pub fn reviewer(node: &Value) -> Option<Self> {
        let id = text(node, "id")?;
        let value = match node["__typename"].as_str()? {
            "User" => return Self::user(node),
            "Bot" => ChoiceValue::Bot {
                login: text(node, "login")?,
            },
            "Team" => ChoiceValue::Team {
                name: text(node, "name")?,
            },
            _ => return None,
        };
        Some(Self { id, value })
    }

    /// 一覧に出す名前。
    fn title(&self) -> SharedString {
        match &self.value {
            ChoiceValue::Label { label, .. } => label.name.clone(),
            ChoiceValue::User { login, name } => match name {
                Some(name) => format!("{login} ({name})").into(),
                None => login.clone().into(),
            },
            ChoiceValue::Bot { login } => login.clone().into(),
            ChoiceValue::Team { name } => name.clone().into(),
        }
    }

    /// 選んだものとして並べる札。
    pub fn chip(&self, cx: &App) -> AnyElement {
        let name = match &self.value {
            ChoiceValue::Label { label, .. } => return label.chip().into_any_element(),
            ChoiceValue::User { login, .. } | ChoiceValue::Bot { login } => login,
            ChoiceValue::Team { name } => name,
        };
        div()
            .flex_none()
            .max_w_full()
            .px_1p5()
            .rounded(px(8.))
            .text_xs()
            .truncate()
            .bg(cx.theme().muted)
            .child(visible(name.clone()))
            .into_any_element()
    }

    fn is_login(&self, login: &str) -> bool {
        matches!(&self.value, ChoiceValue::User { login: own, .. } if own == login)
    }
}

/// 空でない文字列の欄。
fn text(node: &Value, field: &str) -> Option<String> {
    node[field]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// 一覧を閉じ、選んだものが開く前から変わった。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub before: Vec<Choice>,
    pub after: Vec<Choice>,
}

/// 開いている一覧。
struct Listing {
    state: Entity<CommandState>,
    /// 開いたときに選んでいたもの。
    before: Vec<Choice>,
    query: String,
    choices: Vec<Choice>,
    /// `choices` に出していない、続きの数。
    more: usize,
    failure: Option<Failure>,
    /// 尋ねている問い合わせ。次のもので置き換える。
    search: Option<Task<()>>,
}

pub struct FieldPicker {
    field: Field,
    repository: RepositoryId,
    trust: Trust,
    selected: Vec<Choice>,
    /// 候補に出さないユーザー。プルリクエストの作成者には、レビューを頼めない。
    excluded: Option<String>,
    disabled: bool,
    listing: Option<Listing>,
}

impl EventEmitter<Chosen> for FieldPicker {}

impl FieldPicker {
    pub fn new(
        field: Field,
        repository: RepositoryId,
        trust: Trust,
        selected: Vec<Choice>,
    ) -> Self {
        Self {
            field,
            repository,
            trust,
            selected,
            excluded: None,
            disabled: false,
            listing: None,
        }
    }

    /// 候補を出して、選んでいる途中か。
    pub fn is_open(&self) -> bool {
        self.listing.is_some()
    }

    pub fn selected(&self) -> &[Choice] {
        &self.selected
    }

    /// 選んでいるものを替える（読み直したとき、変更を送れなかったとき）。[`Chosen`] は発行しない。
    pub fn set_selected(&mut self, selected: Vec<Choice>, cx: &mut Context<Self>) {
        self.selected = selected;
        cx.notify();
    }

    /// 選べなくする（送っている間と、権限がないとき）。
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        cx.notify();
    }

    /// `login` のユーザーを候補に出さない。
    pub fn exclude(&mut self, login: Option<String>, cx: &mut Context<Self>) {
        self.excluded = login;
        cx.notify();
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open == self.listing.is_some() {
            return;
        }
        if open {
            let state = cx.new(|cx| CommandState::new(window, cx));
            state.read(cx).focus_handle(cx).focus(window, cx);
            self.listing = Some(Listing {
                state,
                before: self.selected.clone(),
                query: String::new(),
                choices: self.selected.clone(),
                more: 0,
                failure: None,
                search: None,
            });
            self.search(String::new(), Duration::ZERO, window, cx);
        } else if let Some(listing) = self.listing.take() {
            let same = listing.before.len() == self.selected.len()
                && added(&listing.before, &self.selected).is_empty();
            if !same {
                cx.emit(Chosen {
                    before: listing.before,
                    after: self.selected.clone(),
                });
            }
        }
        cx.notify();
    }

    /// `query` に合う候補を、`delay` の後に GitHub に尋ねる。
    fn search(
        &mut self,
        query: String,
        delay: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = Request::GraphQl {
            query: match self.field {
                Field::Labels => LABELS,
                Field::Assignees | Field::Reviewers => USERS,
            },
            variables: json!({
                "owner": self.repository.owner,
                "name": self.repository.name,
                "query": query,
                "first": LIMIT,
            }),
        };
        let Some(listing) = &mut self.listing else {
            return;
        };
        listing.query = query;
        let trust = self.trust.clone();
        listing
            .state
            .update(cx, |state, cx| state.set_loading(true, window, cx));
        let search = cx.spawn_in(window, async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok(answer) = cx.update(|_, cx| client::send(request, &trust, cx)) else {
                return;
            };
            let result = answer.await;
            this.update_in(cx, |this, window, cx| this.found(result, window, cx))
                .ok();
        });
        listing.search.replace(search);
    }

    fn found(
        &mut self,
        result: client::Result<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(listing) = &mut self.listing else {
            return;
        };
        listing
            .state
            .update(cx, |state, cx| state.set_loading(false, window, cx));
        match result {
            Ok(data) => {
                let found = &data["repository"]["found"];
                let nodes = found["nodes"].as_array().map_or(&[][..], Vec::as_slice);
                let total = found["totalCount"].as_u64().unwrap_or_default();
                listing.more = usize::try_from(total)
                    .unwrap_or(usize::MAX)
                    .saturating_sub(nodes.len());
                // 絞り込んでいなければ、開いたときに選んでいたものを先頭に置く。
                let mut choices = if listing.query.is_empty() {
                    listing.before.clone()
                } else {
                    Vec::new()
                };
                let read = match self.field {
                    Field::Labels => Choice::label,
                    Field::Assignees | Field::Reviewers => Choice::user,
                };
                for choice in nodes.iter().filter_map(read) {
                    let excluded = self
                        .excluded
                        .as_deref()
                        .is_some_and(|login| choice.is_login(login));
                    if !excluded && !choices.iter().any(|known| known.id == choice.id) {
                        choices.push(choice);
                    }
                }
                listing.choices = choices;
                listing.failure = None;
            }
            Err(failure) => listing.failure = Some(failure),
        }
        cx.notify();
    }

    fn toggle(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(choice) = self
            .listing
            .as_ref()
            .and_then(|listing| listing.choices.get(row))
        else {
            return;
        };
        if let Some(ix) = self.selected.iter().position(|own| own.id == choice.id) {
            self.selected.remove(ix);
        } else {
            self.selected.push(choice.clone());
        }
        cx.notify();
    }

    fn render_listing(&self, listing: &Listing, this: &WeakEntity<Self>) -> Command {
        let items = listing.choices.iter().map(|choice| {
            let checked = self.selected.iter().any(|own| own.id == choice.id);
            let item = CommandItem::new()
                .label(visible(choice.title()))
                .checked(checked);
            match &choice.value {
                ChoiceValue::Label { label, description } => {
                    let label = label.clone();
                    let description = description.clone();
                    item.child(move |_, cx| label_row(&label, description.as_deref(), cx))
                }
                _ => item,
            }
        });
        let on_query = this.clone();
        let on_confirm = this.clone();
        let note = match (&listing.failure, listing.more) {
            (Some(failure), _) => Some(failure.text()),
            (None, 0) => None,
            (None, more) => Some(tr_format!(
                "ほかに {more} 件あります。語を打って絞り込んでください",
                "{more} more. Type to narrow the list",
                "{more}개 더 있습니다. 입력하여 범위를 좁히십시오"
            )),
        };
        Command::new(&listing.state)
            .items(items)
            .filterable(false)
            .bordered(false)
            .max_h(rems(20.))
            .placeholder(self.field.placeholder())
            .on_query(move |query, window, cx| {
                let query = query.to_owned();
                on_query
                    .update(cx, |this, cx| this.search(query, SEARCH_DELAY, window, cx))
                    .ok();
            })
            // 続けて選べるよう、閉じない。
            .on_confirm(move |index: IndexPath, _, cx| {
                on_confirm
                    .update(cx, |this, cx| this.toggle(index.row, cx))
                    .ok();
            })
            .empty(|_, _, cx| {
                div()
                    .py_4()
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr!("見つかりません", "Nothing found", "찾을 수 없습니다"))
            })
            .when_some(note, |this, note| {
                this.footer(move |_, _, cx| {
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(note.clone())
                })
            })
    }
}

/// 候補のラベルの行。選んだ印は部品が付ける。
fn label_row(label: &Label, description: Option<&str>, cx: &App) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(label.chip())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .children(description.map(|text| visible(text.to_owned()))),
        )
        .into_any_element()
}

impl Render for FieldPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key = self.field.key();
        let this = cx.entity().downgrade();
        let popover = Popover::new(SharedString::from(format!("{key}-popover")))
            .p_0()
            .w(px(320.))
            .open(self.listing.is_some())
            .on_open_change({
                let this = this.clone();
                move |open, window, cx| {
                    this.update(cx, |this, cx| {
                        this.set_open(*open && !this.disabled, window, cx);
                    })
                    .ok();
                }
            })
            .trigger(
                Button::new(SharedString::from(format!("choose-{key}")))
                    .ghost()
                    .xsmall()
                    .label(self.field.title())
                    .dropdown_caret(true)
                    .disabled(self.disabled),
            );
        let popover = match &self.listing {
            Some(listing) => popover.child(self.render_listing(listing, &this)),
            None => popover,
        };
        h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .items_start()
            .child(div().flex_none().w(px(140.)).child(popover))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .flex_wrap()
                    .gap_1()
                    .children(self.selected.iter().map(|choice| choice.chip(cx)))
                    .when(self.selected.is_empty(), |this| {
                        this.text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr!("なし", "None", "없음"))
                    }),
            )
    }
}

/// `after` のうち、`before` にないもの。
fn added(before: &[Choice], after: &[Choice]) -> Vec<Choice> {
    after
        .iter()
        .filter(|choice| !before.iter().any(|old| old.id == choice.id))
        .cloned()
        .collect()
}

/// 項目を変え終えられなかった。
#[derive(Debug, PartialEq, Eq)]
pub struct Unsaved {
    pub failure: Failure,
    /// 一部は届いたか。
    pub is_partial: bool,
}

/// issue かプルリクエスト `id`（GraphQL の ID）の `field` を、`before` から `after` に変える。
///
/// ラベルと担当は、変えた分だけを送る（ほかの人が付けたものを消さないように）。途中で失敗したら、
/// 残りは送らない。
pub async fn save(
    field: Field,
    id: String,
    before: &[Choice],
    after: &[Choice],
    trust: &Trust,
    cx: &mut AsyncApp,
) -> Result<(), Unsaved> {
    for (sent, request) in requests(field, &id, before, after).into_iter().enumerate() {
        let answer = cx.update(|cx| client::send(request, trust, cx)).await;
        answer.map_err(|failure| Unsaved {
            failure,
            is_partial: sent > 0,
        })?;
    }
    Ok(())
}

fn requests(field: Field, id: &str, before: &[Choice], after: &[Choice]) -> Vec<Request> {
    let added = added(before, after);
    let removed = self::added(after, before);
    let (add, remove) = match field {
        Field::Labels => (ADD_LABELS, REMOVE_LABELS),
        Field::Assignees => (ADD_ASSIGNEES, REMOVE_ASSIGNEES),
        Field::Reviewers => {
            if added.is_empty() && removed.is_empty() {
                return Vec::new();
            }
            // 頼むのをやめるには、残す相手のすべてを送り直すしかない。
            let union = removed.is_empty();
            return vec![request_reviews(
                id,
                if union { &added } else { after },
                union,
            )];
        }
    };
    [(add, added), (remove, removed)]
        .into_iter()
        .filter(|(_, choices)| !choices.is_empty())
        .map(|(query, choices)| {
            let ids: Vec<String> = choices.into_iter().map(|choice| choice.id).collect();
            Request::GraphQl {
                query,
                variables: json!({ "id": id, "ids": ids }),
            }
        })
        .collect()
}

fn request_reviews(id: &str, reviewers: &[Choice], union: bool) -> Request {
    let ids = |of: fn(&ChoiceValue) -> bool| -> Vec<&str> {
        reviewers
            .iter()
            .filter(|choice| of(&choice.value))
            .map(|choice| choice.id.as_str())
            .collect()
    };
    Request::GraphQl {
        query: REQUEST_REVIEWS,
        variables: json!({
            "id": id,
            "users": ids(|value| matches!(value, ChoiceValue::User { .. })),
            "bots": ids(|value| matches!(value, ChoiceValue::Bot { .. })),
            "teams": ids(|value| matches!(value, ChoiceValue::Team { .. })),
            "union": union,
        }),
    }
}

/// 応答の `repository` の `viewerPermission` で、項目を変えられるか。
pub fn can_edit(repository: &Value) -> bool {
    matches!(
        repository["viewerPermission"].as_str(),
        Some("TRIAGE" | "WRITE" | "MAINTAIN" | "ADMIN")
    )
}

/// `kind` で選べる項目。
pub fn fields_of(kind: ItemKind) -> &'static [Field] {
    match kind {
        ItemKind::Issue => &[Field::Assignees, Field::Labels],
        ItemKind::PullRequest => &[Field::Reviewers, Field::Assignees, Field::Labels],
    }
}

#[cfg(test)]
mod tests;

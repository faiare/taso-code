//! 取得の前に、送る先と送るものを確かめるダイアログ。
//!
//! 設定はリポジトリの中身なので、環境変数のトークンを、思わぬ相手に送らせるものもありうる。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, WeakEntity, Window, div, px,
};

use super::config::Endpoint;
use super::fetch::{FetchError, Request, host, is_exposed};
use super::template::{expand, variables};
use super::{GraphqlSchemas, environment};
use crate::localization::{tr, tr_format};

struct Row {
    endpoint: Endpoint,
    chosen: bool,
}

struct FetchForm {
    schemas: WeakEntity<GraphqlSchemas>,
    rows: Vec<Row>,
    /// アプリの環境変数にないものの値。入力したものは覚えない。
    missing: Vec<(String, Entity<InputState>)>,
    error: Option<SharedString>,
}

/// `endpoints` を取得してよいかを尋ね、選ばれたものを `schemas` に取らせる。
pub fn open(
    schemas: WeakEntity<GraphqlSchemas>,
    endpoints: Vec<Endpoint>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut missing: Vec<(String, Entity<InputState>)> = Vec::new();
    for (name, has_default) in endpoints
        .iter()
        .flat_map(Endpoint::written)
        .flat_map(variables)
    {
        let is_known = missing.iter().any(|(known, _)| known == name);
        if !is_known && !has_default && environment(name).is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).masked(true));
            missing.push((name.to_owned(), input));
        }
    }
    let first = missing.first().map(|(_, input)| input.clone());
    let rows = endpoints.into_iter().map(|endpoint| Row {
        endpoint,
        chosen: true,
    });
    let form = FetchForm {
        schemas,
        rows: rows.collect(),
        missing,
        error: None,
    };
    let form = cx.new(|_| form);
    window.open_dialog(cx, move |dialog, _, _| {
        let form = form.clone();
        dialog
            .title(tr!(
                "GraphQL スキーマを取得しますか？",
                "Fetch the GraphQL schema?",
                "GraphQL 스키마를 가져오시겠습니까?"
            ))
            .w(px(560.))
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label(tr!(
                        "キャンセル",
                        "Cancel",
                        "취소"
                    ))))
                    .child(
                        DialogAction::new().child(Button::new("ok").primary().label(tr!(
                            "取得",
                            "Fetch",
                            "가져오기"
                        ))),
                    ),
            )
            .on_ok(move |_, window, cx| form.update(cx, |form, cx| form.submit(window, cx)))
    });
    // 開く前にフォーカスを移すと、閉じたときに戻る先がこの入力になってしまう。
    if let Some(first) = first {
        first.update(cx, |input, cx| input.focus(window, cx));
    }
}

impl FetchForm {
    /// 環境変数の値。アプリの環境になければ、入力されたもの。
    fn value(&self, name: &str, cx: &App) -> Option<String> {
        environment(name).or_else(|| {
            let (_, input) = self.missing.iter().find(|(known, _)| known == name)?;
            let value = input.read(cx).value().trim().to_owned();
            (!value.is_empty()).then_some(value)
        })
    }

    /// 選ばれたものを送る。送れないものがあれば、理由を出して閉じない。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let chosen = self.rows.iter().filter(|row| row.chosen);
        let requests: Result<Vec<_>, FetchError> = chosen
            .map(|row| {
                let request = Request::new(&row.endpoint, &|name| self.value(name, cx))?;
                Ok((row.endpoint.clone(), request))
            })
            .collect();
        let error = match requests {
            Ok(requests) if requests.is_empty() => tr!(
                "取得するスキーマを選んでください",
                "Choose a schema to fetch",
                "가져올 스키마를 선택하세요"
            )
            .to_owned(),
            Ok(requests) => {
                self.schemas
                    .update(cx, |schemas, cx| schemas.fetch(requests, window, cx))
                    .ok();
                return true;
            }
            Err(error) => error.message(),
        };
        self.error = Some(error.into());
        cx.notify();
        false
    }

    /// `endpoint` に送るものの説明。
    fn notes(&self, endpoint: &Endpoint, cx: &App) -> Vec<String> {
        let mut notes = Vec::new();
        let url = expand(&endpoint.url, &|name| self.value(name, cx)).ok();
        if endpoint.url.contains("${")
            && let Some(host) = url.as_deref().and_then(host)
        {
            notes.push(tr_format!(
                "接続先: {host}",
                "Connects to: {host}",
                "연결 대상: {host}"
            ));
        }
        let headers: Vec<_> = endpoint.headers.iter().map(|(name, _)| &**name).collect();
        if !headers.is_empty() {
            let headers = headers.join(", ");
            notes.push(tr_format!(
                "送るヘッダー: {headers}",
                "Headers to send: {headers}",
                "보낼 헤더: {headers}"
            ));
        }
        let mut names: Vec<_> = endpoint
            .written()
            .flat_map(variables)
            .map(|(name, _)| name)
            .collect();
        names.sort_unstable();
        names.dedup();
        if !names.is_empty() {
            let names = names.join(", ");
            notes.push(tr_format!(
                "値を送る環境変数: {names}",
                "Environment variables whose values are sent: {names}",
                "값을 보낼 환경 변수: {names}"
            ));
        }
        if url.as_deref().is_some_and(is_exposed) {
            notes.push(
                tr!(
                    "http なので、暗号化されずに送られます",
                    "Sent without encryption because the URL uses http",
                    "http이므로 암호화되지 않고 전송됩니다"
                )
                .to_owned(),
            );
        }
        if endpoint.has_local {
            notes.push(
                tr!(
                    "この設定はローカルのスキーマも指しています。そのファイルがある間は、取得した\
                     スキーマは補完や診断に使われません",
                    "This configuration also names a local schema. While that file exists, the \
                     fetched schema isn't used for completion or diagnostics",
                    "이 설정은 로컬 스키마도 가리킵니다. 그 파일이 있는 동안에는 가져온 스키마가 \
                     자동 완성과 진단에 사용되지 않습니다"
                )
                .to_owned(),
            );
        }
        notes
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &Context<Self>) -> AnyElement {
        let url: SharedString = row.endpoint.url.clone().into();
        let heading = if self.rows.len() > 1 {
            Checkbox::new(("graphql-endpoint", ix))
                .label(url)
                .checked(row.chosen)
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    this.rows[ix].chosen = *checked;
                    cx.notify();
                }))
                .into_any_element()
        } else {
            div().font_semibold().child(url).into_any_element()
        };
        let notes = self.notes(&row.endpoint, cx);
        v_flex()
            .gap_1()
            .child(heading)
            .children(notes.into_iter().map(|note| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(note)
            }))
            .into_any_element()
    }
}

impl Render for FetchForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .map(|(ix, row)| self.render_row(ix, row, cx))
            .collect();
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                v_flex()
                    .id("graphql-endpoints")
                    .max_h(px(280.))
                    .gap_3()
                    .overflow_y_scrollbar()
                    .children(rows),
            )
            .children(self.missing.iter().map(|(name, input)| {
                v_flex()
                    .gap_1()
                    .child(tr_format!(
                        "環境変数 {name} の値（保存しません）",
                        "Value of the environment variable {name} (not saved)",
                        "환경 변수 {name}의 값 (저장하지 않음)"
                    ))
                    .child(Input::new(input).aria_label(name.clone()))
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr!(
                        "取得したスキーマは、リポジトリではなく「外部ファイル」に置きます。前に取得したものは置き換えます。",
                        "The schema is stored in External Files, not in the repository, and \
                         replaces the one fetched before.",
                        "가져온 스키마는 저장소가 아니라 ‘외부 파일’에 저장하며, 이전에 가져온 것은 바꿉니다."
                    )),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_color(cx.theme().danger).child(error))
            })
    }
}

//! issue・プルリクエスト・コメントの本文。GitHub から届いた、信頼しないマークダウンを見せる。
//!
//! 外の画像は取りに行かず、リンクに書き換えて見せる。`#123` などの参照も、同じところでリンクにする
//! （[`references`]）。

mod guard;
mod nesting;
mod references;

pub use references::web_url;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, ImageSource, IntoElement,
    ParentElement as _, Render, Styled as _, Task, Window,
};
use serde_json::json;

use super::client::{self, Request};
use super::visible::visible;
use super::{ItemId, ItemKind, RepositoryId};
use crate::localization::tr;
use crate::markdown_preview::opens_link;
use crate::trust::Trust;

/// 初めに見せる本文の上限。残りは「続きを表示」で出す。
const FIRST_BYTES: usize = 8 * 1024;
const FIRST_LINES: usize = 150;

/// これより大きい本文は、画面のスレッドで解析しない。
const SYNC_BYTES: usize = 4 * 1024;

/// 番号だけでは、issue かプルリクエストか分からない。
const KIND: &str = "query($owner: String!, $name: String!, $number: Int!) { \
     repository(owner: $owner, name: $name) { \
     issueOrPullRequest(number: $number) { __typename } } }";

pub enum BodyEvent {
    /// 同じリポジトリの issue かプルリクエストへのリンクが押された。
    Open(ItemId),
}

impl EventEmitter<BodyEvent> for Body {}

pub struct Body {
    /// `#123` などの参照の起点。
    repository: RepositoryId,
    trust: Trust,
    text: Entity<TextViewState>,
    /// 途中で切って見せているなら、全文。
    whole: Option<String>,
    /// 「続きを表示」を押した。
    is_opened: bool,
    /// 大きい本文の書き換え。
    rewriting: Option<Task<()>>,
    /// 押されたリンクの番号が、どちらのものかを尋ねている。次に押されたら置き換える。
    opening: Option<Task<()>>,
}

impl Body {
    pub fn new(
        markdown: &str,
        repository: RepositoryId,
        trust: Trust,
        cx: &mut Context<Self>,
    ) -> Self {
        let markdown = &references::reveal(markdown);
        let first = beginning(markdown);
        let mut this = Self {
            repository,
            trust,
            text: cx.new(|cx| TextViewState::markdown("", cx)),
            whole: (first.len() < markdown.len()).then(|| markdown.to_owned()),
            is_opened: false,
            rewriting: None,
            opening: None,
        };
        this.set_markdown(first.to_owned(), cx);
        this
    }

    fn set_markdown(&mut self, markdown: String, cx: &mut Context<Self>) {
        if markdown.len() <= SYNC_BYTES {
            let markdown = references::rewrite(&markdown, &self.repository);
            self.show(&markdown, cx);
            return;
        }
        let repository = self.repository.clone();
        self.rewriting = Some(cx.spawn(async move |this, cx| {
            let markdown = cx
                .background_spawn(async move { references::rewrite_large(&markdown, &repository) })
                .await;
            this.update(cx, |this, cx| {
                this.rewriting = None;
                this.show(&markdown, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// 書き換えた文を、部品に渡す。
    ///
    /// 部品は、前の文に続きを足しただけの文だと、足した分だけを切り出して解析する。確かめたのは全体なので、
    /// 前に空の行を置いて、必ず全体を解析させる。
    fn show(&mut self, markdown: &str, cx: &mut Context<Self>) {
        self.text.update(cx, |text, cx| {
            let extends = {
                let shown = text.rendered_text();
                !shown.source().is_empty() && markdown.starts_with(shown.source())
            };
            if extends {
                text.set_text(&format!("\n{markdown}"), cx);
            } else {
                text.set_text(markdown, cx);
            }
        });
    }

    pub fn show_whole(&mut self, cx: &mut Context<Self>) {
        if let Some(whole) = self.whole.take() {
            self.is_opened = true;
            self.set_markdown(whole, cx);
            cx.notify();
        }
    }

    fn click_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let Some(url) = references::web_url(url) else {
            return;
        };
        let Some(number) = references::item_number(&url, &self.repository) else {
            cx.open_url(&url);
            return;
        };
        let repository = self.repository.clone();
        let answer = client::send(
            Request::GraphQl {
                query: KIND,
                variables: json!({
                    "owner": repository.owner,
                    "name": repository.name,
                    "number": number,
                }),
            },
            &self.trust,
            cx,
        );
        self.opening = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let kind = answer.ok().and_then(|data| {
                match data["repository"]["issueOrPullRequest"]["__typename"].as_str()? {
                    "Issue" => Some(ItemKind::Issue),
                    "PullRequest" => Some(ItemKind::PullRequest),
                    _ => None,
                }
            });
            this.update(cx, |_, cx| match kind {
                Some(kind) => cx.emit(BodyEvent::Open(ItemId {
                    repository,
                    kind,
                    number,
                })),
                // 分からなければ、GitHub に任せる。
                None => cx.open_url(&url),
            })
            .ok();
        }));
    }

    /// 大きい本文の解析を待っていて、まだ中身を描けないか。
    pub fn is_pending(&self, cx: &App) -> bool {
        self.rewriting.is_some() || self.text.read(cx).is_parsing()
    }

    /// 作り直すと失うもの（開いた続き・フォーカス）があるか。文字の選択は、見えなくなると部品が消す。
    pub fn is_in_use(&self, window: &Window, cx: &App) -> bool {
        self.is_opened || self.text.read(cx).focus_handle().is_focused(window)
    }

    #[cfg(test)]
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let handle = self.text.read(cx).focus_handle().clone();
        window.focus(&handle, cx);
    }

    /// 書き換えた後の文と、続きがあるか。
    #[cfg(test)]
    pub fn shown(&self, cx: &App) -> (String, bool) {
        let text = self.text.read(cx).rendered_text();
        (text.source().to_owned(), self.whole.is_some())
    }
}

/// 初めに見せる分。上限を超えるなら、行の終わりで切る。
fn beginning(markdown: &str) -> &str {
    let end = markdown
        .match_indices('\n')
        .nth(FIRST_LINES - 1)
        .map_or(markdown.len(), |(ix, _)| ix);
    if end <= FIRST_BYTES {
        return &markdown[..end];
    }
    let limit = markdown.floor_char_boundary(FIRST_BYTES);
    let end = markdown[..limit]
        .rfind('\n')
        .filter(|end| *end > 0)
        .unwrap_or(limit);
    &markdown[..end]
}

impl Render for Body {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let text = TextView::new(&self.text)
            .selectable(true)
            // 見ただけで相手に伝わらないよう、外の画像を取りに行かない。
            .image_source(|_| ImageSource::from(|_: &mut Window, _: &mut App| None))
            // 開けないリンクは、ただの文字にする。
            .link(|link, _| references::web_url(&link.url).map(|url| link.clone().url(url)))
            // 文字と行き先が食い違うリンクを、押す前に見分けられるように。
            .link_tooltip(|url, window, cx| Tooltip::new(visible(url.clone())).build(window, cx))
            .on_link_click(move |url, event, _, cx| {
                if opens_link(event) {
                    this.update(cx, |this, cx| this.click_link(url, cx)).ok();
                }
            });
        v_flex()
            .w_full()
            .gap_2()
            .text_sm()
            .child(text)
            .children(self.whole.is_some().then(|| {
                Button::new(("show-whole", cx.entity_id()))
                    .ghost()
                    .small()
                    .self_start()
                    .label(tr!("続きを表示", "Show more", "더 보기"))
                    .on_click(cx.listener(|this, _, _, cx| this.show_whole(cx)))
            }))
    }
}

#[cfg(test)]
mod hostile_tests;
#[cfg(test)]
mod tests;

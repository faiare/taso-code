//! issue・プルリクエストの詳細のタブ。
//!
//! 上から、題と状態（[`header`]）・本文・会話を 1 つのリストに並べ、見える分だけを描く。本文の部品も、
//! 初めて見えたときに作る。下に、コメントを書く欄を置く。

mod data;
mod draft;
mod header;

use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window, div, list, prelude::FluentBuilder as _, px,
};

use super::body::{Body, BodyEvent};
use super::client::{self, Failure};
use super::fields::{self, Chosen, Field, FieldPicker, Unsaved, fields_of};
use super::visible::visible;
use super::{CONTEXT, Github, GithubEvent, ItemId, ItemKind, Refresh, date_time, guidance};
use crate::localization::{self, plural, tr, tr_format};
use crate::notifications::Notice;
use crate::trust::Trust;
use data::{Event, Item, ReviewState, Timeline};
use draft::{Draft, Sent};

/// 見える範囲の外にも描いておく高さ。
const OVERDRAW: f32 = 400.;
/// タブに出す題の、文字数の上限。
const TITLE_CHARS: usize = 24;
/// リストの、会話より前の行（題と状態・本文）。
const LEADING_ROWS: usize = 2;

pub struct DetailPage {
    id: ItemId,
    github: Entity<Github>,
    focus_handle: FocusHandle,
    item: Option<Item>,
    /// `item` の本文。初めて見えたときに作る。
    description: Option<Entity<Body>>,
    entries: Vec<Entry>,
    /// 会話の続きの位置。すべて読んでいれば `None`。
    next: Option<String>,
    /// 最後の読み込みの失敗。
    failure: Option<Failure>,
    loading: Option<Task<()>>,
    /// 投稿の後の読み直しで、末尾を見せる。
    reveal_end: bool,
    list: ListState,
    /// ラベル・担当・レビュー担当者。
    pickers: Vec<(Field, Entity<FieldPicker>)>,
    /// 項目の変更を送っているか。
    saving: bool,
    draft: Entity<Draft>,
    input: Entity<TextareaState>,
    _subscriptions: [Subscription; 4],
}

/// 会話の 1 件。
struct Entry {
    id: String,
    author: SharedString,
    date: SharedString,
    /// レビューなら、その結果と、行に付けたコメントの数。
    review: Option<(ReviewState, usize)>,
    markdown: String,
    /// 初めて見えたときに作る。
    body: Option<Entity<Body>>,
}

impl Entry {
    fn new(event: Event) -> Self {
        match event {
            Event::IssueComment {
                id,
                body,
                created_at,
                author,
            } => Self {
                id,
                author: data::login(author.as_ref()),
                date: date_time(&created_at),
                review: None,
                markdown: body,
                body: None,
            },
            Event::PullRequestReview {
                id,
                body,
                created_at,
                submitted_at,
                state,
                author,
                comments,
            } => Self {
                id,
                author: data::login(author.as_ref()),
                date: date_time(submitted_at.as_deref().unwrap_or(&created_at)),
                review: Some((state, comments.total_count)),
                markdown: body,
                body: None,
            },
        }
    }
}

fn comment_label() -> &'static str {
    tr!(
        "コメント（Markdown）",
        "Comment (Markdown)",
        "댓글(Markdown)"
    )
}

impl DetailPage {
    pub fn new(
        id: ItemId,
        github: Entity<Github>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = Draft::of(&id, cx);
        let text = draft.update(cx, |draft, _| {
            draft.shown();
            draft.text().to_owned()
        });
        cx.on_release(|this, cx| this.draft.update(cx, |draft, _| draft.closed()))
            .detach();
        let trust = github.read(cx).trust().clone();
        let pickers = Self::pickers(&id, &trust, cx);
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(3, 12)
                .default_value(text);
            localization::set_placeholder(&mut input, comment_label, window, cx);
            input
        });
        let subscriptions = [
            cx.subscribe(&github, |this, _, event: &GithubEvent, cx| {
                if matches!(event, GithubEvent::Changed(id) if *id == this.id) {
                    this.load(cx);
                }
            }),
            cx.observe(&draft, |_, _, cx| cx.notify()),
            cx.subscribe_in(&draft, window, |this, _, _: &Sent, window, cx| {
                this.sent(window, cx);
            }),
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    this.draft.update(cx, |draft, cx| draft.set_text(text, cx));
                }
                InputEvent::PressEnter {
                    secondary: true, ..
                } => this.send(cx),
                _ => {}
            }),
        ];
        let mut this = Self {
            id,
            github,
            focus_handle: cx.focus_handle(),
            item: None,
            description: None,
            entries: Vec::new(),
            next: None,
            failure: None,
            loading: None,
            reveal_end: false,
            list: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            pickers,
            saving: false,
            draft,
            input,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn pickers(
        id: &ItemId,
        trust: &Trust,
        cx: &mut Context<Self>,
    ) -> Vec<(Field, Entity<FieldPicker>)> {
        let new = |field: &Field| {
            let field = *field;
            let trust = trust.clone();
            let picker = cx.new(|cx| {
                let mut picker = FieldPicker::new(field, id.repository.clone(), trust, Vec::new());
                picker.set_disabled(true, cx);
                picker
            });
            cx.subscribe(&picker, move |this, picker, chosen: &Chosen, cx| {
                this.save(field, picker, chosen.clone(), cx);
            })
            .detach();
            (field, picker)
        };
        fields_of(id.kind).iter().map(new).collect()
    }

    /// 項目の変更を送る。画面を閉じても、最後まで続ける。
    fn save(
        &mut self,
        field: Field,
        picker: Entity<FieldPicker>,
        chosen: Chosen,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = &self.item else {
            return;
        };
        let subject = item.id.clone();
        let id = self.id.clone();
        let github = self.github.clone();
        let trust = github.read(cx).trust().clone();
        self.saving = true;
        self.update_pickers(cx);
        cx.spawn(async move |this, cx| {
            let Chosen { before, after } = chosen;
            let result = fields::save(field, subject, &before, &after, &trust, cx).await;
            this.update(cx, |this, cx| {
                this.saving = false;
                this.update_pickers(cx);
            })
            .ok();
            let Err(Unsaved {
                failure,
                is_partial,
            }) = result
            else {
                github.update(cx, |_, cx| cx.emit(GithubEvent::Changed(id)));
                return;
            };
            picker.update(cx, |picker, cx| picker.set_selected(before, cx));
            // 一部だけが変わっていることがあるので、読み直す。
            this.update(cx, Self::load).ok();
            github.update(cx, |_, cx| {
                let name = field.title().to_lowercase();
                let title = if is_partial {
                    tr_format!(
                        "{name}の変更は、途中までしか届いていません",
                        "Only part of the change to {name} was sent",
                        "{name} 변경 사항이 일부만 전송되었습니다"
                    )
                } else {
                    tr_format!(
                        "{name}を変更できません",
                        "Couldn't change {name}",
                        "{name}을(를) 변경할 수 없습니다"
                    )
                };
                let notice = Notice::error(failure.text()).title(title);
                cx.emit(GithubEvent::Notice(notice));
            });
        })
        .detach();
    }

    /// 項目を選べるかを、権限と送っている間かに合わせる。
    fn update_pickers(&self, cx: &mut Context<Self>) {
        let editable = self.item.as_ref().map(|item| &item.editable);
        for (field, picker) in &self.pickers {
            let can_edit = !self.saving && editable.is_some_and(|fields| fields.contains(field));
            picker.update(cx, |picker, cx| picker.set_disabled(!can_edit, cx));
        }
    }

    /// 読んだものを、項目の選択に反映する。
    fn fill_pickers(&self, cx: &mut Context<Self>) {
        let Some(item) = &self.item else {
            return;
        };
        for (field, picker) in &self.pickers {
            let author = item.author.as_ref().map(|author| author.login.to_string());
            picker.update(cx, |picker, cx| {
                // 選んでいる途中のものは、変えない。
                if !picker.is_open() {
                    picker.set_selected(item.chosen(*field).to_vec(), cx);
                }
                if *field == Field::Reviewers {
                    picker.exclude(author, cx);
                }
            });
        }
        self.update_pickers(cx);
    }

    /// タブに出す名前。
    pub fn title(&self) -> SharedString {
        let number = self.id.number;
        let Some(item) = &self.item else {
            return format!("#{number}").into();
        };
        let mut title: String = item.title.chars().take(TITLE_CHARS).collect();
        if title.len() < item.title.len() {
            title.push('…');
        }
        visible(format!("#{number} {title}"))
    }

    /// 閉じると失う、書きかけの文があるか。送っている途中の文も、届くまでは含める。
    pub fn has_draft(&self, cx: &App) -> bool {
        !self.draft.read(cx).text().trim().is_empty()
    }

    /// 全体を読み直す。会話は、読んであった数だけ（1 回に読める上限まで）を読む。
    fn load(&mut self, cx: &mut Context<Self>) {
        let answer = client::send(
            data::item(&self.id, self.entries.len()),
            self.github.read(cx).trust(),
            cx,
        );
        // 失敗の前に始めた読み込みでは、投稿できたかを確かめられない。
        let verifies = self.draft.read(cx).failure().is_some();
        self.loading = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match data::read_item(this.id.kind, answer) {
                    Ok(item) => {
                        this.show(item);
                        this.fill_pickers(cx);
                        if verifies {
                            this.draft.update(cx, Draft::forget_failure);
                        }
                    }
                    Err(failure) => this.failure = Some(failure),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn show(&mut self, mut item: Item) {
        let timeline = std::mem::take(&mut item.timeline_items);
        if self.item.as_ref().is_none_or(|old| old.body != item.body) {
            self.description = None;
        }
        self.item = Some(item);
        self.failure = None;
        // 変わっていないものは、本文の部品（開いた続きや選択）を引き継ぐ。
        let mut old: HashMap<String, Entry> = std::mem::take(&mut self.entries)
            .into_iter()
            .map(|entry| (entry.id.clone(), entry))
            .collect();
        self.next = timeline.next();
        self.entries = timeline
            .into_events()
            .map(|event| {
                let mut entry = Entry::new(event);
                entry.body = old
                    .remove(&entry.id)
                    .filter(|old| old.markdown == entry.markdown)
                    .and_then(|old| old.body);
                entry
            })
            .collect();
        let top = self.list.logical_scroll_top();
        self.list.reset(self.row_count());
        if std::mem::take(&mut self.reveal_end) {
            self.list.scroll_to_end();
        } else {
            self.list.scroll_to(top);
        }
    }

    /// 会話の続きを読む。
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.next.as_deref().filter(|_| self.loading.is_none()) else {
            return;
        };
        let answer = client::send(
            data::conversation(&self.id, next),
            self.github.read(cx).trust(),
            cx,
        );
        self.loading = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                match data::read_conversation(answer) {
                    Ok(timeline) => this.append(timeline),
                    Err(failure) => this.failure = Some(failure),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn append(&mut self, timeline: Timeline) {
        self.failure = None;
        let old = LEADING_ROWS + self.entries.len()..self.row_count();
        self.next = timeline.next();
        for event in timeline.into_events() {
            let entry = Entry::new(event);
            if self.entries.iter().all(|known| known.id != entry.id) {
                self.entries.push(entry);
            }
        }
        self.list.splice(old.clone(), self.row_count() - old.start);
    }

    /// 題と本文・会話・「さらに読み込む」の行の数。
    fn row_count(&self) -> usize {
        LEADING_ROWS + self.entries.len() + usize::from(self.next.is_some())
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(item) = &self.item else {
            return;
        };
        let trust = self.github.read(cx).trust().clone();
        self.draft
            .update(cx, |draft, cx| draft.send(&item.id, &trust, cx));
    }

    fn sent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.reveal_end = self.next.is_none();
        let id = self.id.clone();
        let notice = self.next.is_some().then(|| {
            // 会話の続きを読むまで、投稿したものは見えない。
            Notice::success(tr!(
                "コメントを投稿しました",
                "Comment posted",
                "댓글을 게시했습니다"
            ))
        });
        self.github.update(cx, |_, cx| {
            cx.emit(GithubEvent::Changed(id));
            if let Some(notice) = notice {
                cx.emit(GithubEvent::Notice(notice));
            }
        });
    }

    fn body(&self, markdown: &str, cx: &mut Context<Self>) -> Entity<Body> {
        let trust = self.github.read(cx).trust().clone();
        let body = cx.new(|cx| Body::new(markdown, self.id.repository.clone(), trust, cx));
        cx.subscribe(&body, |this, _, event: &BodyEvent, cx| {
            let BodyEvent::Open(id) = event;
            let id = id.clone();
            this.github
                .update(cx, |_, cx| cx.emit(GithubEvent::Open(id)));
        })
        .detach();
        body
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_pull = self.id.kind == ItemKind::PullRequest;
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("open-on-github")
                    .small()
                    .icon(IconName::ExternalLink)
                    .label(tr!("GitHub で開く", "Open on GitHub", "GitHub에서 열기"))
                    .on_click(cx.listener(|this, _, _, cx| cx.open_url(&this.id.url()))),
            )
            .when(is_pull, |this| {
                this.child(
                    Button::new("show-changes")
                        .small()
                        .label(tr!("変更を見る", "View changes", "변경 사항 보기"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let id = this.id.clone();
                            this.github
                                .update(cx, |_, cx| cx.emit(GithubEvent::OpenChanges(id)));
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("copy-url")
                    .ghost()
                    .small()
                    .icon(IconName::Copy)
                    .tooltip(tr!("URL をコピー", "Copy URL", "URL 복사"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(this.id.url()));
                    })),
            )
            .child(
                Button::new("refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .loading(self.loading.is_some())
                    .tooltip_with_action(
                        tr!("読み直す", "Refresh", "새로 고침"),
                        &Refresh,
                        Some(CONTEXT),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let row = div().w_full().px_4();
        match ix {
            0 => row
                .pt_3()
                .children(
                    self.item
                        .as_ref()
                        .map(|item| header::render(&self.id, item, &self.pickers, cx)),
                )
                .into_any_element(),
            1 => row
                .pt_3()
                .child(self.render_description(cx))
                .into_any_element(),
            _ => match ix - LEADING_ROWS {
                ix if ix < self.entries.len() => row
                    .pt_3()
                    .child(self.render_entry(ix, cx))
                    .into_any_element(),
                _ => row.py_3().child(self.render_more(cx)).into_any_element(),
            },
        }
    }

    fn render_description(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = &self.item else {
            return div().into_any_element();
        };
        let author = data::login(item.author.as_ref());
        let date = date_time(&item.created_at);
        let content = if item.body.trim().is_empty() {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "説明はありません",
                    "No description provided",
                    "설명이 없습니다"
                ))
                .into_any_element()
        } else {
            let body = match &self.description {
                Some(body) => body.clone(),
                None => self.body(&item.body, cx),
            };
            self.description = Some(body.clone());
            body.into_any_element()
        };
        card(author, date, None, Some(content), cx)
    }

    fn render_entry(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let entry = &self.entries[ix];
        let (author, date) = (entry.author.clone(), entry.date.clone());
        let note = entry.review.map(|(state, comments)| {
            let (text, color) = header::review_state(state, cx);
            let text = if comments == 0 {
                text.to_owned()
            } else {
                let noun = plural(comments, "line comment", "line comments");
                tr_format!(
                    "{text}・行コメント {comments} 件",
                    "{text} · {comments} {noun}",
                    "{text} · 줄 댓글 {comments}개"
                )
            };
            div().text_color(color).child(text).into_any_element()
        });
        let body = match &entry.body {
            _ if entry.markdown.trim().is_empty() => None,
            Some(body) => Some(body.clone()),
            None => Some(self.body(&entry.markdown, cx)),
        };
        self.entries[ix].body.clone_from(&body);
        let content = body.map(IntoElement::into_any_element);
        card(author, date, note, content, cx)
    }

    fn render_more(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.item.as_ref().map_or(0, |item| item.conversation_count);
        let rest = total.saturating_sub(self.entries.len());
        Button::new("load-more")
            .small()
            .w_full()
            .label(tr_format!(
                "さらに読み込む（残り {rest} 件）",
                "Load more ({rest} left)",
                "더 불러오기(남은 항목 {rest}개)"
            ))
            .loading(self.loading.is_some())
            .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.draft.read(cx);
        let sending = draft.is_sending();
        let failure = draft.failure().map(|failure| {
            let unknown = matches!(failure, Failure::Other(_));
            v_flex()
                .gap_1()
                .text_xs()
                .child(
                    div()
                        .id("comment-failure")
                        .role(Role::Alert)
                        .test_support()
                        .aria_label(failure.text())
                        .text_color(cx.theme().danger)
                        .child(failure.text()),
                )
                .when(unknown, |this| {
                    this.child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(tr!(
                                "投稿できたか分かりません。もう一度送る前に、読み直して確かめてください。",
                                "The comment may have been posted. Refresh and check before \
                                 sending it again.",
                                "게시되었는지 알 수 없습니다. 다시 보내기 전에 새로 고쳐 확인하십시오."
                            ))
                            .child(
                                Button::new("check-comment")
                                    .xsmall()
                                    .label(tr!("読み直す", "Refresh", "새로 고침"))
                                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                            ),
                    )
                })
        });
        v_flex()
            .flex_none()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .children(failure)
            .child(
                Textarea::new(&self.input)
                    .readonly(sending)
                    .aria_label(comment_label()),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("send-comment")
                        .primary()
                        .small()
                        .label(tr!("コメントする", "Comment", "댓글 달기"))
                        .loading(sending)
                        .disabled(!draft.can_send())
                        .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                ),
            )
    }
}

/// 本文かコメントの 1 件。
fn card(
    author: SharedString,
    date: SharedString,
    note: Option<AnyElement>,
    content: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let has_content = content.is_some();
    v_flex()
        .w_full()
        .border_1()
        .border_color(cx.theme().border)
        .rounded(cx.theme().radius)
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_2()
                .px_3()
                .py_1()
                .text_xs()
                .bg(cx.theme().muted)
                .when(has_content, |this| {
                    this.border_b_1().border_color(cx.theme().border)
                })
                .child(div().font_semibold().child(author))
                .child(div().text_color(cx.theme().muted_foreground).child(date))
                .children(note),
        )
        .children(content.map(|content| div().w_full().px_3().py_2().child(content)))
        .into_any_element()
}

impl Focusable for DetailPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DetailPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = v_flex()
            .id("github-detail")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.load(cx)))
            .size_full()
            .child(self.render_toolbar(cx));
        if self.item.is_none() {
            return page.child(match &self.failure {
                Some(failure) => guidance::failure(failure, cx),
                None => guidance::message(tr!("読み込んでいます…", "Loading…", "불러오는 중…"), cx),
            });
        }
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix: usize, _, cx| this.render_row(ix, cx)),
        );
        page.children(self.failure.as_ref().map(|failure| {
            // 前に読んだものは見せたままにする。
            div()
                .id("load-failure")
                .role(Role::Alert)
                .test_support()
                .aria_label(failure.text())
                .flex_none()
                .px_4()
                .py_1()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(failure.text())
        }))
        .child(
            div()
                .id("conversation")
                .flex_1()
                .min_h_0()
                .child(rows.size_full())
                .vertical_scrollbar(&self.list),
        )
        .child(self.render_composer(cx))
    }
}

#[cfg(test)]
mod tests;

//! 変更のタブの描画。

use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffAnnotation, DiffFile, DiffLinePosition, DiffSide, DiffState,
};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex,
    v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::api::{ChangedFile, Comment, Thread, Verdict};
use super::review::{Draft, Target, comment_label, review_body_label};
use super::tree::Row;
use super::{ChangesPage, Content, LIST, Shown};
use crate::git::{ChangeKind, short_rev};
use crate::git_log::ROW_HEIGHT;
use crate::git_log::change_list::{change_color, indent};
use crate::github::body::Body;
use crate::github::visible::{has_hidden, visible};
use crate::github::{CONTEXT, GithubEvent, Refresh, guidance};
use crate::localization::{plural, tr, tr_format};
use crate::selected_row;

const FILES_WIDTH: Pixels = px(280.);
const INPUT_HEIGHT: Pixels = px(96.);
/// 警告に並べる行の数の上限。
const HIDDEN_LINES: usize = 5;
/// 行に付かないスレッドを、1 度に描く数。部品はまとめて 1 行に描くので、多いとスクロールが重くなる。
const LOOSE_PER_PAGE: usize = 5;
/// 行に付かないスレッドをまとめた枠。
const LOOSE_CARD: &str = "loose-card";

const THREAD_CARD: &str = "thread:";

fn thread_card(id: &str) -> ElementId {
    ElementId::Name(format!("{THREAD_CARD}{id}").into())
}

fn draft_card(id: u64) -> ElementId {
    ElementId::Name(format!("draft:{id}").into())
}

impl ChangesPage {
    /// 差分に挟むものと、行に付かないスレッド。行に付かないものは、1 枚の枠にまとめてファイルの先頭に出す。
    fn annotations(
        &self,
        diff: &DiffState,
        path: &SharedString,
    ) -> (Vec<DiffAnnotation>, Vec<usize>) {
        let mut annotations = Vec::new();
        let mut loose = Vec::new();
        for (ix, thread) in self.threads.iter().enumerate() {
            if thread.path != *path {
                continue;
            }
            let position = thread
                .side()
                .zip(thread.line)
                .map(|(side, line)| DiffLinePosition::new(path.clone(), side, line))
                .filter(|position| diff.has_line(position));
            match position {
                Some(position) => {
                    annotations.push(DiffAnnotation::line(thread_card(&thread.id), position));
                }
                None => loose.push(ix),
            }
        }
        if !loose.is_empty() {
            annotations.push(DiffAnnotation::file(LOOSE_CARD, path.clone()));
        }
        // 書きかけは、見落とさないよう、まとめずに出す。返信は、スレッドの中に出す。
        let head = self.overview.as_ref().map(|overview| &overview.head);
        annotations.extend(self.drafts.iter().filter_map(|draft| match &draft.target {
            Target::Lines { range, commit } if range.path() == path => {
                let id = draft_card(draft.id);
                // 前の版の行番号は、この版の行とは合わない。
                let position = (Some(commit) == head)
                    .then(|| DiffLinePosition::new(path.clone(), range.end_side(), range.end()))
                    .filter(|position| diff.has_line(position));
                Some(match position {
                    Some(position) => DiffAnnotation::line(id, position),
                    None => DiffAnnotation::file(id, path.clone()),
                })
            }
            _ => None,
        }));
        (annotations, loose)
    }

    fn render_card(
        &mut self,
        id: &ElementId,
        loose: &[usize],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ElementId::Name(name) = id else {
            return div().into_any_element();
        };
        if name.as_ref() == LOOSE_CARD {
            return self.render_loose_threads(loose, cx);
        }
        let thread = name
            .strip_prefix(THREAD_CARD)
            .and_then(|id| self.threads.iter().position(|thread| thread.id == *id));
        if let Some(ix) = thread {
            return self.render_thread(ix, cx);
        }
        self.drafts
            .iter()
            .find(|draft| draft_card(draft.id) == *id)
            .map_or_else(
                || div().into_any_element(),
                |draft| {
                    card(cx)
                        .child(self.render_draft(draft, cx))
                        .into_any_element()
                },
            )
    }

    /// 行に付かないスレッド。閉じていれば数だけを、開けば 1 ページ分を出す。返信を書いている
    /// スレッドは、いつでも出す。
    fn render_loose_threads(&mut self, loose: &[usize], cx: &mut Context<Self>) -> AnyElement {
        let count = loose.len();
        let last = count.saturating_sub(1) / LOOSE_PER_PAGE;
        let page = self.loose_page.map(|page| page.min(last));
        let range = page.map_or(0..0, |page| {
            let start = page * LOOSE_PER_PAGE;
            start..(start + LOOSE_PER_PAGE).min(count)
        });
        let replying: HashSet<&SharedString> = self
            .drafts
            .iter()
            .filter_map(|draft| match &draft.target {
                Target::Reply { thread, .. } => Some(thread),
                Target::Lines { .. } => None,
            })
            .collect();
        let threads = || {
            loose
                .iter()
                .enumerate()
                .filter_map(|(place, ix)| Some((place, *ix, self.threads.get(*ix)?)))
        };
        let open = threads().filter(|(.., thread)| !thread.is_resolved).count();
        let shown: Vec<usize> = threads()
            .filter(|(place, _, thread)| range.contains(place) || replying.contains(&thread.id))
            .map(|(_, ix, _)| ix)
            .collect();
        let threads: Vec<AnyElement> = shown
            .into_iter()
            .map(|ix| self.render_thread(ix, cx))
            .collect();
        v_flex()
            .child(Self::render_loose_header(count, open, page, cx))
            .children(threads)
            .into_any_element()
    }

    /// 行に付かないスレッドの数と、開閉・ページのボタン。
    fn render_loose_header(
        count: usize,
        open: usize,
        page: Option<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let threads = plural(count, "conversation", "conversations");
        let text = tr_format!(
            "この版の行に付いていない会話 {count} 件（未解決 {open} 件）",
            "{count} {threads} not on a line of this version ({open} unresolved)",
            "이 버전의 줄에 없는 대화 {count}개(미해결 {open}개)"
        );
        let turn = |id: &'static str, icon: IconName, label: &'static str, to: Option<usize>| {
            Button::new(id)
                .xsmall()
                .ghost()
                .icon(icon)
                .accessibility_label(label)
                .tooltip(label)
                .disabled(to.is_none())
                .on_click(cx.listener(move |this, _, _, cx| this.turn_loose_page(to, cx)))
        };
        let pages = page.filter(|_| count > LOOSE_PER_PAGE).map(|page| {
            let first = page * LOOSE_PER_PAGE + 1;
            let last = ((page + 1) * LOOSE_PER_PAGE).min(count);
            h_flex()
                .gap_1()
                .child(turn(
                    "previous-loose-threads",
                    IconName::ChevronLeft,
                    tr!("前の会話", "Previous conversations", "이전 대화"),
                    page.checked_sub(1),
                ))
                .child(muted(format!("{first}–{last}"), cx))
                .child(turn(
                    "next-loose-threads",
                    IconName::ChevronRight,
                    tr!("次の会話", "Next conversations", "다음 대화"),
                    (last < count).then_some(page + 1),
                ))
        });
        let is_open = page.is_some();
        card(cx).child(
            h_flex()
                .id("loose-threads")
                .test_support()
                .role(Role::Group)
                .aria_label(text.clone())
                .flex_wrap()
                .gap_2()
                .child(muted(text, cx))
                .child(
                    Button::new("toggle-loose-threads")
                        .xsmall()
                        .ghost()
                        .label(if is_open {
                            tr!("たたむ", "Hide", "접기")
                        } else {
                            tr!("表示", "Show", "표시")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.turn_loose_page((!is_open).then_some(0), cx);
                        })),
                )
                .children(pages),
        )
    }

    /// 行に付かないスレッドの `page` を見せる。`None` なら閉じる。
    fn turn_loose_page(&mut self, page: Option<usize>, cx: &mut Context<Self>) {
        self.loose_page = page;
        // 見終えたページの本文を、持ち続けない。見えているものは、描くときに作り直す。
        self.bodies.clear();
        cx.notify();
    }

    fn render_thread(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let thread = &self.threads[ix];
        let id = thread.id.clone();
        let is_open = !thread.is_resolved || self.opened_threads.contains(&id);
        let header = Self::render_thread_header(thread, is_open, cx);
        if !is_open {
            return card(cx).child(header).into_any_element();
        }
        let hidden = thread
            .comments
            .total_count
            .saturating_sub(thread.comments.nodes.len());
        let comments = thread.comments.nodes.clone();
        let can_reply = thread.viewer_can_reply;
        let comments: Vec<AnyElement> = comments
            .iter()
            .map(|comment| self.render_comment(comment, cx))
            .collect();
        let replies: Vec<AnyElement> = self
            .drafts
            .iter()
            .filter(|draft| matches!(&draft.target, Target::Reply { thread, .. } if *thread == id))
            .map(|draft| self.render_draft(draft, cx))
            .collect();
        let reply = can_reply.then(|| {
            let thread = id.clone();
            Button::new(named("reply", &id))
                .xsmall()
                .outline()
                .label(tr!("返信", "Reply", "답글"))
                .disabled(self.is_sending)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.reply_to(&thread, window, cx);
                }))
        });
        card(cx)
            .child(header)
            .children(comments)
            .when(hidden > 0, |this| {
                let noun = plural(hidden, "comment", "comments");
                this.child(muted(
                    tr_format!(
                        "ほかに {hidden} 件のコメントがあります。GitHub で見てください",
                        "{hidden} more {noun}. View them on GitHub",
                        "댓글이 {hidden}개 더 있습니다. GitHub에서 확인하십시오"
                    ),
                    cx,
                ))
            })
            .children(replies)
            .child(h_flex().children(reply))
            .into_any_element()
    }

    /// 付いている行と、解決済み・古いことの印。解決済みなら、開閉するボタンを付ける。
    fn render_thread_header(
        thread: &Thread,
        is_open: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let place = if thread.side().is_none() {
            tr!("ファイル全体", "Whole file", "파일 전체").to_owned()
        } else if let Some(lines) = thread.lines() {
            line_label(lines)
        } else if let Some(lines) = thread.original_lines() {
            let lines = line_label(lines);
            tr_format!(
                "前の版の {lines}",
                "{lines} of an earlier version",
                "이전 버전의 {lines}"
            )
        } else {
            String::new()
        };
        let toggle = thread.is_resolved.then(|| {
            let id = thread.id.clone();
            let label = if is_open {
                tr!("たたむ", "Hide", "접기")
            } else {
                tr!("表示", "Show", "표시")
            };
            Button::new(named("toggle", &thread.id))
                .xsmall()
                .ghost()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.opened_threads.remove(&id) {
                        this.opened_threads.insert(id.clone());
                    }
                    cx.notify();
                }))
        });
        h_flex()
            .gap_2()
            .child(muted(place, cx))
            .when(thread.is_resolved, |this| {
                this.child(Tag::success().outline().small().child(tr!(
                    "解決済み",
                    "Resolved",
                    "해결됨"
                )))
            })
            .when(thread.is_outdated, |this| {
                this.child(Tag::warning().outline().small().child(tr!(
                    "古い",
                    "Outdated",
                    "오래됨"
                )))
            })
            .children(toggle)
    }

    fn render_comment(&mut self, comment: &Comment, cx: &mut Context<Self>) -> AnyElement {
        let author = comment
            .author
            .as_ref()
            // 消えた利用者は、GitHub も ghost と出す。
            .map_or_else(|| "ghost".into(), |author| author.login.clone());
        let body = self.body(comment, cx);
        v_flex()
            .id(named("comment", &comment.id))
            .test_support()
            .aria_label(visible(comment.body.clone()))
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().font_semibold().text_sm().child(author))
                    .child(muted(time_label(&comment.created_at), cx))
                    .when(comment.is_pending(), |this| {
                        this.child(Tag::warning().outline().small().child(tr!(
                            "GitHub で未送信",
                            "Pending on GitHub",
                            "GitHub에서 대기 중"
                        )))
                    }),
            )
            .child(div().text_sm().child(body))
            .into_any_element()
    }

    /// `comment` の本文。見えたものだけを作り、変わらない間は使い続ける。
    fn body(&mut self, comment: &Comment, cx: &mut Context<Self>) -> Entity<Body> {
        if let Some((text, body)) = self.bodies.get(&comment.id)
            && *text == comment.body
        {
            return body.clone();
        }
        let body = self.new_body(&comment.body, cx);
        self.bodies
            .insert(comment.id.clone(), (comment.body.clone(), body.clone()));
        body
    }

    fn render_draft(&self, draft: &Draft, cx: &Context<Self>) -> AnyElement {
        let id = draft.id;
        let place = match &draft.target {
            Target::Lines { range, commit } => {
                // 両側にまたがる範囲は、番号を比べられない。
                let start = if range.side() == range.end_side() {
                    range.start()
                } else {
                    range.end()
                };
                let lines = line_label((start, range.end()));
                let head = self.overview.as_ref().map(|overview| &overview.head);
                Some(if Some(commit) == head {
                    lines
                } else {
                    let commit = short_rev(commit);
                    tr_format!(
                        "前の版（{commit}）の {lines}",
                        "{lines} of an earlier version ({commit})",
                        "이전 버전({commit})의 {lines}"
                    )
                })
            }
            Target::Reply { .. } => None,
        };
        let content = match &draft.queued {
            Some(body) => self.render_queued(id, body, cx),
            None => self.render_composer(draft, cx),
        };
        v_flex()
            .id(named("draft-content", &id.to_string()))
            .test_support()
            .gap_2()
            .children(place.map(|place| muted(place, cx)))
            .child(content)
            .into_any_element()
    }

    fn render_queued(&self, id: u64, body: &Entity<Body>, cx: &Context<Self>) -> AnyElement {
        let key = id.to_string();
        v_flex()
            .gap_2()
            .child(h_flex().child(Tag::info().outline().small().child(tr!(
                "レビューと一緒に送ります",
                "Will be sent with the review",
                "리뷰와 함께 전송됩니다"
            ))))
            .child(div().text_sm().child(body.clone()))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new(named("edit", &key))
                            .xsmall()
                            .outline()
                            .label(tr!("編集", "Edit", "편집"))
                            .disabled(self.is_sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit(id, window, cx);
                            })),
                    )
                    .child(
                        Button::new(named("discard", &key))
                            .xsmall()
                            .ghost()
                            .label(tr!("削除", "Delete", "삭제"))
                            .disabled(self.is_sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.discard(id, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_composer(&self, draft: &Draft, cx: &Context<Self>) -> AnyElement {
        let id = draft.id;
        let key = id.to_string();
        let send_now = Button::new(named("send-now", &key))
            .small()
            .outline()
            .label(tr!("今すぐ送る", "Send now", "바로 보내기"))
            .disabled(!self.can_send() || self.pending.is_some())
            .when(self.pending.is_some(), |this| {
                this.tooltip(tr!(
                    "GitHub に、まだ送っていないレビューがあります。先にそのレビューを送ってください",
                    "You have a pending review on GitHub. Submit it first",
                    "GitHub에 아직 제출하지 않은 리뷰가 있습니다. 먼저 그 리뷰를 제출하십시오"
                ))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.send_now(id, window, cx)));
        v_flex()
            .gap_2()
            .child(
                Textarea::new(&draft.input)
                    .h(INPUT_HEIGHT)
                    .disabled(self.is_sending)
                    .aria_label(comment_label()),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new(named("queue", &key))
                            .small()
                            .primary()
                            .label(tr!("レビューに追加", "Add to review", "리뷰에 추가"))
                            .disabled(self.is_sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.queue(id, window, cx);
                            })),
                    )
                    .child(send_now)
                    .child(
                        Button::new(named("discard", &key))
                            .small()
                            .ghost()
                            .label(tr!("キャンセル", "Cancel", "취소"))
                            .disabled(self.is_sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.discard(id, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let number = self.id.number;
        let (additions, deletions) = self
            .files
            .iter()
            .fold((0, 0), |(additions, deletions), file| {
                (additions + file.additions, deletions + file.deletions)
            });
        let queued = self.queued().count();
        let back = self.id.clone();
        let url = self.files_url();
        h_flex()
            .flex_none()
            .h_10()
            .w_full()
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(
                Button::new("back-to-detail")
                    .small()
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .label(tr!("詳細", "Details", "상세 정보"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = back.clone();
                        this.github
                            .update(cx, |_, cx| cx.emit(GithubEvent::Open(id)));
                    })),
            )
            .child(
                div().flex_1().min_w_0().truncate().children(
                    self.overview
                        .as_ref()
                        .map(|overview| format!("{} #{number}", visible(overview.title.clone()))),
                ),
            )
            .children(
                self.overview
                    .is_some()
                    .then(|| change_counts(additions, deletions, cx)),
            )
            .child(
                Button::new("open-review")
                    .small()
                    .primary()
                    .label(if queued == 0 {
                        tr!("レビュー", "Review", "리뷰").to_owned()
                    } else {
                        tr_format!(
                            "レビュー（{queued}）",
                            "Review ({queued})",
                            "리뷰({queued})"
                        )
                    })
                    .disabled(self.overview.is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.is_review_open = !this.is_review_open;
                        if this.is_review_open {
                            this.review_body
                                .update(cx, |body, cx| body.focus(window, cx));
                        } else {
                            this.focus_handle.focus(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(open_on_github("open-on-github", url))
            .child(
                Button::new("refresh")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .tooltip_with_action(
                        tr!("再読み込み", "Refresh", "새로 고침"),
                        &Refresh,
                        Some(CONTEXT),
                    )
                    .disabled(self.is_sending || self.load.is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.refresh(&Refresh, window, cx);
                    })),
            )
    }

    /// GitHub の、変更したファイルのページ。
    fn files_url(&self) -> String {
        format!("{}/files", self.id.url())
    }

    /// 差分の上に出す、見ているものについての注意。
    fn render_banners(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let overview = self.overview.as_ref();
        let behind = overview.filter(|_| self.is_behind).map(|overview| {
            let commit = short_rev(&overview.head);
            tr_format!(
                "見ているのは {commit} の版で、新しいコミットがあります。コメントとレビューはこの版に付き、行がずれて見えることがあります。再読み込みすると、新しい版を表示します",
                "You are viewing {commit}, and there are newer commits. Comments and reviews go to this version, and lines may look shifted. Refresh to see the latest version",
                "보고 있는 버전은 {commit}이며, 새로운 커밋이 있습니다. 댓글과 리뷰는 이 버전에 달리고 줄이 어긋나 보일 수 있습니다. 새로 고치면 최신 버전이 표시됩니다"
            )
        });
        let loaded = self.files.iter().filter(|file| file.kind.is_some()).count();
        let partial = overview
            .filter(|overview| self.load.is_none() && loaded < overview.changed_files)
            .map(|overview| {
                let all = overview.changed_files;
                tr_format!(
                    "変更された {all} 件のファイルのうち、{loaded} 件だけを表示しています。ほかは GitHub で見てください",
                    "Showing only {loaded} of {all} changed files. View the rest on GitHub",
                    "변경된 파일 {all}개 중 {loaded}개만 표시합니다. 나머지는 GitHub에서 확인하십시오"
                )
            });
        // 何も読めていなければ、代わりに案内を出す。
        let failure = self
            .failure
            .as_ref()
            .filter(|_| overview.is_some())
            .map(|failure| {
                let reason = failure.text();
                tr_format!(
                    "最新の状態を読み込めませんでした: {reason}",
                    "Couldn't load the latest state: {reason}",
                    "최신 상태를 불러올 수 없습니다: {reason}"
                )
            });
        v_flex().flex_none().w_full().children(
            [
                ("behind", behind),
                ("partial", partial),
                ("failure", failure),
            ]
            .into_iter()
            .filter_map(|(id, text)| Some((id, text?)))
            .map(|(id, text)| {
                div()
                    .id(id)
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text.clone())
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().warning)
                    .child(text)
            }),
        )
    }

    /// レビューの種類を選ぶメニューのボタン。
    fn render_verdict(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        let current = self.verdict;
        let label = verdict_label(current);
        Button::new("verdict")
            .outline()
            .small()
            .label(label)
            .accessibility_label(tr_format!(
                "レビューの種類: {label}",
                "Review type: {label}",
                "리뷰 유형: {label}"
            ))
            .dropdown_caret(true)
            .disabled(self.is_sending)
            .dropdown_menu(move |menu, _, _| {
                [Verdict::Comment, Verdict::Approve, Verdict::RequestChanges]
                    .into_iter()
                    .fold(menu, |menu, verdict| {
                        let this = this.clone();
                        menu.item(
                            PopupMenuItem::new(verdict_label(verdict))
                                .checked(verdict == current)
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |this, cx| {
                                        this.verdict = verdict;
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        )
                    })
            })
    }

    /// レビュー全体への本文と種類を選び、送る欄。
    fn render_review(&self, cx: &Context<Self>) -> impl IntoElement {
        let is_own = self
            .overview
            .as_ref()
            .is_some_and(|overview| overview.is_own);
        let commit = short_rev(self.review_commit().unwrap_or_default());
        let queued = self.queued().count();
        let queued_noun = plural(queued, "comment", "comments");
        let writing = self
            .drafts
            .iter()
            .filter(|draft| draft.queued.is_none())
            .count();
        let pending = self.pending.as_ref().map(|review| review.comments);
        v_flex()
            .id("review-form")
            .test_support()
            .flex_none()
            .w_full()
            .p_3()
            .gap_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Textarea::new(&self.review_body)
                    .h(INPUT_HEIGHT)
                    .disabled(self.is_sending)
                    .aria_label(review_body_label()),
            )
            .when(!is_own, |this| {
                this.child(h_flex().child(self.render_verdict(cx)))
            })
            .child(muted(
                tr_format!(
                    "{commit} の版へのレビューとして、ためたコメント {queued} 件と一緒に送ります",
                    "Submits a review of {commit} with {queued} added {queued_noun}",
                    "{commit} 버전에 대한 리뷰로, 추가한 댓글 {queued}개와 함께 보냅니다"
                ),
                cx,
            ))
            .children(pending.map(|count| {
                let noun = plural(count, "comment", "comments");
                muted(
                    tr_format!(
                        "GitHub にためてある未送信のレビュー（コメント {count} 件）も、一緒に送ります",
                        "Your pending review on GitHub ({count} {noun}) will be submitted together",
                        "GitHub에 대기 중인 리뷰(댓글 {count}개)도 함께 제출합니다"
                    ),
                    cx,
                )
            }))
            .when(writing > 0, |this| {
                let noun = plural(writing, "comment is", "comments are");
                this.child(muted(
                    tr_format!(
                        "書いている途中のコメント {writing} 件は、レビューに追加するまで送りません",
                        "{writing} unfinished {noun} not included until added to the review",
                        "작성 중인 댓글 {writing}개는 리뷰에 추가할 때까지 보내지 않습니다"
                    ),
                    cx,
                ))
            })
            .child(
                h_flex().child(
                    Button::new("submit-review")
                        .small()
                        .primary()
                        .label(if self.is_sending {
                            tr!("送っています…", "Sending…", "보내는 중…")
                        } else {
                            tr!("レビューを送る", "Submit review", "리뷰 제출")
                        })
                        .disabled(!self.can_send())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.submit_review(window, cx)),
                        ),
                ),
            )
    }

    fn render_rows(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|ix| Some((ix, self.rows.get(ix)?)))
            .map(|(ix, row)| self.render_row(ix, row, window, cx))
            .collect()
    }

    fn render_row(
        &self,
        row_ix: usize,
        row: &Row,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let path = row.path();
        let is_selected = self.selected.as_ref() == Some(path);
        let (Row::Directory { depth, .. } | Row::File { depth, .. }) = row;
        let mut item = ListItem::new(named("pr-file", path))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl(indent(*depth))
            .pr_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(visible(path.clone()))
            .aria_selected(is_selected);
        if is_selected {
            item = selected_row::highlight(item, self.focus_handle.is_focused(window), cx);
        }
        match row {
            Row::Directory {
                name, collapsed, ..
            } => {
                let path = path.clone();
                let icon = if *collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                item.aria_expanded(!collapsed)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(Icon::new(icon).xsmall())
                            .child(div().min_w_0().truncate().child(visible(name.clone()))),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus_handle.focus(window, cx);
                        this.select(row_ix, window, cx);
                        this.toggle_directory(&path, cx);
                    }))
                    .into_any_element()
            }
            Row::File { ix, .. } => item
                .children(
                    self.files
                        .get(*ix)
                        .map(|file| self.render_file_name(file, cx)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_handle.focus(window, cx);
                    this.select(row_ix, window, cx);
                }))
                .into_any_element(),
        }
    }

    fn render_file_name(&self, file: &ChangedFile, cx: &App) -> impl IntoElement + use<> {
        let name = file.path.rsplit('/').next().unwrap_or(&file.path);
        let comments = self.comment_counts.get(&file.path).copied().unwrap_or(0);
        let muted = cx.theme().muted_foreground;
        let (letter, color) = file
            .kind
            .map_or(("", muted), |kind| (kind.letter(), change_color(kind, cx)));
        h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(div().flex_none().w_3().text_color(color).child(letter))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(visible(name.to_owned())),
            )
            .when(comments > 0, |this| {
                let noun = plural(comments, "comment", "comments");
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .child(tr_format!(
                            "コメント {comments}",
                            "{comments} {noun}",
                            "댓글 {comments}"
                        )),
                )
            })
            .when(file.kind.is_some(), |this| {
                this.child(change_counts(file.additions, file.deletions, cx))
            })
    }

    fn render_files(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("pr-files")
            .role(Role::List)
            .size_full()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                uniform_list(
                    "pr-file-rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        this.render_rows(range, window, cx)
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll_handle),
            )
            .vertical_scrollbar(&self.scroll_handle)
    }

    fn render_shown(&self, shown: &Shown, cx: &Context<Self>) -> AnyElement {
        let diff = match &shown.content {
            Content::Diff(diff) => diff,
            Content::Parsing => return guidance::message(loading(), cx).into_any_element(),
            Content::Failed(error) => {
                return guidance::message(error.clone(), cx)
                    .child(open_on_github("open-file-on-github", self.files_url()))
                    .into_any_element();
            }
        };
        let page = cx.entity().downgrade();
        let adding = page.clone();
        let file = shown.file.clone();
        let url = self.files_url();
        let (annotations, loose) = self.annotations(diff.read(cx), &file.path);
        let diff = Diff::new(diff)
            .size_full()
            .annotations(annotations)
            .render_annotation(move |annotation, _, cx| {
                page.update(cx, |page, cx| page.render_card(annotation.id(), &loose, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .notice(move |_: &DiffFile, _, cx| Some(render_notice(&file, &url, cx)))
            .when(!self.is_sending, |this| {
                this.on_add_annotation(move |range, window, cx| {
                    adding
                        .update(cx, |page, cx| page.comment_on(range, window, cx))
                        .ok();
                })
            })
            .when(has_hidden(&shown.file.path), |this| {
                // 部品の見出しは、名前をそのまま描く。
                this.render_header(|file, _, _| {
                    div()
                        .min_w_0()
                        .truncate()
                        .child(visible(file.path().clone()))
                })
            });
        v_flex()
            .size_full()
            .children(
                (!shown.hidden_lines.is_empty()).then(|| render_hidden(&shown.hidden_lines, cx)),
            )
            .child(div().flex_1().min_h_0().child(diff))
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.overview.is_none() {
            return match &self.failure {
                Some(failure) => guidance::failure(failure, cx).into_any_element(),
                None => guidance::message(loading(), cx).into_any_element(),
            };
        }
        let Some(shown) = &self.shown else {
            return guidance::message(
                if self.load.is_some() {
                    loading()
                } else {
                    tr!(
                        "変更されたファイルはありません",
                        "No changed files",
                        "변경된 파일이 없습니다"
                    )
                },
                cx,
            )
            .into_any_element();
        };
        let content = self.render_shown(shown, cx);
        h_resizable("pr-changes-panes")
            .child(
                resizable_panel()
                    .size(FILES_WIDTH)
                    .size_range(px(160.)..px(640.))
                    .child(self.render_files(cx)),
            )
            .child(
                resizable_panel()
                    .size_range(px(240.)..Pixels::MAX)
                    .child(content),
            )
            .into_any_element()
    }
}

impl Render for ChangesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // ほかの画面から変えたか、送った後。見せているときにだけ読み直す。
        if self.is_stale && self.load.is_none() && !self.is_sending {
            self.is_stale = false;
            self.reload_review(window, cx);
        }
        div().key_context(CONTEXT).size_full().child(
            v_flex()
                .id("pr-changes")
                // 入力欄とボタンもこの中にあるので、行を選ぶキーは、ここにフォーカスがあるときだけ受ける。
                .key_context(LIST)
                .track_focus(&self.focus_handle)
                .on_action(cx.listener(Self::select_previous))
                .on_action(cx.listener(Self::select_next))
                .on_action(cx.listener(Self::activate))
                .on_action(cx.listener(Self::refresh))
                .size_full()
                .child(self.render_toolbar(cx))
                .child(self.render_banners(cx))
                .when(self.is_review_open, |this| this.child(self.render_review(cx)))
                .child(div().flex_1().min_h_0().child(self.render_content(cx))),
        )
    }
}

fn loading() -> &'static str {
    tr!("読み込んでいます…", "Loading…", "불러오는 중…")
}

fn named(kind: &str, id: &str) -> ElementId {
    ElementId::Name(format!("{kind}:{id}").into())
}

/// 差分の行に挟む枠。
fn card(cx: &App) -> gpui_kit::Div {
    v_flex()
        .m_2()
        .p_3()
        .gap_3()
        .rounded(cx.theme().radius)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .text_color(cx.theme().foreground)
        .font_family(cx.theme().font_family.clone())
}

fn muted(text: impl Into<SharedString>, cx: &App) -> gpui_kit::Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn change_counts(additions: usize, deletions: usize, cx: &App) -> impl IntoElement + use<> {
    h_flex()
        .flex_none()
        .gap_1()
        .text_xs()
        .child(
            div()
                .text_color(cx.theme().success)
                .child(format!("+{additions}")),
        )
        .child(
            div()
                .text_color(cx.theme().danger)
                .child(format!("−{deletions}")),
        )
}

fn line_label((start, end): (usize, usize)) -> String {
    if start == end {
        tr_format!("{end} 行目", "Line {end}", "{end}번째 줄")
    } else {
        tr_format!(
            "{start}〜{end} 行目",
            "Lines {start}–{end}",
            "{start}~{end}번째 줄"
        )
    }
}

fn verdict_label(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Comment => tr!("コメントだけ", "Comment only", "댓글만"),
        Verdict::Approve => tr!("承認", "Approve", "승인"),
        Verdict::RequestChanges => tr!("変更を要求", "Request changes", "변경 요청"),
    }
}

/// GitHub の時刻を、利用者の時間帯で書く。読めなければそのまま出す。
fn time_label(time: &str) -> String {
    time.parse::<Timestamp>().map_or_else(
        |_| time.to_owned(),
        |time| {
            time.to_zoned_datetime(TimeZone::system())
                .strftime("%Y/%m/%d %H:%M")
                .to_string()
        },
    )
}

fn open_on_github(id: &'static str, url: String) -> Button {
    Button::new(id)
        .small()
        .outline()
        .label(tr!("GitHub で開く", "Open on GitHub", "GitHub에서 열기"))
        .on_click(move |_, _, cx| cx.open_url(&url))
}

/// 並びを変える文字か見えない文字があるという警告。消した行は「−」、ほかは「+」の付いた番号で示す。
fn render_hidden(lines: &[(DiffSide, usize)], cx: &App) -> impl IntoElement + use<> {
    let mut places: Vec<String> = lines
        .iter()
        .take(HIDDEN_LINES)
        .map(|(side, line)| match side {
            DiffSide::Original => format!("−{line}"),
            DiffSide::Modified => format!("+{line}"),
        })
        .collect();
    if lines.len() > HIDDEN_LINES {
        places.push("…".to_owned());
    }
    let places = places.join(", ");
    let text = tr_format!(
        "文字の並びを変える文字か、見えない文字があります。見た目と実際の中身が違うことがあります（行: {places}）",
        "This diff has characters that reorder or hide text. What you see may differ from the actual content (lines: {places})",
        "글자의 순서를 바꾸는 문자나 보이지 않는 문자가 있습니다. 보이는 것과 실제 내용이 다를 수 있습니다(줄: {places})"
    );
    div()
        .id("hidden-text")
        .role(Role::Alert)
        .test_support()
        .aria_label(text.clone())
        .flex_none()
        .w_full()
        .px_3()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .text_xs()
        .text_color(cx.theme().warning)
        .child(text)
}

/// 行のないファイルの、行の代わりに出す理由。
fn render_notice(file: &ChangedFile, url: &str, cx: &App) -> impl IntoElement + use<> {
    let text = if file.kind.is_none() {
        tr!(
            "見ている版では、このファイルは変更されていません",
            "This file is not changed in the version you are viewing",
            "보고 있는 버전에서는 이 파일이 변경되지 않았습니다"
        )
    } else if file.additions + file.deletions > 0 {
        tr!(
            "差分が大きいため、GitHub が省きました",
            "GitHub omitted this diff because it is too large",
            "차이가 커서 GitHub가 생략했습니다"
        )
    } else if file.kind == Some(ChangeKind::Renamed) {
        tr!(
            "名前だけが変わりました",
            "Only the name has changed",
            "이름만 변경되었습니다"
        )
    } else {
        tr!(
            "比べられる行はありません（バイナリか、空のファイルなど）",
            "There are no lines to compare (a binary or an empty file, for example)",
            "비교할 줄이 없습니다(바이너리이거나 빈 파일 등)"
        )
    };
    v_flex()
        .id("pr-file-notice")
        .role(Role::Status)
        .test_support()
        .aria_label(text)
        .items_start()
        .gap_2()
        .p_3()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .font_family(cx.theme().font_family.clone())
        .child(text)
        .child(open_on_github("open-file-on-github", url.to_owned()))
}

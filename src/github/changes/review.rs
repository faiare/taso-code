//! 書きかけのコメントと、その送信。
//!
//! コメントは、その場で送るか、レビューにためてまとめて送る。自動では送り直さず、届いたものだけを
//! 書きかけから外す。

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::diff::DiffLineRange;
use gpui_kit::component::input::TextareaState;
use gpui_kit::{
    App, AppContext as _, AsyncWindowContext, Context, Entity, SharedString, WeakEntity, Window,
};

use super::api::{self, NewThread, PendingReview, Verdict};
use super::{ChangesPage, ask, patch};
use crate::github::GithubEvent;
use crate::github::body::Body;
use crate::github::client::{Failure, Result};
use crate::localization::{self, tr, tr_format};
use crate::notifications::Notice;
use crate::trust::Trust;

/// 書きかけのコメント。
pub struct Draft {
    pub id: u64,
    pub target: Target,
    pub input: Entity<TextareaState>,
    /// レビューにためたコメントの本文。書いている途中なら `None`。
    pub queued: Option<Entity<Body>>,
}

impl Draft {
    pub fn text(&self, cx: &App) -> SharedString {
        self.input.read(cx).value()
    }

    pub fn is_blank(&self, cx: &App) -> bool {
        self.text(cx).trim().is_empty()
    }
}

/// コメントを付ける所。
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Lines {
        range: DiffLineRange,
        /// `range` を選んだ版。読み直して新しい版を見ていても、この版に付ける。
        commit: String,
    },
    Reply {
        thread: SharedString,
        path: SharedString,
    },
}

impl Target {
    pub fn path(&self) -> &SharedString {
        match self {
            Self::Lines { range, .. } => range.path(),
            Self::Reply { path, .. } => path,
        }
    }
}

/// まとめて送るレビュー。書きかけの ID は、届いたものを外すのに使う。
struct Submission {
    pull_request: String,
    commit: String,
    threads: Vec<(u64, NewThread)>,
    /// 返信先のスレッドと本文。
    replies: Vec<(u64, SharedString, SharedString)>,
    /// GitHub にためてあるレビューの ID。
    pending: Option<String>,
    verdict: Verdict,
    body: SharedString,
}

impl ChangesPage {
    /// 閉じると失う、送っていない文があるか。
    pub fn has_draft(&self, cx: &App) -> bool {
        self.is_sending
            || self.drafts.iter().any(|draft| !draft.is_blank(cx))
            || !self.review_body.read(cx).value().trim().is_empty()
    }

    /// いま送れるか。読んでいる間は、GitHub にためてあるレビューの有無が分からない。
    pub(super) fn can_send(&self) -> bool {
        !self.is_sending && self.load.is_none() && self.overview.is_some()
    }

    fn draft(&self, id: u64) -> Option<&Draft> {
        self.drafts.iter().find(|draft| draft.id == id)
    }

    pub(super) fn queued(&self) -> impl Iterator<Item = &Draft> {
        self.drafts.iter().filter(|draft| draft.queued.is_some())
    }

    /// `range` の行へのコメントを書き始める。
    pub(super) fn comment_on(
        &mut self,
        range: &DiffLineRange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(overview) = &self.overview else {
            return;
        };
        let commit = overview.head.clone();
        let patch = self
            .file(range.path())
            .and_then(|file| file.patch.as_ref())
            .map_or("", SharedString::as_ref);
        if !patch::is_in_one_hunk(patch, range) {
            self.notify_user(
                Notice::warning(tr!(
                    "離れた変更にまたがる範囲には、コメントを付けられません",
                    "A comment can't span separate parts of the diff",
                    "떨어져 있는 변경 사항에 걸친 범위에는 댓글을 달 수 없습니다"
                )),
                cx,
            );
            return;
        }
        let range = range.clone();
        self.compose(Target::Lines { range, commit }, window, cx);
    }

    /// `thread` への返信を書き始める。
    pub(super) fn reply_to(
        &mut self,
        thread: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(found) = self.threads.iter().find(|found| found.id == *thread) else {
            return;
        };
        let target = Target::Reply {
            thread: found.id.clone(),
            path: found.path.clone(),
        };
        self.compose(target, window, cx);
    }

    /// `target` に書いている途中のコメントがあれば、それを続ける。
    fn compose(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .drafts
            .iter()
            .find(|draft| draft.queued.is_none() && draft.target == target);
        let input = if let Some(draft) = open {
            draft.input.clone()
        } else {
            let input = cx.new(|cx| {
                let mut input = TextareaState::new(window, cx);
                localization::set_placeholder(&mut input, comment_label, window, cx);
                input
            });
            self.drafts.push(Draft {
                id: self.next_draft,
                target,
                input: input.clone(),
                queued: None,
            });
            self.next_draft += 1;
            self.rebuild(window, cx);
            input
        };
        input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// 書いたコメントを、レビューと一緒に送るものにする。
    pub(super) fn queue(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft(id) else {
            return;
        };
        if draft.is_blank(cx) {
            draft.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        let body = self.new_body(&draft.text(cx), cx);
        if let Some(draft) = self.drafts.iter_mut().find(|draft| draft.id == id) {
            draft.queued = Some(body);
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// ためたコメントを、書き直す。
    pub(super) fn edit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.iter_mut().find(|draft| draft.id == id) {
            draft.queued = None;
            draft.input.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
        }
    }

    /// 書きかけを捨てる。文があれば確かめる。
    pub(super) fn discard(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft(id) else {
            return;
        };
        if draft.is_blank(cx) {
            self.remove_drafts(&[id], window, cx);
            return;
        }
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(tr!(
                    "書いたコメントを捨てますか？",
                    "Discard this comment?",
                    "작성한 댓글을 삭제하시겠습니까?"
                ))
                .description(tr!(
                    "まだ送っていません。捨てると元に戻せません。",
                    "It has not been sent, and it can't be restored.",
                    "아직 보내지 않았습니다. 삭제하면 되돌릴 수 없습니다."
                ))
                .confirm()
                .ok_text(tr!("捨てる", "Discard", "삭제"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr!("キャンセル", "Cancel", "취소"))
                .on_ok(move |_, window, cx| {
                    this.update(cx, |this, cx| this.remove_drafts(&[id], window, cx))
                        .ok();
                    true
                })
        });
    }

    fn remove_drafts(&mut self, ids: &[u64], window: &mut Window, cx: &mut Context<Self>) {
        // 消える欄に、フォーカスを残さない。
        if self.focus_handle.contains_focused(window, cx) {
            self.focus_handle.focus(window, cx);
        }
        self.drafts.retain(|draft| !ids.contains(&draft.id));
        self.rebuild(window, cx);
    }

    /// 書いたコメントを、レビューにためずに送る。
    pub(super) fn send_now(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(draft), Some(overview)) = (self.draft(id), &self.overview) else {
            return;
        };
        // ためてあるレビューがあると、その場では送れない（GitHub が断るか、そちらにたまる）。
        if !self.can_send() || self.pending.is_some() {
            return;
        }
        if draft.is_blank(cx) {
            draft.input.update(cx, |input, cx| input.focus(window, cx));
            return;
        }
        let body = draft.text(cx);
        let request = match &draft.target {
            Target::Lines { range, commit } => {
                let thread = NewThread {
                    range: range.clone(),
                    body: body.to_string(),
                };
                let review = Some((Verdict::Comment, ""));
                api::add_review(&overview.id, commit, &[thread], review)
            }
            Target::Reply { thread, .. } => api::add_reply(thread, &body, None),
        };
        let trust = self.github.read(cx).trust().clone();
        self.send(window, cx, async move |this, cx| {
            let answer = ask(request, &trust, cx).await?;
            delivered(&this, &[id], cx);
            Ok(if api::is_reply_pending(&answer) {
                Notice::info(tr!(
                    "コメントは、GitHub にためてあるレビューに入りました。レビューを送ると、相手に見えます",
                    "The comment was added to your pending review on GitHub. Others will see it when you submit the review",
                    "댓글이 GitHub에 대기 중인 리뷰에 추가되었습니다. 리뷰를 제출하면 다른 사람이 볼 수 있습니다"
                ))
            } else {
                Notice::success(tr!(
                    "コメントを送りました",
                    "Comment sent",
                    "댓글을 보냈습니다"
                ))
            })
        });
    }

    /// レビューを送れない理由。送れるなら `None`。
    fn review_problem(&self, cx: &App) -> Option<&'static str> {
        let is_blank = self.review_body.read(cx).value().trim().is_empty();
        let mut commits = self.queued().filter_map(|draft| match &draft.target {
            Target::Lines { commit, .. } => Some(commit),
            Target::Reply { .. } => None,
        });
        let first = commits.next();
        if commits.any(|commit| Some(commit) != first) {
            return Some(tr!(
                "違う版の行へのコメントは、1 つのレビューにまとめられません。どちらかをその場で送るか、削除してください",
                "Comments on lines of different versions can't go in one review. Send some of them now, or delete them",
                "서로 다른 버전의 줄에 단 댓글은 하나의 리뷰로 묶을 수 없습니다. 일부를 바로 보내거나 삭제하십시오"
            ));
        }
        match self.verdict {
            Verdict::Approve => None,
            Verdict::RequestChanges => is_blank.then(|| {
                tr!(
                    "変更を要求する理由を書いてください",
                    "Describe the changes you are requesting",
                    "변경을 요청하는 이유를 입력하십시오"
                )
            }),
            Verdict::Comment => {
                let has_comments = first.is_some()
                    || self.queued().next().is_some()
                    || self
                        .pending
                        .as_ref()
                        .is_some_and(|review| review.comments > 0);
                (is_blank && !has_comments).then(|| {
                    tr!(
                        "本文を書くか、コメントをレビューにためてください",
                        "Write a summary, or add comments to the review",
                        "내용을 입력하거나 댓글을 리뷰에 추가하십시오"
                    )
                })
            }
        }
    }

    /// レビューの付く版。ためた行コメントがあれば、その行を選んだ版。
    pub(super) fn review_commit(&self) -> Option<&str> {
        self.queued()
            .find_map(|draft| match &draft.target {
                Target::Lines { commit, .. } => Some(commit.as_str()),
                Target::Reply { .. } => None,
            })
            .or_else(|| Some(self.overview.as_ref()?.head.as_str()))
    }

    /// ためたコメントと本文を、1 つのレビューとして送る。
    pub(super) fn submit_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send() {
            return;
        }
        // できないときも押せるようにし、押したら理由を知らせる。
        if let Some(problem) = self.review_problem(cx) {
            self.notify_user(Notice::warning(problem), cx);
            return;
        }
        let (Some(overview), Some(commit)) = (&self.overview, self.review_commit()) else {
            return;
        };
        let mut submission = Submission {
            pull_request: overview.id.clone(),
            commit: commit.to_owned(),
            threads: Vec::new(),
            replies: Vec::new(),
            pending: self.pending.as_ref().map(|review| review.id.clone()),
            verdict: self.verdict,
            body: self.review_body.read(cx).value(),
        };
        for draft in self.queued() {
            let body = draft.text(cx);
            match &draft.target {
                Target::Lines { range, .. } => {
                    let thread = NewThread {
                        range: range.clone(),
                        body: body.to_string(),
                    };
                    submission.threads.push((draft.id, thread));
                }
                Target::Reply { thread, .. } => {
                    submission.replies.push((draft.id, thread.clone(), body));
                }
            }
        }
        let trust = self.github.read(cx).trust().clone();
        self.send(window, cx, async move |this, cx| {
            let mut has_arrived = false;
            match submit(&this, submission, &trust, &mut has_arrived, cx).await {
                Err(Failure::Revoked) if has_arrived => return Ok(interrupted()),
                result => result?,
            }
            this.update_in(cx, |this, window, cx| {
                this.pending = None;
                this.verdict = Verdict::Comment;
                this.is_review_open = false;
                this.review_body
                    .update(cx, |body, cx| body.set_value("", window, cx));
            })
            .ok();
            Ok(Notice::success(tr!(
                "レビューを送りました",
                "Review submitted",
                "리뷰를 제출했습니다"
            )))
        });
    }

    /// `work` で送り、結果を知らせて読み直させる。終わるまで、ほかのものは送らせない。
    ///
    /// タブを閉じても、続きの送信と知らせは行う。
    fn send(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl AsyncFnOnce(WeakEntity<Self>, &mut AsyncWindowContext) -> Result<Notice> + 'static,
    ) {
        self.is_sending = true;
        cx.notify();
        let (id, github) = (self.id.clone(), self.github.clone());
        cx.spawn_in(window, async move |this, cx| {
            let notice = match work(this.clone(), cx).await {
                Ok(notice) => notice,
                Err(failure) => failed(&failure),
            };
            this.update_in(cx, |this, window, cx| {
                this.is_sending = false;
                // 送っている間は入力できないので、フォーカスは外れていることがある。
                if this.focus_handle.contains_focused(window, cx) {
                    this.focus_handle.focus(window, cx);
                }
                cx.notify();
            })
            .ok();
            github.update(cx, |_, cx| {
                cx.emit(GithubEvent::Notice(notice));
                // 失敗しても、途中までは届いていることがある。
                cx.emit(GithubEvent::Changed(id));
            });
        })
        .detach();
    }

    fn notify_user(&self, notice: Notice, cx: &mut Context<Self>) {
        self.github
            .update(cx, |_, cx| cx.emit(GithubEvent::Notice(notice)));
    }
}

/// 届いた書きかけを外す。
fn delivered(this: &WeakEntity<ChangesPage>, ids: &[u64], cx: &mut AsyncWindowContext) {
    this.update_in(cx, |this, window, cx| this.remove_drafts(ids, window, cx))
        .ok();
}

/// レビューを送る。
///
/// 返信がなく、GitHub にためてあるレビューもなければ、1 回で送る。ほかは、GitHub のレビューに 1 つずつ
/// 足してから送る。途中で失敗したら、足したものは GitHub にたまったまま残り、次はその続きから送れる。
/// 1 つでも届いたら、`has_arrived` を立てる。
async fn submit(
    this: &WeakEntity<ChangesPage>,
    submission: Submission,
    trust: &Trust,
    has_arrived: &mut bool,
    cx: &mut AsyncWindowContext,
) -> Result<()> {
    let Submission {
        pull_request,
        commit,
        threads,
        replies,
        pending,
        verdict,
        body,
    } = submission;
    let (ids, new): (Vec<u64>, Vec<NewThread>) = threads.into_iter().unzip();
    let review = match pending {
        None if replies.is_empty() => {
            let review = Some((verdict, body.as_ref()));
            ask(
                api::add_review(&pull_request, &commit, &new, review),
                trust,
                cx,
            )
            .await?;
            delivered(this, &ids, cx);
            return Ok(());
        }
        None => {
            let answer = ask(
                api::add_review(&pull_request, &commit, &new, None),
                trust,
                cx,
            )
            .await?;
            *has_arrived = true;
            delivered(this, &ids, cx);
            let id = api::read_review_id(&answer)?;
            let review = PendingReview {
                id: id.clone(),
                comments: ids.len(),
            };
            this.update(cx, |this, _| this.pending = Some(review)).ok();
            id
        }
        Some(review) => {
            for (id, thread) in ids.into_iter().zip(&new) {
                ask(api::add_thread(&review, thread), trust, cx).await?;
                *has_arrived = true;
                delivered(this, &[id], cx);
            }
            review
        }
    };
    for (id, thread, body) in replies {
        ask(api::add_reply(&thread, &body, Some(&review)), trust, cx).await?;
        *has_arrived = true;
        delivered(this, &[id], cx);
    }
    ask(api::submit_review(&review, verdict, &body), trust, cx).await?;
    Ok(())
}

/// レビューの途中で、信頼が取り消された。
fn interrupted() -> Notice {
    Notice::warning(tr!(
        "プロジェクトの信頼を取り消したので、残りは送っていません。届いた分は、あなただけに見える未送信のレビューとして GitHub に残っています",
        "The rest was not sent, because this project is no longer trusted. What arrived is kept on GitHub as a pending review that only you can see",
        "프로젝트의 신뢰를 취소했으므로 나머지는 보내지 않았습니다. 도착한 내용은 본인에게만 보이는 대기 중인 리뷰로 GitHub에 남아 있습니다"
    ))
    .title(tr!(
        "レビューの送信を途中でやめました",
        "Stopped submitting the review",
        "리뷰 제출을 중단했습니다"
    ))
}

fn failed(failure: &Failure) -> Notice {
    let reason = failure.text();
    let message = match failure {
        // タブも閉じたので、書いた文は残っていない。
        Failure::Revoked => reason,
        // 通信が切れたときなどは、届いていることもある。
        Failure::Other(_) => tr_format!(
            "{reason}\n書いた文は残してあります。もう一度送る前に、届いていないかを GitHub で確かめてください",
            "{reason}\nYour text was kept. Before sending it again, check on GitHub that it did not arrive",
            "{reason}\n작성한 글은 남아 있습니다. 다시 보내기 전에 이미 전송되었는지 GitHub에서 확인하십시오"
        ),
        _ => tr_format!(
            "{reason}\n書いた文は残してあります",
            "{reason}\nYour text was kept",
            "{reason}\n작성한 글은 남아 있습니다"
        ),
    };
    Notice::error(message).title(tr!(
        "GitHub に送れませんでした",
        "Couldn't send to GitHub",
        "GitHub에 보낼 수 없습니다"
    ))
}

pub fn comment_label() -> &'static str {
    tr!(
        "コメント（Markdown）",
        "Comment (Markdown)",
        "댓글(Markdown)"
    )
}

pub fn review_body_label() -> &'static str {
    tr!(
        "レビュー全体へのコメント（Markdown）",
        "Review summary (Markdown)",
        "리뷰 전체에 대한 댓글(Markdown)"
    )
}

//! 対話的なリベースで、コミットの並べ替え・まとめ方・メッセージ・削除を決めるダイアログ。
//!
//! 左の一覧で選んだコミットを直すと、右下に、リベースした後のコミットの並びが出る。どちらも
//! Git のログと同じ、新しい順。「リベース」を押すまでは何も変えない。

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, Window, actions, div, prelude::FluentBuilder as _, px, uniform_list,
};

use crate::git::rebase_plan::{RebaseDraft, RebasePlan, RebaseProblem, RebaseStep, ResultCommit};
use crate::git::{RebaseRange, short_rev};
use crate::git_log::{SelectNext, SelectPrevious};
use crate::localization::{plural, tr, tr_format};

actions!(
    rebase_dialog,
    [
        /// 選んでいるコミットを、1 つ上（新しい方）へ動かす。
        MoveUp,
        /// 選んでいるコミットを、1 つ下（古い方）へ動かす。
        MoveDown
    ]
);

/// 書き換えるコミットの一覧の文脈。
pub const LIST: &str = "RebaseCommits";

const ROW_HEIGHT: f32 = 26.;

type Run = Rc<dyn Fn(RebasePlan, &mut Window, &mut App)>;

struct RebaseForm {
    draft: RebaseDraft,
    /// 選んでいるコミットの、`draft` での位置（古い順）。
    selected: usize,
    message: Entity<TextareaState>,
    /// 実行しようとして分かった、できない理由。直すまで出す。
    problem: Option<RebaseProblem>,
    run: Run,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
    _message_changes: Subscription,
}

fn step_label(step: RebaseStep) -> &'static str {
    match step {
        RebaseStep::Keep => tr!("残す", "Keep", "유지"),
        RebaseStep::Squash => tr!("まとめる", "Squash", "합치기"),
        RebaseStep::Fixup => tr!("まとめて文は捨てる", "Fixup", "합치고 메시지 버리기"),
        RebaseStep::Drop => tr!("削除", "Drop", "삭제"),
    }
}

fn step_description(step: RebaseStep) -> &'static str {
    match step {
        RebaseStep::Keep => tr!(
            "1 つのコミットとして残します",
            "Keep as its own commit",
            "별도의 커밋으로 유지합니다"
        ),
        RebaseStep::Squash => tr!(
            "下のコミットにまとめ、メッセージもつなげます（squash）",
            "Combine with the commit below and join the messages (squash)",
            "아래 커밋과 합치고 메시지도 이어 붙입니다(squash)"
        ),
        RebaseStep::Fixup => tr!(
            "下のコミットにまとめ、このメッセージは捨てます（fixup）",
            "Combine with the commit below and discard this message (fixup)",
            "아래 커밋과 합치고 이 메시지는 버립니다(fixup)"
        ),
        RebaseStep::Drop => tr!(
            "このコミットの変更を取り除きます（drop）",
            "Remove this commit's changes (drop)",
            "이 커밋의 변경 사항을 제거합니다(drop)"
        ),
    }
}

/// メッセージの 1 行目。
fn subject(message: &str) -> SharedString {
    match message.trim().lines().next() {
        Some(line) => line.to_owned().into(),
        None => tr!("（メッセージなし）", "(No message)", "(메시지 없음)").into(),
    }
}

/// 結果のコミットに添える、元からの変わり方。
fn outcome(result: &ResultCommit) -> String {
    let count = result.sources.len();
    if result.is_unchanged {
        tr!("そのまま", "Unchanged", "그대로").to_owned()
    } else if count > 1 {
        tr_format!(
            "{count} 件をまとめる",
            "Combines {count} commits",
            "{count}개를 합침"
        )
    } else {
        tr!("作り直す", "Rewritten", "다시 작성").to_owned()
    }
}

/// `count` 件のプッシュ済みのコミットを書き換えることの知らせ。
fn published_warning(count: usize) -> String {
    let commits = plural(count, "commit", "commits");
    tr_format!(
        "プッシュ済みのコミットを {count} 件書き換えます。リモートのブランチと食い違い、通常のプッシュでは\
         送れなくなります。同じブランチを使うほかの人の作業にも影響します。",
        "This rewrites {count} {commits} already pushed. The branch will diverge from the remote, a \
         normal push will be rejected, and others using the branch will be affected.",
        "이미 푸시한 커밋 {count}개를 다시 씁니다. 원격 브랜치와 달라져 일반 푸시로는 보낼 수 없으며, 같은 \
         브랜치를 사용하는 다른 사람의 작업에도 영향을 줍니다."
    )
}

impl RebaseForm {
    fn new(range: RebaseRange, run: Run, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = RebaseDraft::new(range);
        let text = draft.items()[0].message.clone();
        let message = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
        let changes = cx.subscribe(&message, |this, message, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = message.read(cx).value().to_string();
                this.draft.set_message(this.selected, text);
                this.problem = None;
                cx.notify();
            }
        });
        Self {
            draft,
            // 選んで開いた、いちばん古いコミット。
            selected: 0,
            message,
            problem: None,
            run,
            focus_handle: cx.focus_handle(),
            scroll_handle: UniformListScrollHandle::default(),
            _message_changes: changes,
        }
    }

    /// 古い順の位置 `ix` の、一覧での行。逆も同じ式になる。
    fn row(&self, ix: usize) -> usize {
        self.draft.items().len() - 1 - ix
    }

    fn select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected != ix {
            self.selected = ix;
            let text = self.draft.items()[ix].message.clone();
            self.message
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.scroll_handle
            .scroll_to_item(self.row(ix), ScrollStrategy::Nearest);
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.draft.items().len() - 1;
        self.select((self.selected + 1).min(last), window, cx);
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected.saturating_sub(1), window, cx);
    }

    fn shift(&mut self, newer: bool, cx: &mut Context<Self>) {
        if let Some(to) = self.draft.shift(self.selected, newer) {
            // 選んでいるコミットは同じなので、メッセージの欄は替えない。
            self.selected = to;
            self.problem = None;
            self.scroll_handle
                .scroll_to_item(self.row(to), ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn set_step(&mut self, step: RebaseStep, cx: &mut Context<Self>) {
        self.draft.set_step(self.selected, step);
        self.problem = None;
        cx.notify();
    }

    /// 実行する。始めたら `true`（ダイアログを閉じる）。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.draft.plan() {
            Ok(plan) => {
                (self.run.clone())(plan, window, cx);
                true
            }
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                false
            }
        }
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let current = self.draft.items()[self.selected].step;
        let steps = [
            ("rebase-keep", RebaseStep::Keep),
            ("rebase-squash", RebaseStep::Squash),
            ("rebase-fixup", RebaseStep::Fixup),
            ("rebase-drop", RebaseStep::Drop),
        ];
        h_flex()
            .gap_1()
            .child(
                Button::new("rebase-move-up")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowUp)
                    .tooltip(tr!("上へ移動", "Move up", "위로 이동"))
                    .disabled(self.selected + 1 == self.draft.items().len())
                    .on_click(cx.listener(|this, _, _, cx| this.shift(true, cx))),
            )
            .child(
                Button::new("rebase-move-down")
                    .ghost()
                    .small()
                    .icon(IconName::ArrowDown)
                    .tooltip(tr!("下へ移動", "Move down", "아래로 이동"))
                    .disabled(self.selected == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.shift(false, cx))),
            )
            .child(
                ButtonGroup::new("rebase-steps")
                    .outline()
                    .small()
                    .children(steps.map(|(id, step)| {
                        Button::new(id)
                            .label(step_label(step))
                            .tooltip(step_description(step))
                            .selected(step == current)
                            .on_click(cx.listener(move |this, _, _, cx| this.set_step(step, cx)))
                    })),
            )
    }

    fn render_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let item = &self.draft.items()[ix];
        let original = self.draft.commit(ix);
        let is_selected = ix == self.selected;
        let is_melded = matches!(item.step, RebaseStep::Squash | RebaseStep::Fixup);
        let is_dropped = item.step == RebaseStep::Drop;
        let tag = match item.step {
            RebaseStep::Keep if self.draft.is_message_edited(ix) => {
                Some(tr!("文を変更", "Reworded", "메시지 변경"))
            }
            RebaseStep::Keep => None,
            step => Some(step_label(step)),
        };
        let published = original
            .is_published
            .then(|| tr!("プッシュ済み", "Pushed", "푸시됨"));
        let subject = subject(&item.message);
        let label = std::iter::once(subject.as_ref())
            .chain(tag)
            .chain(published)
            .collect::<Vec<_>>()
            .join(", ");
        h_flex()
            .id(ElementId::Name(
                format!("rebase:{}", original.commit.oid()).into(),
            ))
            .role(Role::ListItem)
            .test_support()
            .aria_label(label)
            .aria_selected(is_selected)
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_2()
            .gap_2()
            .when(is_selected, |row| row.bg(theme.list_active))
            // まとめる先（下の行）に付いて見えるようにする。
            .when(is_melded, gpui_kit::Styled::pl_6)
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(short_rev(original.commit.oid()).to_owned()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(is_dropped, |text| {
                        text.line_through().text_color(theme.muted_foreground)
                    })
                    .child(subject),
            )
            .children(tag.map(|tag| div().flex_none().text_xs().child(tag)))
            .children(published.map(|published| {
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(published)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_handle.focus(window, cx);
                this.select(ix, window, cx);
            }))
            .into_any_element()
    }

    fn render_commits(&self, cx: &Context<Self>) -> impl IntoElement {
        let count = self.draft.items().len();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_2()
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .id("rebase-commits")
                    .role(Role::List)
                    .aria_label(tr!(
                        "書き換えるコミット（新しい順）",
                        "Commits to rewrite, newest first",
                        "다시 쓸 커밋(최신순)"
                    ))
                    .key_context(LIST)
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(Self::select_previous))
                    .on_action(cx.listener(Self::select_next))
                    .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.shift(true, cx)))
                    .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.shift(false, cx)))
                    .flex_1()
                    .min_h_0()
                    .text_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(
                        uniform_list(
                            "rebase-rows",
                            count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .map(|row| this.render_row(this.row(row), cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll_handle)
                        .size_full(),
                    ),
            )
    }

    fn render_message(&self, cx: &Context<Self>) -> impl IntoElement {
        let label = tr!("メッセージ", "Message", "메시지");
        let unused = match self.draft.items()[self.selected].step {
            RebaseStep::Keep | RebaseStep::Squash => None,
            RebaseStep::Fixup | RebaseStep::Drop => Some(tr!(
                "このメッセージは使われません。",
                "This message won't be used.",
                "이 메시지는 사용되지 않습니다."
            )),
        };
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(label)
                    .children(unused.map(|unused| {
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(unused)
                    })),
            )
            .child(
                Textarea::new(&self.message)
                    .h(px(150.))
                    .aria_label(label)
                    .readonly(unused.is_some()),
            )
    }

    fn render_results(results: Vec<ResultCommit>, cx: &Context<Self>) -> impl IntoElement {
        let count = results.len();
        let muted = cx.theme().muted_foreground;
        let results = Rc::new(results);
        v_flex()
            .flex_1()
            .min_h_0()
            .gap_1()
            .child(div().text_sm().child(tr_format!(
                "結果のコミット（{count} 件）",
                "Result ({count})",
                "결과 커밋({count}개)"
            )))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .text_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .child(
                        uniform_list("rebase-results", count, move |range, _, _| {
                            range
                                .map(|row| {
                                    let result = &results[results.len() - 1 - row];
                                    let subject = subject(&result.message);
                                    let outcome = outcome(result);
                                    h_flex()
                                        .id(ElementId::NamedInteger(
                                            "rebase-result".into(),
                                            row as u64,
                                        ))
                                        .role(Role::ListItem)
                                        .test_support()
                                        .aria_label(format!("{subject}, {outcome}"))
                                        .h(px(ROW_HEIGHT))
                                        .w_full()
                                        .px_2()
                                        .gap_2()
                                        .child(div().flex_1().min_w_0().truncate().child(subject))
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(outcome),
                                        )
                                })
                                .collect::<Vec<_>>()
                        })
                        .size_full(),
                    ),
            )
    }
}

impl Render for RebaseForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = self.draft.results();
        let published = self.draft.rewritten_published();
        let theme = cx.theme();
        let notes = [
            (published > 0).then(|| {
                (
                    "rebase-published",
                    published_warning(published),
                    theme.warning,
                )
            }),
            self.problem
                .map(|problem| ("rebase-problem", problem.text().to_owned(), theme.danger)),
        ];
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .h(px(400.))
                    .child(self.render_commits(cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .gap_3()
                            .child(self.render_message(cx))
                            .child(Self::render_results(results, cx)),
                    ),
            )
            .children(notes.into_iter().flatten().map(|(id, text, color)| {
                div()
                    .id(id)
                    .role(Role::Status)
                    .test_support()
                    .aria_label(text.clone())
                    .text_sm()
                    .text_color(color)
                    .child(text)
            }))
    }
}

/// `range` のコミットをどう書き換えるかを決めるダイアログを開く。決めたら `run` に渡す。
pub fn open(
    range: RebaseRange,
    run: impl Fn(RebasePlan, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| RebaseForm::new(range, Rc::new(run), window, cx));
    let focus_handle = form.read(cx).focus_handle.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let submitted = form.clone();
        let cancel = Button::new("cancel").label(tr!("キャンセル", "Cancel", "취소"));
        let run = Button::new("ok")
            .primary()
            .label(tr!("リベース", "Rebase", "리베이스"));
        dialog
            .title(tr!(
                "対話的なリベース",
                "Interactive rebase",
                "대화형 리베이스"
            ))
            .w(px(920.))
            // 決めかけを、外側のクリックで失わせない。
            .overlay_closable(false)
            .child(form.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(cancel))
                    .child(DialogAction::new().child(run)),
            )
            .on_ok(move |_, window, cx| submitted.update(cx, |form, cx| form.submit(window, cx)))
    });
    // 開く前にフォーカスを移すと、閉じたときに戻る先がこの一覧になってしまう。
    focus_handle.focus(window, cx);
}

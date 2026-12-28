//! 一覧の 1 件の見た目。

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, Hsla, IntoElement, ParentElement as _, Pixels, SharedString, Styled as _, div,
    prelude::FluentBuilder as _, px,
};

use super::response::{Checks, Item, ItemState, Review};
use crate::github::ItemKind;
use crate::github::visible::visible;
use crate::localization::{plural, tr, tr_format};

/// 題と、番号などの行。
const HEIGHT: f32 = 44.;
/// ラベルと担当の行。
const TAGS_HEIGHT: f32 = 22.;

fn has_tags(item: &Item) -> bool {
    !item.labels.is_empty() || !item.assignees.is_empty()
}

/// 一覧での高さ。ラベルも担当もなければ、その行を省く。
pub fn height(item: &Item) -> Pixels {
    px(if has_tags(item) {
        HEIGHT + TAGS_HEIGHT
    } else {
        HEIGHT
    })
}

/// 行の中身。狭いときは、題・作成者・ラベルを切り詰め、状態と数は残す。
pub fn content(item: &Item, kind: ItemKind, cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let (icon, color, _) = state(item.state, kind, cx);
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap_2()
        .child(
            Icon::new(icon)
                .small()
                .flex_none()
                .mt(px(3.))
                .text_color(color),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().w_full().truncate().child(visible(item.title.clone())))
                .child(facts(item, cx))
                .when(has_tags(item), |this| this.child(tags(item, muted))),
        )
}

/// 番号・作成者・日時と、右端に寄せたレビュー・CI・コメントの数。
fn facts(item: &Item, cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let number = item.number;
    let mark = |(icon, color, _): (IconName, Hsla, &'static str)| {
        Icon::new(icon).xsmall().flex_none().text_color(color)
    };
    h_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .text_xs()
        .text_color(muted)
        .child(div().flex_none().child(format!("#{number}")))
        .child(
            div()
                .min_w_0()
                .truncate()
                .children(item.author.as_ref().map(|author| author.login.clone())),
        )
        .child(div().flex_none().child(item.updated.clone()))
        .child(div().flex_1())
        .children(item.review.and_then(|it| review(it, cx)).map(mark))
        .children(item.checks.map(|it| mark(checks(it, cx))))
        .when(item.comments > 0, |this| {
            this.child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .child(Icon::new(IconName::MessageSquare).xsmall())
                    .child(item.comments.to_string()),
            )
        })
}

/// ラベルと担当。
fn tags(item: &Item, muted: Hsla) -> impl IntoElement {
    h_flex()
        .w_full()
        .min_w_0()
        .h(px(TAGS_HEIGHT))
        .gap_1p5()
        .overflow_hidden()
        .child(
            h_flex()
                .min_w_0()
                .overflow_hidden()
                .gap_1()
                .children(item.labels.iter().map(crate::github::label::Label::chip)),
        )
        .when(!item.assignees.is_empty(), |this| {
            this.child(div().flex_1()).child(
                h_flex()
                    .flex_none()
                    // 担当が多くても、ラベルの場所を残す。
                    .max_w(px(110.))
                    .gap_0p5()
                    .text_xs()
                    .text_color(muted)
                    .child(Icon::new(IconName::User).xsmall().flex_none())
                    .child(div().min_w_0().truncate().child(item.assignees.join(", "))),
            )
        })
}

/// 状態のアイコン・色・名前。
fn state(state: ItemState, kind: ItemKind, cx: &App) -> (IconName, Hsla, &'static str) {
    let theme = cx.theme();
    match (state, kind) {
        (ItemState::Open, ItemKind::Issue) => (
            IconName::CircleDot,
            theme.success,
            tr!("未解決", "Open", "열림"),
        ),
        (ItemState::Open, ItemKind::PullRequest) => (
            IconName::GitPullRequest,
            theme.success,
            tr!("未解決", "Open", "열림"),
        ),
        (ItemState::Draft, _) => (
            IconName::GitPullRequestDraft,
            theme.muted_foreground,
            tr!("下書き", "Draft", "초안"),
        ),
        (ItemState::Merged, _) => (
            IconName::GitMerge,
            theme.info,
            tr!("マージ済み", "Merged", "병합됨"),
        ),
        (ItemState::Closed, ItemKind::Issue) => (
            IconName::CircleCheck,
            theme.info,
            tr!("解決済み", "Closed", "닫힘"),
        ),
        (ItemState::Closed, ItemKind::PullRequest) => (
            IconName::GitPullRequestClosed,
            theme.danger,
            tr!(
                "マージせずにクローズ",
                "Closed without merging",
                "병합하지 않고 닫힘"
            ),
        ),
        (ItemState::NotPlanned, _) => (
            IconName::Ban,
            theme.muted_foreground,
            tr!("対応しない", "Not planned", "계획 없음"),
        ),
    }
}

fn review(review: Review, cx: &App) -> Option<(IconName, Hsla, &'static str)> {
    let theme = cx.theme();
    match review {
        Review::Required => Some((
            IconName::Eye,
            theme.muted_foreground,
            tr!("レビューが必要", "Review required", "리뷰 필요"),
        )),
        Review::Approved => Some((
            IconName::ThumbsUp,
            theme.success,
            tr!("承認済み", "Approved", "승인됨"),
        )),
        Review::ChangesRequested => Some((
            IconName::ThumbsDown,
            theme.danger,
            tr!("変更の依頼あり", "Changes requested", "변경 요청됨"),
        )),
        Review::Unknown => None,
    }
}

fn checks(checks: Checks, cx: &App) -> (IconName, Hsla, &'static str) {
    let theme = cx.theme();
    match checks {
        Checks::Running => (
            IconName::Loader,
            theme.warning,
            tr!("CI を実行中", "Checks running", "CI 실행 중"),
        ),
        Checks::Passed => (
            IconName::CircleCheck,
            theme.success,
            tr!("CI は成功", "Checks passed", "CI 성공"),
        ),
        Checks::Failed => (
            IconName::CircleX,
            theme.danger,
            tr!("CI は失敗", "Checks failed", "CI 실패"),
        ),
    }
}

/// アイコンや切り詰めた所も含めた、行の説明。読み上げと、ポインタを置いたときに出す。
pub fn description(item: &Item, kind: ItemKind, cx: &App) -> SharedString {
    let number = item.number;
    let title = &item.title;
    let mut lines = vec![format!("#{number} {title}")];
    let mut status = vec![state(item.state, kind, cx).2];
    status.extend(item.review.and_then(|it| review(it, cx)).map(|it| it.2));
    status.extend(item.checks.map(|it| checks(it, cx).2));
    lines.push(status.join(" · "));
    if let Some(author) = &item.author {
        let login = &author.login;
        lines.push(tr_format!(
            "作成者: {login}",
            "Author: {login}",
            "작성자: {login}"
        ));
    }
    if !item.assignees.is_empty() {
        let names = item.assignees.join(", ");
        lines.push(tr_format!(
            "担当: {names}",
            "Assignees: {names}",
            "담당자: {names}"
        ));
    }
    if !item.labels.is_empty() {
        let names: Vec<&str> = item.labels.iter().map(|label| &*label.name).collect();
        let names = names.join(", ");
        lines.push(tr_format!(
            "ラベル: {names}",
            "Labels: {names}",
            "레이블: {names}"
        ));
    }
    if item.comments > 0 {
        let count = item.comments;
        let comments = plural(
            usize::try_from(count).unwrap_or(usize::MAX),
            "comment",
            "comments",
        );
        lines.push(tr_format!(
            "コメント {count} 件",
            "{count} {comments}",
            "댓글 {count}개"
        ));
    }
    visible(lines.join("\n"))
}

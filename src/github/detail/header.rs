//! 詳細の上に出す、題・状態・ラベルや担当など。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, px,
};

use super::data::{CheckState, Checks, Item, Mergeable, Pull, ReviewState, State, StateReason};
use crate::github::ItemId;
use crate::github::fields::{Field, FieldPicker};
use crate::github::visible::visible;
use crate::localization::{plural, tr, tr_format};

/// 並べる失敗した検査の上限。残りは検査のページで見る。
const FAILED_CHECKS: usize = 20;

pub fn render(
    id: &ItemId,
    item: &Item,
    pickers: &[(Field, Entity<FieldPicker>)],
    cx: &App,
) -> AnyElement {
    let number = id.number;
    let title = format!("{} #{number}", visible(item.title.clone()));
    let (state, color) = state(item, cx);
    let mut rows = Vec::new();
    if let Some(milestone) = &item.milestone {
        rows.push(row(
            "milestone",
            tr!("マイルストーン", "Milestone", "마일스톤"),
            vec![text(milestone.title.clone())],
            cx,
        ));
    }
    if let Some(pull) = &item.pull {
        rows.extend(pull_rows(id, item, pull, cx));
    }
    v_flex()
        .w_full()
        .gap_2()
        .child(
            div()
                .id("detail-title")
                .role(Role::Heading)
                .test_support()
                .aria_label(title.clone())
                .w_full()
                .text_lg()
                .font_semibold()
                .child(title),
        )
        .child(
            h_flex().child(
                div()
                    .id("detail-state")
                    .role(Role::Label)
                    .test_support()
                    .aria_label(state)
                    .px_2()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(color)
                    .text_color(color)
                    .text_xs()
                    .child(state),
            ),
        )
        .children(pickers.iter().map(|(_, picker)| picker.clone()))
        .children(item.has_hidden_reviewers.then(|| {
            div()
                .id("hidden-reviewers")
                .test_support()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "見えないレビュー担当者がいます。ここで変えると外してしまうので、GitHub で変えてください。",
                    "Some reviewers are hidden from you. Changing reviewers here would remove them, so change them on GitHub.",
                    "볼 수 없는 리뷰어가 있습니다. 여기에서 변경하면 제외되므로 GitHub에서 변경하십시오."
                ))
        }))
        .children(rows)
        .into_any_element()
}

fn pull_rows(id: &ItemId, item: &Item, pull: &Pull, cx: &App) -> Vec<AnyElement> {
    let is_open = item.state == State::Open;
    let requested = item.chosen(Field::Reviewers);
    let reviews = pull.reviews(requested).into_iter().map(|(name, state)| {
        let (result, color) = review_state(state, cx);
        h_flex()
            .gap_1()
            .child(visible(name))
            .child(div().text_xs().text_color(color).child(result))
            .into_any_element()
    });
    let (head, base) = pull.branches();
    let files = pull.changed_files;
    let noun = plural(
        usize::try_from(files).unwrap_or(usize::MAX),
        "file",
        "files",
    );
    let mut rows = vec![
        row(
            "reviews",
            tr!("レビュー", "Reviews", "리뷰"),
            reviews.collect(),
            cx,
        ),
        row(
            "branches",
            tr!("ブランチ", "Branch", "브랜치"),
            vec![text(format!("{head} → {base}"))],
            cx,
        ),
        row(
            "changes",
            tr!("変更", "Changes", "변경 사항"),
            vec![
                text(tr_format!(
                    "{files} ファイル",
                    "{files} {noun}",
                    "파일 {files}개"
                )),
                colored(format!("+{}", pull.additions), cx.theme().success),
                colored(format!("−{}", pull.deletions), cx.theme().danger),
            ],
            cx,
        ),
        row(
            "checks",
            tr!("CI", "Checks", "CI"),
            pull.checks()
                .map_or_else(Vec::new, |checks| self::checks(id, checks, cx)),
            cx,
        ),
    ];
    if is_open {
        let (merge, color) = match pull.mergeable {
            Mergeable::Clean => (
                tr!("競合はありません", "No conflicts", "충돌이 없습니다"),
                cx.theme().success,
            ),
            Mergeable::Conflicting => (
                tr!(
                    "競合があり、マージできません",
                    "Can't merge because of conflicts",
                    "충돌이 있어 병합할 수 없습니다"
                ),
                cx.theme().danger,
            ),
            Mergeable::Unknown => (
                tr!(
                    "GitHub が確かめています。しばらくしてから読み直してください",
                    "GitHub is still checking. Refresh in a moment",
                    "GitHub에서 확인 중입니다. 잠시 후 새로 고치십시오"
                ),
                cx.theme().muted_foreground,
            ),
        };
        rows.push(row(
            "merge",
            tr!("マージ", "Merge", "병합"),
            vec![colored(merge, color)],
            cx,
        ));
    }
    rows
}

/// CI の結果と、失敗した検査。
fn checks(id: &ItemId, checks: &Checks, cx: &App) -> Vec<AnyElement> {
    let count = checks.count();
    let noun = plural(count, "check", "checks");
    let (state, color) = match checks.state {
        CheckState::Success => (tr!("成功", "Passed", "성공"), cx.theme().success),
        CheckState::Failure | CheckState::Error => {
            (tr!("失敗", "Failed", "실패"), cx.theme().danger)
        }
        CheckState::Pending => (tr!("実行中", "Running", "실행 중"), cx.theme().warning),
    };
    let page = format!("{}/checks", id.url());
    let mut parts = vec![
        colored(state, color),
        link(
            "checks-page".into(),
            tr_format!("{count} 件の検査", "{count} {noun}", "검사 {count}개").into(),
            page,
        ),
    ];
    let failed = checks.failed(id).into_iter().take(FAILED_CHECKS);
    parts.extend(failed.enumerate().map(|(ix, check)| match check.url {
        // 名前は重なることがある。
        Some(url) => link(format!("failed-check-{ix}").into(), check.name, url),
        None => text(check.name),
    }));
    parts
}

fn state(item: &Item, cx: &App) -> (&'static str, Hsla) {
    let is_draft = item.pull.as_ref().is_some_and(|pull| pull.is_draft);
    match (item.state, item.state_reason) {
        (State::Open, _) if is_draft => {
            (tr!("下書き", "Draft", "초안"), cx.theme().muted_foreground)
        }
        (State::Open, _) => (tr!("未解決", "Open", "열림"), cx.theme().success),
        (State::Merged, _) => (tr!("マージ済み", "Merged", "병합됨"), cx.theme().primary),
        (State::Closed, Some(StateReason::NotPlanned)) => (
            tr!(
                "クローズ（対応しない）",
                "Closed as not planned",
                "닫힘(계획 없음)"
            ),
            cx.theme().muted_foreground,
        ),
        (State::Closed, Some(StateReason::Duplicate)) => (
            tr!("クローズ（重複）", "Closed as duplicate", "닫힘(중복)"),
            cx.theme().muted_foreground,
        ),
        (State::Closed, _) => (tr!("クローズ", "Closed", "닫힘"), cx.theme().danger),
    }
}

/// レビューの結果。
pub fn review_state(state: ReviewState, cx: &App) -> (&'static str, Hsla) {
    let muted = cx.theme().muted_foreground;
    match state {
        ReviewState::Approved => (tr!("承認", "Approved", "승인"), cx.theme().success),
        ReviewState::ChangesRequested => (
            tr!("変更を要求", "Changes requested", "변경 요청"),
            cx.theme().danger,
        ),
        ReviewState::Commented => (tr!("コメント", "Commented", "댓글"), muted),
        ReviewState::Dismissed => (tr!("却下済み", "Dismissed", "기각됨"), muted),
        ReviewState::Pending => (tr!("未送信", "Not submitted", "제출 전"), muted),
    }
}

/// 名前と値の 1 行。値がなければ「なし」とする。
fn row(id: &'static str, name: &'static str, values: Vec<AnyElement>, cx: &App) -> AnyElement {
    let is_empty = values.is_empty();
    h_flex()
        .id(id)
        .w_full()
        .items_start()
        .gap_2()
        .text_sm()
        .child(
            div()
                .flex_none()
                .w(px(140.))
                .text_color(cx.theme().muted_foreground)
                .child(name),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .flex_wrap()
                .gap_x_2()
                .gap_y_1()
                .children(values)
                .children(
                    is_empty
                        .then(|| colored(tr!("なし", "None", "없음"), cx.theme().muted_foreground)),
                ),
        )
        .into_any_element()
}

fn text(text: impl Into<SharedString>) -> AnyElement {
    div().max_w_full().child(visible(text)).into_any_element()
}

fn colored(text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    div()
        .max_w_full()
        .text_color(color)
        .child(text.into())
        .into_any_element()
}

fn link(id: SharedString, label: SharedString, url: String) -> AnyElement {
    Button::new(id)
        .link()
        .small()
        .compact()
        .max_w_full()
        .label(visible(label))
        .on_click(move |_, _, cx| cx.open_url(&url))
        .into_any_element()
}

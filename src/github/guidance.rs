//! GitHub を使えないときの案内と、読み込みの失敗。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, v_flex};
use gpui_kit::{
    App, ClickEvent, Div, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
};

use super::client::Failure;
use crate::localization::tr;

/// 中央に出す、ひとことの案内。狭い所では折り返す。
pub fn message(text: impl Into<SharedString>, cx: &App) -> Div {
    let text = text.into();
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .p_4()
        .text_sm()
        .text_center()
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .id("github-message")
                .role(Role::Status)
                .test_support()
                .aria_label(text.clone())
                .max_w_full()
                .child(text),
        )
}

/// 案内の下に置く、読み直しのボタン。
pub fn refresh_button(
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    Button::new("github-retry")
        .small()
        .label(tr!("読み直す", "Refresh", "새로 고침"))
        .on_click(on_click)
}

/// 対象のリポジトリがないときの案内。
pub fn no_repository(cx: &App) -> Div {
    message(
        tr!(
            "GitHub のリモートがありません",
            "This project has no GitHub remote",
            "GitHub 원격 저장소가 없습니다"
        ),
        cx,
    )
    .child(remedy(tr!(
        "git remote add で github.com のリポジトリを加えると、ここに一覧が出ます",
        "Add a github.com repository with git remote add to list its items here",
        "git remote add로 github.com 저장소를 추가하면 여기에 목록이 표시됩니다"
    )))
}

/// 読み込みに失敗した理由と、直し方。
pub fn failure(failure: &Failure, cx: &App) -> Div {
    let text = match failure {
        Failure::NotInstalled => Some(tr!(
            "https://cli.github.com の手順で入れ、ターミナルで gh auth login を実行してください",
            "Install it from https://cli.github.com, then run gh auth login in a terminal",
            "https://cli.github.com에서 설치한 다음 터미널에서 gh auth login을 실행하십시오"
        )),
        Failure::NotAuthenticated => Some(tr!(
            "ターミナルで gh auth login を実行してから、読み直してください",
            "Run gh auth login in a terminal, then refresh",
            "터미널에서 gh auth login을 실행한 다음 새로 고치십시오"
        )),
        Failure::Forbidden(_) => Some(tr!(
            "このリポジトリに権限のあるアカウントかを gh auth status で確かめてください。スコープが足りなければ gh auth refresh -s repo で足せます",
            "Check with gh auth status that your account has access to this repository. If a scope is missing, add it with gh auth refresh -s repo",
            "gh auth status로 이 저장소에 권한이 있는 계정인지 확인하십시오. 범위가 부족하면 gh auth refresh -s repo로 추가할 수 있습니다"
        )),
        Failure::NotFound(_) => Some(tr!(
            "リモートの URL と、gh auth status に出るアカウントを確かめてください",
            "Check the URL of the remote and the account shown by gh auth status",
            "원격 URL과 gh auth status에 표시되는 계정을 확인하십시오"
        )),
        Failure::RateLimited | Failure::Revoked | Failure::Other(_) => None,
    };
    message(failure.text(), cx)
        .children(text.map(remedy))
        .children(matches!(failure, Failure::NotInstalled).then(|| {
            Button::new("github-cli-page")
                .link()
                .small()
                .label(tr!(
                    "GitHub CLI のページを開く",
                    "Open the GitHub CLI page",
                    "GitHub CLI 페이지 열기"
                ))
                .on_click(|_, _, cx| cx.open_url("https://cli.github.com"))
        }))
}

fn remedy(text: &'static str) -> impl IntoElement {
    div().max_w_full().text_xs().child(text)
}

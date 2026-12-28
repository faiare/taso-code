//! GitHub を使えないときの案内と、読み込みの失敗。

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{App, Div, ParentElement as _, SharedString, Styled as _, div};

use super::client::Failure;
use crate::localization::tr;

/// 中央に出す、ひとことの案内。
pub fn message(text: impl Into<SharedString>, cx: &App) -> Div {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .p_4()
        .text_sm()
        .text_center()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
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
}

/// 読み込みに失敗した理由と、直し方。
pub fn failure(failure: &Failure, cx: &App) -> Div {
    let remedy = match failure {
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
        _ => None,
    };
    message(failure.text(), cx).children(remedy.map(|text| div().text_xs().child(text)))
}

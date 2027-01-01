//! アップデートのダイアログ。確かめているところから、起動し直すところまでを、1 つで見せる。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::progress::Progress as ProgressBar;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, TestSupportExt as _, Window, div, px,
};

use super::release::download_page;
use super::{Progress, Release, State, Updater, Version, failure_title};
use crate::localization::{tr, tr_format};
use crate::windows::{self, APP_NAME};

pub struct UpdateDialog {
    updater: Entity<Updater>,
    /// 起動し直すと止まるもの。確かめている間だけ持つ。
    stopping: Option<Vec<&'static str>>,
    _updates: Subscription,
}

/// `updater` の状態を見せるダイアログを開く。`window` にもう出ていれば、重ねて開かない。
pub fn open(updater: &Entity<Updater>, window: &mut Window, cx: &mut App) {
    // 閉じる動きの間は中身が残っているので、ウィンドウにも尋ねる。
    if updater.read(cx).is_shown() && window.has_active_dialog(cx) {
        return;
    }
    let content = cx.new(|cx| UpdateDialog {
        updater: updater.clone(),
        stopping: None,
        _updates: cx.observe(updater, |this: &mut UpdateDialog, _, cx| {
            this.stopping = None;
            cx.notify();
        }),
    });
    updater.update(cx, |updater, _| {
        updater.dialog = Some(content.downgrade());
        updater.untold = false;
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tr!(
                "アップデート",
                "Software update",
                "소프트웨어 업데이트"
            ))
            .w(px(460.))
            .child(content.clone())
    });
}

/// 押すとページを開くボタン。
fn link(id: &'static str, label: &'static str, url: String) -> Button {
    Button::new(id)
        .label(label)
        .on_click(move |_, _, cx| cx.open_url(&url))
}

impl UpdateDialog {
    fn message(&self, cx: &App) -> String {
        let current = Version::current();
        match self.updater.read(cx).state() {
            State::Idle | State::Checking => tr!(
                "新しい版があるかを確かめています…",
                "Checking for updates…",
                "새 버전을 확인하는 중…"
            )
            .to_owned(),
            State::UpToDate => tr_format!(
                "{APP_NAME} {current} は最新です。",
                "{APP_NAME} {current} is up to date.",
                "{APP_NAME} {current}은(는) 최신 버전입니다."
            ),
            State::Available(release) => {
                let (version, megabytes) = (release.version, release.megabytes());
                tr_format!(
                    "{APP_NAME} {version} が公開されています（いまの版は {current}）。\
                     約 {megabytes} MB をダウンロードします。",
                    "{APP_NAME} {version} is available (you have {current}). \
                     The download is about {megabytes} MB.",
                    "{APP_NAME} {version}이(가) 공개되었습니다(현재 버전은 {current}). \
                     약 {megabytes} MB를 다운로드합니다."
                )
            }
            State::Preparing(release, Progress::Downloading(_)) => {
                let version = release.version;
                tr_format!(
                    "{version} をダウンロードしています…",
                    "Downloading {version}…",
                    "{version} 다운로드 중…"
                )
            }
            State::Preparing(release, Progress::Verifying) => {
                let version = release.version;
                tr_format!(
                    "{version} の署名を確かめています…",
                    "Verifying the signature of {version}…",
                    "{version}의 서명을 확인하는 중…"
                )
            }
            State::Ready(release, _) => self.ready_message(release),
            State::Failed { reason, .. } => {
                let title = failure_title();
                tr_format!(
                    "{title}: {reason}",
                    "{title}: {reason}",
                    "{title}: {reason}"
                )
            }
        }
    }

    fn ready_message(&self, release: &Release) -> String {
        let version = release.version;
        if let Some(stopping) = &self.stopping {
            let stopping = stopping.join(tr!("・", ", ", ", "));
            return tr_format!(
                "動いているもの（{stopping}）があります。再起動すると止まります。",
                "Some things are still running ({stopping}). Restarting stops them.",
                "실행 중인 항목({stopping})이 있습니다. 다시 시작하면 중지됩니다."
            );
        }
        tr_format!(
            "{version} の準備ができました。再起動すると、開いているプロジェクトとファイルを開き直します。",
            "{version} is ready. Restarting reopens your open projects and files.",
            "{version}이(가) 준비되었습니다. 다시 시작하면 열려 있는 프로젝트와 파일을 다시 엽니다."
        )
    }

    /// 動いているものがあれば、先に確かめる。
    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.stopping.is_none() {
            let running = windows::running_work(cx);
            if !running.is_empty() {
                self.stopping = Some(running);
                cx.notify();
                return;
            }
        }
        window.close_dialog(cx);
        cx.defer(windows::restart_to_update);
    }

    fn buttons(&self, cx: &mut Context<Self>) -> Vec<Button> {
        let changes = |release: &Release| {
            link(
                "update-changes",
                tr!("変更点を見る", "View changes", "변경 사항 보기"),
                release.page(),
            )
        };
        let close = |label| {
            Button::new("update-close")
                .label(label)
                .on_click(|_, window, cx| window.close_dialog(cx))
        };
        let later = || close(tr!("あとで", "Later", "나중에"));
        let finished = || close(tr!("閉じる", "Close", "닫기"));
        let prepare = |label| {
            Button::new("update-download")
                .primary()
                .label(label)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.updater.update(cx, Updater::prepare);
                }))
        };
        match self.updater.read(cx).state() {
            State::Idle | State::Checking | State::UpToDate | State::Preparing(..) => {
                vec![finished()]
            }
            State::Available(release) => vec![
                changes(release),
                later(),
                prepare(tr!("アップデート", "Update", "업데이트")),
            ],
            State::Ready(release, _) => {
                let label = if self.stopping.is_some() {
                    tr!("止めて再起動", "Stop and restart", "중지하고 다시 시작")
                } else {
                    tr!("再起動", "Restart", "다시 시작")
                };
                let restart = Button::new("update-restart")
                    .primary()
                    .label(label)
                    .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx)));
                vec![changes(release), later(), restart]
            }
            State::Failed { release, .. } => {
                let page = link(
                    "update-page",
                    tr!(
                        "ダウンロードのページを開く",
                        "Open download page",
                        "다운로드 페이지 열기"
                    ),
                    download_page(),
                );
                let retry = release
                    .is_some()
                    .then(|| prepare(tr!("やり直す", "Try again", "다시 시도")));
                let mut buttons = vec![page, finished()];
                buttons.extend(retry);
                buttons
            }
        }
    }
}

impl Render for UpdateDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = SharedString::from(self.message(cx));
        let percent = match self.updater.read(cx).state() {
            State::Preparing(_, Progress::Downloading(percent)) => Some(percent.unwrap_or(0)),
            State::Preparing(_, Progress::Verifying) => Some(100),
            _ => None,
        };
        v_flex()
            .gap_4()
            .text_sm()
            .child(
                div()
                    .id("update-message")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(message.clone())
                    .text_color(cx.theme().foreground)
                    .child(message),
            )
            .children(percent.map(|percent| {
                ProgressBar::new("update-progress")
                    .value(f32::from(percent))
                    .accessibility_label(tr!(
                        "ダウンロードの進み具合",
                        "Download progress",
                        "다운로드 진행률"
                    ))
            }))
            .child(
                h_flex()
                    .justify_end()
                    .flex_wrap()
                    .gap_2()
                    .children(self.buttons(cx)),
            )
    }
}

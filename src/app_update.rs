//! アプリのアップデート。新しい版を GitHub のリリースで確かめ、利用者が選んだら差し替えて起動し直す。
//!
//! 状態はアプリ全体で 1 つの [`Updater`] が持つ。画面はダイアログ（[`open`]）だけで、知らせる先の
//! ウィンドウと、起動し直す前の保存の確認は `windows` が決める。

mod dialog;
mod install;
mod release;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Context, Entity, Global, SharedString, Task, WeakEntity};

use crate::app_bundle;
use crate::download;
use crate::localization::{tr, tr_format};
use crate::notifications::{Notice, NoticeAction};
use crate::settings::Settings;
use crate::windows::{self, APP_NAME};
use dialog::UpdateDialog;
pub use dialog::open;
pub use install::{Progress, Staging};
pub use release::{Release, Version};

/// アップデートに使う、外とのやりとり。どれもバックグラウンドで呼ぶ（`replace` を除く）。
pub trait Backend: Send + Sync {
    /// 公開されている最新の版。
    fn latest(&self) -> Result<Release>;

    /// `release` を取得して確かめ、`app` の隣に用意する。
    fn prepare(&self, release: &Release, app: &Path, report: &dyn Fn(Progress)) -> Result<Staging>;

    /// `app` を `staging` のものと入れ替え、アプリが終わったら `paths` を開いて起動し直すようにする。
    /// 失敗したら、`app` は元のまま。
    fn replace(&self, staging: Staging, app: &Path, paths: &[PathBuf]) -> Result<()>;
}

/// GitHub のリリースと、macOS のコマンド。
pub struct GithubReleases;

impl Backend for GithubReleases {
    fn latest(&self) -> Result<Release> {
        Release::parse(&download::fetch_text(&release::latest_url())?)
    }

    fn prepare(&self, release: &Release, app: &Path, report: &dyn Fn(Progress)) -> Result<Staging> {
        install::prepare(release, app, report)
    }

    fn replace(&self, staging: Staging, app: &Path, paths: &[PathBuf]) -> Result<()> {
        install::replace_and_relaunch(staging, app, paths)
    }
}

/// いまの段階。
#[derive(Debug)]
pub enum State {
    /// まだ確かめていない。
    Idle,
    Checking,
    /// いまの版が最新。
    UpToDate,
    Available(Release),
    /// 取得して、確かめている。
    Preparing(Release, Progress),
    /// 起動し直せば、新しい版になる。
    Ready(Release, Staging),
    /// `release` は、見つけた後に失敗したなら、その版。
    Failed {
        release: Option<Release>,
        reason: SharedString,
    },
}

pub struct Updater {
    /// 動いているアプリ。開発用のビルドでは `None`。
    app: Option<PathBuf>,
    backend: Arc<dyn Backend>,
    state: State,
    /// まだ知らせていない変化がある。
    untold: bool,
    /// 開いているダイアログ。
    dialog: Option<WeakEntity<UpdateDialog>>,
    /// 確かめるか、用意する処理。
    work: Option<Task<()>>,
}

struct GlobalUpdater(Entity<Updater>);

impl Global for GlobalUpdater {}

/// 実行ファイルが `executable` のアプリを、`backend` でアップデートできるようにする。設定で切って
/// いなければ、新しい版があるかを 1 度だけ確かめる。
pub fn init(executable: Option<&Path>, backend: Arc<dyn Backend>, cx: &mut App) {
    let app = executable
        .and_then(app_bundle::app)
        .and_then(|app| app.canonicalize().ok());
    if let Some(app) = app.clone() {
        cx.background_spawn(async move { install::remove_abandoned(&app) })
            .detach();
    }
    let checks = app.is_some() && Settings::checks_for_updates(cx);
    let updater = cx.new(|_| Updater {
        app,
        backend,
        state: State::Idle,
        untold: false,
        dialog: None,
        work: None,
    });
    if checks {
        updater.update(cx, Updater::check_quietly);
    }
    cx.set_global(GlobalUpdater(updater));
}

/// アプリ全体のアップデートの状態。
pub fn updater(cx: &App) -> Option<Entity<Updater>> {
    Some(cx.try_global::<GlobalUpdater>()?.0.clone())
}

impl Updater {
    pub fn state(&self) -> &State {
        &self.state
    }

    fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }

    fn fail(&mut self, release: Option<Release>, error: &anyhow::Error, cx: &mut Context<Self>) {
        let reason = format!("{error:#}").into();
        self.set_state(State::Failed { release, reason }, cx);
    }

    /// 新しい版があるかを確かめる。見つからなくても、失敗しても、知らせない。
    fn check_quietly(&mut self, cx: &mut Context<Self>) {
        self.look_up(cx, |this, found, cx| match found {
            Ok(release) if release.version > Version::current() => {
                this.untold = true;
                this.set_state(State::Available(release), cx);
            }
            Ok(_) => this.set_state(State::Idle, cx),
            Err(error) => {
                eprintln!("新しい版を確かめられません: {error:#}");
                this.set_state(State::Idle, cx);
            }
        });
    }

    /// 新しい版があるかを、利用者に頼まれて確かめる。用意を始めた後なら、何もしない。
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Preparing(..) | State::Ready(..)) {
            return;
        }
        if self.app.is_none() {
            let reason = tr!(
                "cargo run などで起動した開発用のビルドは、アップデートできません。",
                "A development build started with cargo run or similar can't be updated.",
                "cargo run 등으로 실행한 개발용 빌드는 업데이트할 수 없습니다."
            );
            let release = None;
            self.set_state(
                State::Failed {
                    release,
                    reason: reason.into(),
                },
                cx,
            );
            return;
        }
        self.untold = false;
        self.look_up(cx, |this, found, cx| match found {
            Ok(release) if release.version > Version::current() => {
                this.set_state(State::Available(release), cx);
            }
            Ok(_) => this.set_state(State::UpToDate, cx),
            Err(error) => this.fail(None, &error, cx),
        });
    }

    fn look_up(
        &mut self,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, Result<Release>, &mut Context<Self>) + 'static,
    ) {
        let backend = self.backend.clone();
        let found = cx.background_spawn(async move { backend.latest() });
        self.set_state(State::Checking, cx);
        self.work = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| finish(this, found, cx)).ok();
        }));
    }

    /// 見つけた版を取得して、差し替えられるようにする。
    pub fn prepare(&mut self, cx: &mut Context<Self>) {
        let (State::Available(release)
        | State::Failed {
            release: Some(release),
            ..
        }) = &self.state
        else {
            return;
        };
        let Some(app) = self.app.clone() else { return };
        let release = release.clone();
        self.untold = false;
        if app_bundle::is_translocated(&app) {
            let error = anyhow::anyhow!(tr!(
                "アプリが一時的な場所で動いています。アプリケーションフォルダに移して、開き直してください。",
                "The app is running from a temporary location. Move it to the Applications folder \
                 and reopen it.",
                "앱이 임시 위치에서 실행 중입니다. 응용 프로그램 폴더로 옮기고 다시 여세요."
            ));
            self.fail(Some(release), &error, cx);
            return;
        }
        let (sender, mut progress) = mpsc::unbounded();
        let preparing = cx.background_spawn({
            let (backend, release) = (self.backend.clone(), release.clone());
            async move {
                backend.prepare(&release, &app, &|progress| {
                    sender.unbounded_send(progress).ok();
                })
            }
        });
        self.set_state(
            State::Preparing(release.clone(), Progress::Downloading(None)),
            cx,
        );
        self.work = Some(cx.spawn(async move |this, cx| {
            // 用意が終わると、送る側が落ちて、この繰り返しも終わる。
            while let Some(progress) = progress.next().await {
                this.update(cx, |this, cx| {
                    this.set_state(State::Preparing(release.clone(), progress), cx);
                })
                .ok();
            }
            let prepared = preparing.await;
            this.update(cx, |this, cx| {
                // ダイアログを閉じて待っていれば、知らせる。
                this.untold = !this.is_shown();
                match prepared {
                    Ok(staging) => this.set_state(State::Ready(release, staging), cx),
                    Err(error) => this.fail(Some(release), &error, cx),
                }
            })
            .ok();
        }));
    }

    /// 用意した版に差し替え、アプリが終わったら `paths` を開いて起動し直すようにする。失敗したら、
    /// 理由を状態に残して `false` を返す。
    pub fn replace(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) -> bool {
        let State::Ready(release, staging) = std::mem::replace(&mut self.state, State::Idle) else {
            return false;
        };
        let replaced = self
            .app
            .as_deref()
            .context("not running from an app")
            .and_then(|app| self.backend.replace(staging, app, paths));
        match replaced {
            Ok(()) => true,
            Err(error) => {
                self.fail(Some(release), &error, cx);
                false
            }
        }
    }

    /// 新しい版があるか、その準備ができていれば、それを伝える文。
    pub fn summary(&self) -> Option<SharedString> {
        let text = match &self.state {
            State::Available(release) => {
                let version = release.version;
                tr_format!(
                    "{APP_NAME} {version} が公開されています。",
                    "{APP_NAME} {version} is available.",
                    "{APP_NAME} {version}이(가) 공개되었습니다."
                )
            }
            State::Ready(release, _) => {
                let version = release.version;
                tr_format!(
                    "{APP_NAME} {version} にアップデートする準備ができました。",
                    "{APP_NAME} {version} is ready to install.",
                    "{APP_NAME} {version}(으)로 업데이트할 준비가 되었습니다."
                )
            }
            _ => return None,
        };
        Some(text.into())
    }

    fn is_shown(&self) -> bool {
        self.dialog
            .as_ref()
            .is_some_and(|dialog| dialog.upgrade().is_some())
    }

    /// まだ知らせていないことがあれば、その知らせ。ボタンでダイアログを開く。
    pub fn take_untold(&mut self) -> Option<Notice> {
        if !std::mem::take(&mut self.untold) {
            return None;
        }
        let notice = match &self.state {
            State::Failed { reason, .. } => Notice::error(reason.clone()).title(failure_title()),
            _ => Notice::info(self.summary()?),
        };
        let label = tr!("詳細…", "Details…", "자세히…");
        // ボタンはウィンドウの更新の中で届く。
        Some(notice.action(NoticeAction::new(label, |cx| {
            cx.defer(windows::show_update);
        })))
    }
}

fn failure_title() -> &'static str {
    tr!(
        "アップデートできません",
        "Couldn't update",
        "업데이트할 수 없습니다"
    )
}

//! アプリのアップデートを、確かめるところから起動し直すところまで通す流れ。
//!
//! 取得先は偽の [`Backend`] にして、ネットワークには出ない。バックグラウンドの処理はテストの
//! 実行器がこのスレッドで進めるので、`run_until_parked` を呼ぶまでは「用意の途中」にとどまる。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext, Window};
use serde_json::{Value, json};

use super::settings::open_settings;
use super::unsaved::assert_quitting;
use super::{
    Dir, Win, element_id, open_file, open_trusted, open_welcome, secondary, start_using, wait_for,
    welcome_window,
};
use crate::app_update::{self, Backend, Progress, Release, Staging, State, Version};
use crate::settings::Settings;
use crate::{app, windows};

/// どの版よりも新しい版。
const NEW: &str = "999.0.0";

const AVAILABLE: &str = "Taso Code 999.0.0 が公開されています。";
const READY: &str = "999.0.0 の準備ができました。再起動すると、開いているプロジェクトと\
                     ファイルを開き直します。";

/// 偽の取得先が、最新の版を尋ねられて返すもの。
#[derive(Clone, Copy)]
enum Latest {
    New,
    Current,
    Fails,
}

struct FakeBackend {
    latest: Mutex<Latest>,
    /// 次の `prepare`・`replace` を失敗させる理由。1 度で消える。
    prepare_error: Mutex<Option<&'static str>>,
    replace_error: Mutex<Option<&'static str>>,
    asked: AtomicUsize,
    prepared: AtomicUsize,
    /// `replace` に渡った、アプリと開き直すパス。
    replaced: Mutex<Vec<(PathBuf, Vec<PathBuf>)>>,
}

impl FakeBackend {
    fn new(latest: Latest) -> Arc<Self> {
        Arc::new(Self {
            latest: Mutex::new(latest),
            prepare_error: Mutex::default(),
            replace_error: Mutex::default(),
            asked: AtomicUsize::new(0),
            prepared: AtomicUsize::new(0),
            replaced: Mutex::default(),
        })
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn prepared(&self) -> usize {
        self.prepared.load(Ordering::SeqCst)
    }

    fn replaced(&self) -> Vec<(PathBuf, Vec<PathBuf>)> {
        self.replaced.lock().unwrap().clone()
    }
}

impl Backend for FakeBackend {
    fn latest(&self) -> Result<Release> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let version = match *self.latest.lock().unwrap() {
            Latest::New => Version::parse(NEW).unwrap(),
            Latest::Current => Version::current(),
            Latest::Fails => bail!("つながりません"),
        };
        Ok(Release {
            version,
            image: "https://example.invalid/app.dmg".to_owned(),
            size: 12_300_000,
            sha256: "0".repeat(64),
        })
    }

    fn prepare(&self, _: &Release, app: &Path, report: &dyn Fn(Progress)) -> Result<Staging> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        report(Progress::Downloading(Some(50)));
        report(Progress::Verifying);
        if let Some(error) = self.prepare_error.lock().unwrap().take() {
            bail!(error);
        }
        Staging::beside(app)
    }

    fn replace(&self, _staging: Staging, app: &Path, paths: &[PathBuf]) -> Result<()> {
        self.replaced
            .lock()
            .unwrap()
            .push((app.to_path_buf(), paths.to_vec()));
        if let Some(error) = self.replace_error.lock().unwrap().take() {
            bail!(error);
        }
        Ok(())
    }
}

/// 偽のアプリと、アプリのデータを置くディレクトリ。
struct Installed {
    apps: Dir,
    data: Dir,
}

impl Installed {
    fn new() -> Self {
        Self {
            apps: Dir::with_files(&[("Taso Code.app/Contents/MacOS/taso-code", "")]),
            data: Dir::empty(),
        }
    }

    fn app(&self) -> PathBuf {
        self.apps.join("Taso Code.app")
    }

    fn executable(&self) -> PathBuf {
        self.app().join("Contents/MacOS/taso-code")
    }

    /// この偽のアプリから起動したことにする。
    fn start(&self, cx: &mut TestAppContext, backend: &Arc<FakeBackend>) {
        start_as(cx, &self.data, &self.executable(), backend);
    }
}

fn start_as(cx: &mut TestAppContext, data: &Dir, executable: &Path, backend: &Arc<FakeBackend>) {
    let backend: Arc<dyn Backend> = backend.clone();
    start_using(cx, &data.path, Vec::new(), |data_dir, shell, cx| {
        app::init_with_updates(data_dir, shell, Some(executable), backend, cx);
    });
}

/// 確かめるのも用意するのも終わるまで待つ。
#[track_caller]
fn settle(cx: &mut TestAppContext) {
    wait_for(cx, "アップデートの処理が終わるの", |cx| {
        cx.update(|cx| {
            let updater = app_update::updater(cx).expect("updater");
            !matches!(
                updater.read(cx).state(),
                State::Checking | State::Preparing(..)
            )
        })
    });
}

fn toasts(cx: &mut TestAppContext, window: Win) -> usize {
    window.frame(cx, |window, cx| window.notifications(cx).len())
}

/// 通知のツールウィンドウの、`ix` 番目の行のラベル。
fn notification(cx: &mut TestAppContext, window: Win, ix: u64) -> Option<String> {
    if !window.tool_open(cx, "notifications") {
        window.toggle_tool(cx, "notifications");
    }
    window.frame(cx, |window, _| {
        window
            .try_find(ElementId::from(("notification", ix)))
            .and_then(|row| row.label().map(str::to_owned))
    })
}

fn message(cx: &mut TestAppContext, window: Win) -> String {
    window.wait(cx, "update-message");
    window.label(cx, "update-message").expect("message")
}

#[track_caller]
fn wait_message(cx: &mut TestAppContext, window: Win, text: &str) {
    window.wait_label(cx, "update-message", text);
}

/// ダイアログのボタンのうち、出ているもの。
fn buttons(cx: &mut TestAppContext, window: Win) -> Vec<&'static str> {
    [
        "update-download",
        "update-changes",
        "update-close",
        "update-restart",
        "update-page",
    ]
    .into_iter()
    .filter(|id| window.has(cx, id))
    .collect()
}

/// ダイアログを閉じて、フォーカスが戻るまで待つ。
#[track_caller]
fn close_dialog(cx: &mut TestAppContext, window: Win) {
    window.click(cx, "update-close");
    window.wait_dialog_closed(cx, "update-close");
}

/// メニューの「アップデートを確認…」を選ぶ。
#[track_caller]
fn choose_check(cx: &mut TestAppContext, window: Win) {
    cx.dispatch_action(window.0, windows::CheckForUpdates);
    window.wait(cx, "update-message");
    settle(cx);
}

/// 知らせのボタンからではなく、メニューで開いて用意し、「再起動」を押せる状態にする。
#[track_caller]
fn get_ready(cx: &mut TestAppContext, window: Win) {
    choose_check(cx, window);
    window.click(cx, "update-download");
    window.wait(cx, "update-restart");
    wait_message(cx, window, READY);
}

#[gpui_kit::test]
fn a_new_version_found_at_startup_is_offered_on_the_welcome_screen(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);

    welcome.wait_label(cx, "update-available", AVAILABLE);
    assert!(
        !welcome.has(cx, "update-message"),
        "勝手にダイアログを開かない"
    );
    welcome.click(cx, "show-update");

    let text = message(cx, welcome);
    let current = Version::current();
    assert_eq!(
        text,
        format!(
            "Taso Code 999.0.0 が公開されています（いまの版は {current}）。\
             約 13 MB をダウンロードします。"
        )
    );
    assert_eq!(
        buttons(cx, welcome),
        ["update-download", "update-changes", "update-close"]
    );
    welcome.click(cx, "update-changes");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/faiare/taso-code/releases/tag/v999.0.0")
    );
    assert_eq!(backend.prepared(), 0, "選ぶまでダウンロードしない");

    welcome.click(cx, "update-download");
    wait_message(cx, welcome, READY);
    assert_eq!(
        buttons(cx, welcome),
        ["update-changes", "update-close", "update-restart"]
    );
    close_dialog(cx, welcome);
    welcome.wait_label(
        cx,
        "update-available",
        "Taso Code 999.0.0 にアップデートする準備ができました。",
    );
    assert_eq!(backend.prepared(), 1);
    assert_eq!(backend.replaced(), [], "「再起動」を押すまで差し替えない");
}

#[gpui_kit::test]
fn a_project_window_is_told_about_a_new_version_only_once(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    settle(cx);
    let first = Dir::with_files(&[("a.txt", "")]);
    let second = Dir::with_files(&[("b.txt", "")]);

    let window = open_trusted(cx, &first.path);
    wait_for(cx, "知らせ", |cx| toasts(cx, window) == 1);
    let other = open_trusted(cx, &second.path);

    assert_eq!(toasts(cx, window), 1);
    assert_eq!(toasts(cx, other), 0, "知らせるのは 1 度だけ");
    // 知らせのボタンでダイアログが開く（一覧を開くと、同じボタンが 2 つになるので先に押す）。
    window.click(cx, "notice-action");
    window.wait(cx, "update-download");
    close_dialog(cx, window);
    let row = notification(cx, window, 0).expect("一覧にも残る");
    assert!(row.contains(AVAILABLE), "{row:?}");
    assert_eq!(notification(cx, window, 1), None);
    assert_eq!(backend.asked(), 1, "起動時に確かめるのは 1 度だけ");
}

/// 起動時の確認で何も見つからないときに、何も出ないことを確かめる。
#[track_caller]
fn assert_quiet(cx: &mut TestAppContext, latest: Latest) {
    let installed = Installed::new();
    let backend = FakeBackend::new(latest);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    settle(cx);
    assert_eq!(backend.asked(), 1);
    assert!(!welcome.has(cx, "update-available"));
    assert!(!welcome.has(cx, "update-message"));

    let project = Dir::with_files(&[("a.txt", "")]);
    let window = open_trusted(cx, &project.path);
    assert_eq!(toasts(cx, window), 0);
    assert!(!window.has(cx, "update-message"));
}

#[gpui_kit::test]
fn nothing_is_shown_at_startup_when_the_app_is_up_to_date(cx: &mut TestAppContext) {
    assert_quiet(cx, Latest::Current);
}

#[gpui_kit::test]
fn a_failed_check_at_startup_is_not_shown(cx: &mut TestAppContext) {
    assert_quiet(cx, Latest::Fails);
}

#[gpui_kit::test]
fn turning_the_automatic_check_off_asks_nothing_at_the_next_start(cx: &mut TestAppContext) {
    let installed = Installed::new();
    installed
        .data
        .write("settings.json", r#"{"checkForUpdates": false}"#);
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    settle(cx);
    assert_eq!(backend.asked(), 0);
    assert!(!welcome.has(cx, "update-available"));

    // `set_checks_for_updates` で切った後に用意し直しても、尋ねない。
    let again = FakeBackend::new(Latest::New);
    cx.update(|cx| {
        Settings::set_checks_for_updates(true, cx);
        Settings::set_checks_for_updates(false, cx);
        app_update::init(Some(&installed.executable()), again.clone(), cx);
    });
    settle(cx);
    assert_eq!(again.asked(), 0);

    // メニューからは、切っていても確かめる。
    let welcome = welcome_window(cx).expect("welcome window");
    let installed_backend = FakeBackend::new(Latest::Current);
    cx.update(|cx| {
        app_update::init(Some(&installed.executable()), installed_backend.clone(), cx);
    });
    choose_check(cx, welcome);
    assert_eq!(installed_backend.asked(), 1);
}

#[gpui_kit::test]
fn checking_from_the_menu_says_that_the_app_is_up_to_date(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::Current);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    settle(cx);

    choose_check(cx, welcome);

    let current = Version::current();
    wait_message(cx, welcome, &format!("Taso Code {current} は最新です。"));
    assert_eq!(buttons(cx, welcome), ["update-close"]);
    assert_eq!(backend.asked(), 2);
}

#[gpui_kit::test]
fn checking_again_with_the_dialog_open_does_not_stack_another(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::Current);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    choose_check(cx, welcome);

    choose_check(cx, welcome);

    // 1 度閉じれば、ダイアログは残らない。
    close_dialog(cx, welcome);
    assert!(!welcome.has(cx, "update-message"));
    assert!(!welcome.frame(cx, Window::has_active_dialog));
    // 閉じた後は、また開ける。
    choose_check(cx, welcome);
}

#[gpui_kit::test]
fn checking_from_the_menu_explains_a_failure_and_offers_the_download_page(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::Fails);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    settle(cx);

    choose_check(cx, welcome);

    wait_message(cx, welcome, "アップデートできません: つながりません");
    assert_eq!(buttons(cx, welcome), ["update-close", "update-page"]);
    welcome.click(cx, "update-page");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/faiare/taso-code/releases/latest")
    );
}

#[gpui_kit::test]
fn checking_from_the_menu_in_a_development_build_explains_why_it_cannot(cx: &mut TestAppContext) {
    let build = Dir::with_files(&[("target/debug/taso-code", "")]);
    let data = Dir::empty();
    let backend = FakeBackend::new(Latest::New);
    start_as(cx, &data, &build.join("target/debug/taso-code"), &backend);
    let welcome = open_welcome(cx);
    settle(cx);
    assert!(!welcome.has(cx, "update-available"));

    choose_check(cx, welcome);

    let text = message(cx, welcome);
    assert_eq!(
        text,
        "アップデートできません: cargo run などで起動した開発用のビルドは、\
         アップデートできません。"
    );
    assert_eq!(buttons(cx, welcome), ["update-close", "update-page"]);
    assert_eq!(backend.asked(), 0);
}

#[gpui_kit::test]
fn the_dialog_opens_over_the_settings_window_when_it_is_in_front(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::Current);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    let settings = open_settings(cx, welcome);

    // 設定のウィンドウはほかより手前にあるので、そこから選んでも見える所に出る。
    cx.dispatch_action(settings.0, windows::CheckForUpdates);
    wait_for(cx, "どれかのウィンドウのダイアログ", |cx| {
        cx.windows()
            .into_iter()
            .any(|window| Win(window).has(cx, "update-message"))
    });
}

#[gpui_kit::test]
fn restarting_passes_the_open_projects_and_single_files(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("a.txt", "")]);
    let single = Dir::with_files(&[("one.txt", "1\n"), ("two.txt", "2\n")]);
    let window = open_trusted(cx, &project.path);
    let before = cx.windows();
    cx.update(|cx| {
        windows::open_paths(vec![single.join("one.txt"), single.join("two.txt")], cx);
    });
    let tabs = [single.tab("one.txt"), single.tab("two.txt")];
    wait_for(cx, "単体のファイルのウィンドウ", |cx| {
        cx.windows()
            .into_iter()
            .any(|w| tabs.iter().all(|tab| Win(w).has(cx, tab)))
    });
    let files = cx.windows().into_iter().find(|w| !before.contains(w));
    let files = Win(files.expect("file window"));
    get_ready(cx, window);

    window.click(cx, "update-restart");
    wait_for(cx, "差し替え", |_| !backend.replaced().is_empty());

    let replaced = backend.replaced();
    assert_eq!(replaced.len(), 1);
    let (app, mut paths) = replaced[0].clone();
    assert_eq!(app, installed.app());
    paths.sort();
    let mut expected = vec![
        project.path.clone(),
        single.join("one.txt"),
        single.join("two.txt"),
    ];
    expected.sort();
    assert_eq!(paths, expected);
    assert_quitting(cx, [window, files]);
    assert_eq!(backend.replaced().len(), 1);
}

#[gpui_kit::test]
fn restarting_with_conflicting_changes_asks_first(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("note.txt", "one\n")]);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "note.txt");
    get_ready(cx, window);
    close_dialog(cx, window);
    window.input(cx, "two ");
    project.write("note.txt", "outside\n");
    cx.dispatch_action(window.0, windows::CheckForUpdates);

    window.click(cx, "update-restart");
    window.wait(cx, "save");
    assert_eq!(backend.replaced(), []);
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "save");
    assert_eq!(backend.replaced(), [], "キャンセルしたら差し替えない");
    assert_eq!(project.read("note.txt"), "outside\n");

    // 用意した版は残っていて、保存して再起動できる。
    cx.dispatch_action(window.0, windows::CheckForUpdates);
    window.click(cx, "update-restart");
    window.click(cx, "save");
    wait_for(cx, "差し替え", |_| !backend.replaced().is_empty());
    assert_eq!(backend.replaced().len(), 1);
    assert_eq!(project.read("note.txt"), "two one\n");
    assert_eq!(backend.prepared(), 1);
    assert_quitting(cx, [window]);
}

/// 「再起動」を 1 度押すと `name` を挙げて確かめ、もう 1 度押すと差し替えることを確かめる。
#[track_caller]
fn assert_asks_before_stopping(
    cx: &mut TestAppContext,
    window: Win,
    backend: &FakeBackend,
    name: &str,
) {
    window.click(cx, "update-restart");
    wait_message(
        cx,
        window,
        &format!("動いているもの（{name}）があります。再起動すると止まります。"),
    );
    assert_eq!(backend.replaced(), []);
    assert_eq!(
        buttons(cx, window),
        ["update-changes", "update-close", "update-restart"]
    );
    assert!(window.has_label(cx, "止めて再起動"));

    window.click(cx, "update-restart");
    wait_for(cx, "差し替え", |_| !backend.replaced().is_empty());
    assert_eq!(backend.replaced().len(), 1);
}

#[gpui_kit::test]
fn restarting_asks_before_stopping_what_runs_in_the_terminal(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("a.txt", "")]);
    let window = open_trusted(cx, &project.path);
    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    // シェルがプロンプトで待っているだけなら、動いているものはない。
    window.input(cx, "unset HISTFILE; echo > ready");
    window.press(cx, "enter");
    wait_for(cx, "シェルの準備", |cx| {
        project.join("ready").exists() && cx.update(|cx| windows::running_work(cx).is_empty())
    });
    window.input(cx, "sleep 60");
    window.press(cx, "enter");
    wait_for(cx, "コマンドが前面で動くの", |cx| {
        cx.update(|cx| windows::running_work(cx) == ["ターミナル"])
    });
    get_ready(cx, window);

    assert_asks_before_stopping(cx, window, &backend, "ターミナル");
}

#[gpui_kit::test]
fn restarting_does_not_ask_about_an_idle_terminal(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("a.txt", "")]);
    let window = open_trusted(cx, &project.path);
    window.press(cx, "alt-f12");
    window.wait(cx, "new-terminal");
    window.input(cx, "unset HISTFILE; echo > ready");
    window.press(cx, "enter");
    wait_for(cx, "コマンドが終わるの", |cx| {
        project.join("ready").exists() && cx.update(|cx| windows::running_work(cx).is_empty())
    });
    get_ready(cx, window);

    window.click(cx, "update-restart");
    wait_for(cx, "差し替え", |_| !backend.replaced().is_empty());
}

#[gpui_kit::test]
fn restarting_asks_before_stopping_a_run_configuration(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("a.txt", "")]);
    let window = open_trusted(cx, &project.path);
    window.click(cx, "add-first-run-configuration");
    window.wait(cx, "add-run-configuration");
    window.input(cx, "serve");
    window.press(cx, "tab");
    window.input(cx, "sleep 60");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    window.click(cx, "run-selected");
    wait_for(cx, "実行", |cx| {
        cx.update(|cx| windows::running_work(cx) == ["実行"])
    });
    get_ready(cx, window);

    assert_asks_before_stopping(cx, window, &backend, "実行");
}

#[gpui_kit::test]
fn a_failed_download_is_explained_and_can_be_retried(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    *backend.prepare_error.lock().unwrap() = Some("途中で切れました");
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("note.txt", "one\n")]);
    let window = open_trusted(cx, &project.path);
    choose_check(cx, window);

    window.click(cx, "update-download");
    wait_message(cx, window, "アップデートできません: 途中で切れました");
    assert_eq!(
        buttons(cx, window),
        ["update-download", "update-close", "update-page"]
    );
    // ウィンドウは開いたまま使える。
    close_dialog(cx, window);
    open_file(cx, window, &project, "note.txt");
    window.input(cx, "x");
    wait_for(cx, "自動保存", |_| project.read("note.txt") == "xone\n");

    // メニューから確かめ直して、やり直す。
    choose_check(cx, window);
    window.click(cx, "update-download");
    wait_message(cx, window, READY);
    assert_eq!(backend.prepared(), 2);
}

#[gpui_kit::test]
fn a_failed_download_can_be_retried_from_the_same_dialog(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    *backend.prepare_error.lock().unwrap() = Some("途中で切れました");
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    choose_check(cx, welcome);
    welcome.click(cx, "update-download");
    wait_message(cx, welcome, "アップデートできません: 途中で切れました");

    welcome.click(cx, "update-download");

    wait_message(cx, welcome, READY);
    assert_eq!(backend.prepared(), 2);
}

#[gpui_kit::test]
fn a_failed_replacement_keeps_the_app_open_and_can_be_retried(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    *backend.replace_error.lock().unwrap() = Some("書き込めません");
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("note.txt", "one\n")]);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "note.txt");
    get_ready(cx, window);

    window.click(cx, "update-restart");

    wait_message(cx, window, "アップデートできません: 書き込めません");
    assert_eq!(
        buttons(cx, window),
        ["update-download", "update-close", "update-page"]
    );
    assert_eq!(backend.replaced().len(), 1);
    close_dialog(cx, window);
    window.input(cx, "x");
    wait_for(cx, "自動保存", |_| project.read("note.txt") == "xone\n");

    choose_check(cx, window);
    window.click(cx, "update-download");
    wait_message(cx, window, READY);
    window.click(cx, "update-restart");
    wait_for(cx, "差し替え直し", |_| backend.replaced().len() == 2);
    assert_quitting(cx, [window]);
}

#[gpui_kit::test]
fn closing_the_window_after_a_failed_replacement_returns_to_the_welcome_screen(
    cx: &mut TestAppContext,
) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    *backend.replace_error.lock().unwrap() = Some("書き込めません");
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("a.txt", "")]);
    let window = open_trusted(cx, &project.path);
    get_ready(cx, window);
    window.click(cx, "update-restart");
    wait_message(cx, window, "アップデートできません: 書き込めません");
    close_dialog(cx, window);

    // 終了が決まったことになっていれば、ウェルカム画面は出ない。
    window.press(cx, &secondary("w"));

    wait_for(cx, "ウェルカム画面", |cx| {
        welcome_window(cx).is_some()
    });
}

#[gpui_kit::test]
fn a_download_that_finishes_after_the_dialog_is_closed_is_announced(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    settle(cx);
    let project = Dir::with_files(&[("a.txt", "")]);
    let window = open_trusted(cx, &project.path);
    // 起動時の知らせは、閉じておく。
    window.click(cx, "notice-action");
    window.wait(cx, "update-download");
    wait_for(cx, "知らせが閉じるの", |cx| toasts(cx, window) == 0);

    // 用意を進めずに、押してすぐ閉じる。
    window.frame(cx, |window, cx| {
        window.click(element_id("update-download"), cx);
    });
    window.frame(cx, |window, cx| {
        window.click(element_id("update-close"), cx);
    });
    assert_eq!(backend.prepared(), 0, "まだ用意の途中");

    wait_for(cx, "用意ができた知らせ", |cx| {
        toasts(cx, window) == 1
    });
    assert!(!window.has(cx, "update-message"));
    window.click(cx, "notice-action");
    window.wait(cx, "update-restart");
    close_dialog(cx, window);
    // 一覧の番号は、届いた順。
    let row = notification(cx, window, 1).expect("一覧にも残る");
    assert!(
        row.contains("Taso Code 999.0.0 にアップデートする準備ができました。"),
        "{row:?}"
    );
}

#[gpui_kit::test]
fn a_download_that_finishes_while_the_dialog_is_open_is_not_announced(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::New);
    installed.start(cx, &backend);
    let project = Dir::with_files(&[("a.txt", "")]);
    let window = open_trusted(cx, &project.path);
    wait_for(cx, "起動時の知らせ", |cx| toasts(cx, window) == 1);

    get_ready(cx, window);

    let row = notification(cx, window, 1);
    assert_eq!(row, None, "ダイアログで見ていれば、知らせない");
}

fn saved(data: &Dir) -> Value {
    serde_json::from_str(&data.read("settings.json")).unwrap_or_default()
}

#[gpui_kit::test]
fn the_switch_in_the_settings_turns_the_automatic_check_off_and_on(cx: &mut TestAppContext) {
    let installed = Installed::new();
    let backend = FakeBackend::new(Latest::Current);
    installed.start(cx, &backend);
    let welcome = open_welcome(cx);
    let settings = open_settings(cx, welcome);
    assert!(cx.update(|cx| Settings::checks_for_updates(cx)));

    settings.click(cx, "update-check");
    wait_for(cx, "切ったことの保存", |_| {
        saved(&installed.data) == json!({"checkForUpdates": false})
    });
    assert!(!cx.update(|cx| Settings::checks_for_updates(cx)));

    settings.click(cx, "update-check");
    wait_for(cx, "既定に戻したことの保存", |_| {
        saved(&installed.data) == json!({})
    });
    assert!(cx.update(|cx| Settings::checks_for_updates(cx)));
}

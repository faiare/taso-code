//! アプリ全体を通すシナリオのテストと、その道具。
//!
//! `main` と同じ `app::init` で用意し、`windows` でウィンドウを開いて、クリック・キー・文字入力で
//! 操作する。確かめるのは画面（ID・ラベル）とディスク・`git` の結果。
//!
//! バックグラウンドの処理はテストの実行器が進めるが、ファイルの見張り・シェル・言語サーバーは
//! 別のスレッドやプロセスから届くので、固定の時間は待たず、[`wait_for`] で条件を待つ。

mod app_update;
mod bookmarks;
mod breadcrumbs;
mod call_hierarchy;
mod code_actions;
mod code_assist;
mod committing;
mod completion;
mod conflicts;
mod debugging;
mod dependencies;
mod docker;
mod editing;
mod excluding;
mod external_files;
mod file_types;
mod files;
mod git_actions;
mod github_changes;
mod github_create;
mod github_detail;
mod github_list;
mod github_trust;
mod go_to_places;
mod graphql_schemas;
mod idle;
mod indexes;
mod inlay_hints;
mod interactive_rebase;
mod line_changes;
mod local_history;
mod markdown;
mod name_colors;
mod nesting;
mod occurrences;
mod open_source_licenses;
mod partial_staging;
mod preview_tabs;
mod projects;
mod refactoring;
mod running;
mod searching;
mod sessions;
mod settings;
mod shortcuts;
mod splits;
mod structure;
mod tab_actions;
mod testing;
mod testing_in_containers;
mod todos;
mod tool_windows;
mod tools;
mod unsaved;
mod vim;

use std::fmt::Write as _;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ElementId, MouseButton, SharedString, TestAppContext,
    Window,
};
use sha2::{Digest as _, Sha256};

use crate::dependencies::registry;
use crate::github::client::{self as github_client, Failure};
use crate::lsp::ServerKind;
use crate::lsp::tests::OnlyServers;
use crate::terminal::Program;
use crate::test_wait::TIMEOUT;
use crate::{app, windows};

/// 1 回の待ちで進める、テストの時計。見張りのまとめ待ちや診断の問い合わせの待ちを進める。
const TICK: Duration = Duration::from_millis(50);

/// `key` に、macOS なら ⌘、ほかは Ctrl を付ける。
fn secondary(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

/// `main` と同じ手順でアプリを用意する。保存するものは `data_dir` に置く。
fn start(cx: &mut TestAppContext, data_dir: &Path) {
    start_with(cx, data_dir, Vec::new());
}

/// [`start`] と同じ。シェルには、環境変数 `env` も渡す。
fn start_with(cx: &mut TestAppContext, data_dir: &Path, env: Vec<(String, String)>) {
    start_using(cx, data_dir, env, app::init);
}

/// [`start_with`] と同じ。アプリは `init` で用意する。
fn start_using(
    cx: &mut TestAppContext,
    data_dir: &Path,
    env: Vec<(String, String)>,
    init: impl FnOnce(Option<PathBuf>, Program, &mut App),
) {
    // 見張り・シェル・言語サーバーは、GPUI の外のスレッドから起こされる。
    cx.executor().allow_parking();
    let data_dir = data_dir.to_path_buf();
    // 利用者のシェルの設定を読まない。
    let shell = Program {
        path: "/bin/sh".into(),
        arg0: "sh".into(),
        args: Vec::new(),
        env,
    };
    cx.update(|cx| {
        init(Some(data_dir), shell, cx);
        // 偽のサーバーを使うものだけ。
        cx.set_global(OnlyServers(&[
            ServerKind::Php,
            ServerKind::TypeScript,
            ServerKind::Json,
        ]));
        // 依存の版を、本物のレジストリに尋ねない。
        registry::init(Arc::new(|requests| vec![None; requests.len()]), cx);
        // 利用者の `gh` を動かさない。
        github_client::init(Arc::new(|_, _| Err(Failure::NotInstalled)), cx);
        // ダイアログなどの動きは実時間で進むので、止めて位置を固定する。
        cx.set_reduce_motion(true);
    });
}

/// `done` が成り立つまで、バックグラウンドの処理とテストの時計を進めながら待つ。
#[track_caller]
fn wait_for(
    cx: &mut TestAppContext,
    what: &str,
    mut done: impl FnMut(&mut TestAppContext) -> bool,
) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what}を待ちきれません。画面のラベル:\n{}",
            screen_labels(cx)
        );
        cx.executor().advance_clock(TICK);
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// すべてのウィンドウの、画面にある要素のラベル。
fn screen_labels(cx: &mut TestAppContext) -> String {
    let mut text = String::new();
    for (ix, handle) in cx.windows().into_iter().enumerate() {
        let labels = cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window
                .elements()
                .iter()
                .filter_map(|element| element.label().map(str::to_owned))
                .collect::<Vec<_>>()
        });
        let _ = writeln!(text, "ウィンドウ {ix}: {labels:?}");
    }
    text
}

fn element_id(id: &str) -> ElementId {
    ElementId::Name(SharedString::from(id.to_owned()))
}

/// 操作するウィンドウ。
#[derive(Clone, Copy, PartialEq)]
struct Win(AnyWindowHandle);

impl Win {
    /// 描き直してから `f` を行う。
    fn frame<R>(self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.update_window(self.0, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .expect("window is open")
    }

    fn is_open(self, cx: &mut TestAppContext) -> bool {
        cx.windows().contains(&self.0)
    }

    fn has(self, cx: &mut TestAppContext, id: &str) -> bool {
        self.frame(cx, |window, _| window.try_find(element_id(id)).is_some())
    }

    /// ダイアログのボタン `button` が消え、フォーカスが戻るまで待つ。閉じる動きが終わるまで
    /// どこにもフォーカスがないので、その間に打ったキーは届かない。
    #[track_caller]
    fn wait_dialog_closed(self, cx: &mut TestAppContext, button: &str) {
        wait_for(cx, "ダイアログが閉じるの", |cx| {
            !self.has(cx, button) && self.frame(cx, |window, cx| window.focused(cx).is_some())
        });
    }

    /// `id` の要素のラベル。要素がなければ `None`。
    fn label(self, cx: &mut TestAppContext, id: &str) -> Option<String> {
        self.frame(cx, |window, _| {
            window
                .try_find(element_id(id))
                .and_then(|element| element.label().map(str::to_owned))
        })
    }

    fn has_label(self, cx: &mut TestAppContext, label: &str) -> bool {
        self.frame(cx, |window, _| !window.find_all_by_label(label).is_empty())
    }

    #[track_caller]
    fn wait(self, cx: &mut TestAppContext, id: &str) {
        wait_for(cx, &format!("「{id}」"), |cx| self.has(cx, id));
    }

    #[track_caller]
    fn wait_gone(self, cx: &mut TestAppContext, id: &str) {
        wait_for(cx, &format!("「{id}」が消えるの"), |cx| {
            !self.has(cx, id)
        });
    }

    #[track_caller]
    fn wait_label(self, cx: &mut TestAppContext, id: &str, label: &str) {
        wait_for(
            cx,
            &format!("「{id}」のラベルが「{label}」になるの"),
            |cx| self.label(cx, id).as_deref() == Some(label),
        );
    }

    #[track_caller]
    fn wait_for_label(self, cx: &mut TestAppContext, label: &str) {
        wait_for(cx, &format!("ラベル「{label}」"), |cx| {
            self.has_label(cx, label)
        });
    }

    /// `id` の要素が出るのを待ってクリックする。
    #[track_caller]
    fn click(self, cx: &mut TestAppContext, id: &str) {
        self.wait(cx, id);
        self.frame(cx, |window, cx| window.click(element_id(id), cx));
        cx.run_until_parked();
    }

    #[track_caller]
    fn double_click(self, cx: &mut TestAppContext, id: &str) {
        self.wait(cx, id);
        self.frame(cx, |window, cx| window.double_click(element_id(id), cx));
        cx.run_until_parked();
    }

    fn press(self, cx: &mut TestAppContext, key: &str) {
        self.frame(cx, |window, cx| window.press(key, cx));
        cx.run_until_parked();
    }

    fn input(self, cx: &mut TestAppContext, text: &str) {
        self.frame(cx, |window, cx| window.input(text, cx));
        cx.run_until_parked();
    }

    /// ツールウィンドウ `key` のストリップのアイコンが押された状態か。
    fn tool_open(self, cx: &mut TestAppContext, key: &'static str) -> bool {
        self.frame(cx, |window, _| {
            window.within(key).find("toggle").checked() == Some(true)
        })
    }

    fn toggle_tool(self, cx: &mut TestAppContext, key: &'static str) {
        self.frame(cx, |window, cx| window.within(key).click("toggle", cx));
        cx.run_until_parked();
    }

    /// OS の閉じるボタンを押したことにする。そのまま閉じてよいかを返す（閉じるのは OS）。
    fn request_close(self, cx: &mut TestAppContext) -> bool {
        let should_close = gpui_kit::VisualTestContext::from_window(self.0, cx).simulate_close();
        cx.run_until_parked();
        should_close
    }

    /// フォーカスのあるエディタの中身。エディタにフォーカスがなければ `None`。
    fn editor_text(self, cx: &mut TestAppContext) -> Option<String> {
        self.frame(cx, |window, cx| match window.focused_input(cx) {
            Some(AnyInputState::Editor(state)) => Some(state.read(cx).value().to_string()),
            _ => None,
        })
    }

    #[track_caller]
    fn wait_editor(self, cx: &mut TestAppContext, text: &str) {
        wait_for(
            cx,
            &format!("エディタの中身が {text:?} になるの"),
            |cx| self.editor_text(cx).as_deref() == Some(text),
        );
    }
}

/// ウェルカム画面（「開く…」のボタンがある）。
fn welcome_window(cx: &mut TestAppContext) -> Option<Win> {
    cx.windows()
        .into_iter()
        .map(Win)
        .find(|window| window.has(cx, "open-project"))
}

#[track_caller]
fn open_welcome(cx: &mut TestAppContext) -> Win {
    cx.update(windows::open_welcome);
    wait_for(cx, "ウェルカム画面", |cx| {
        welcome_window(cx).is_some()
    });
    welcome_window(cx).expect("welcome window")
}

/// `window` のプロジェクトのビュー。
fn workbench(
    cx: &mut TestAppContext,
    window: Win,
) -> Option<gpui_kit::Entity<crate::workbench::Workbench>> {
    cx.update(|cx| {
        let root = window
            .0
            .downcast::<gpui_kit::base::Root>()?
            .entity(cx)
            .ok()?;
        root.read(cx).view().clone().downcast().ok()
    })
}

/// `window` のプロジェクトの GitHub の状態。
fn github(cx: &mut TestAppContext, window: Win) -> Option<gpui_kit::Entity<crate::github::Github>> {
    let workbench = workbench(cx, window)?;
    cx.update(|cx| workbench.read(cx).github().cloned())
}

/// `before` のほかに開いた、プロジェクトのウィンドウを待つ。ウェルカム画面が閉じるのも待つ。
#[track_caller]
fn wait_for_project_window(cx: &mut TestAppContext, before: &[AnyWindowHandle]) -> Win {
    wait_for(cx, "プロジェクトのウィンドウ", |cx| {
        welcome_window(cx).is_none() && cx.windows().iter().any(|w| !before.contains(w))
    });
    let window = cx.windows().into_iter().find(|w| !before.contains(w));
    Win(window.expect("project window"))
}

/// `root` を開き、信頼のダイアログで信頼する。
#[track_caller]
fn open_trusted(cx: &mut TestAppContext, root: &Path) -> Win {
    let before = cx.windows();
    let before: Vec<_> = before
        .into_iter()
        .filter(|window| !Win(*window).has(cx, "open-project"))
        .collect();
    cx.update(|cx| windows::open_project(root, cx))
        .expect("open project");
    let window = wait_for_project_window(cx, &before);
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    window
}

/// 開いている信頼のダイアログを「制限モードで開く」で閉じる。
#[track_caller]
fn keep_restricted(cx: &mut TestAppContext, window: Win) {
    window.wait_for_label(cx, "制限モードで開く");
    window.frame(cx, |window, cx| {
        use gpui_kit::test::TestEventExt as _;
        let cancel = window.find_by_label("制限モードで開く").bounds().center();
        window.pointer_down(cancel, MouseButton::Left, cx);
        window.pointer_up(cancel, MouseButton::Left, cx);
    });
    window.wait_dialog_closed(cx, "ok");
}

/// テストの間だけのディレクトリ。パスは、アプリが使う正規化したもの。
struct Dir {
    /// 消えないよう持っておく。
    _temp: tempfile::TempDir,
    path: PathBuf,
}

impl Dir {
    fn new(temp: tempfile::TempDir) -> Self {
        // macOS の一時ディレクトリはシンボリックリンクの先にある。
        let path = temp.path().canonicalize().expect("canonicalize");
        Self { _temp: temp, path }
    }

    fn empty() -> Self {
        Self::new(tempfile::tempdir().expect("tempdir"))
    }

    /// `files`（名前と中身）を置いたディレクトリ。
    fn with_files(files: &[(&str, &str)]) -> Self {
        let dir = Self::empty();
        for (name, contents) in files {
            dir.write(name, contents);
        }
        dir
    }

    /// `files` をコミットしたリポジトリ。
    fn repository(files: &[(&str, &str)]) -> Self {
        use crate::git::test_repo::{git, init};
        let dir = Self::new(init());
        // アプリが呼ぶ `git` は利用者の設定も読むので、結果を変える項目はここで打ち消す。
        for (key, value) in [
            ("core.excludesFile", "/dev/null"),
            ("core.hooksPath", "/dev/null"),
            ("core.autocrlf", "false"),
            ("core.fsmonitor", "false"),
        ] {
            git(&dir.path, &["config", key, value]);
        }
        if !files.is_empty() {
            for (name, contents) in files {
                dir.write(name, contents);
                git(&dir.path, &["add", name]);
            }
            git(&dir.path, &["commit", "-q", "-m", "Add files"]);
        }
        dir
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }

    /// `name` の、画面の行の ID。
    fn row(&self, name: &str) -> String {
        self.join(name).display().to_string()
    }

    /// `name` のタブの閉じるボタンの ID。
    fn tab(&self, name: &str) -> String {
        format!("close:{}", self.join(name).display())
    }

    fn write(&self, name: &str, contents: &str) {
        let path = self.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create dir");
        }
        fs::write(path, contents).expect("write file");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.join(name)).unwrap_or_default()
    }
}

/// `project` の外部ファイル `name` の、仕様どおりの置き場所。
fn placed(data: &Dir, project: &Dir, name: &str) -> PathBuf {
    let mut hash = String::new();
    for byte in Sha256::digest(project.path.as_os_str().as_bytes()) {
        let _ = write!(hash, "{byte:02x}");
    }
    data.path
        .join("external-files")
        .join(hash)
        .join("files")
        .join(name)
}

/// ツリーでファイルをダブルクリックで開き、フォーカスの移ったエディタに中身が出るまで待つ。
#[track_caller]
fn open_file(cx: &mut TestAppContext, window: Win, dir: &Dir, name: &str) {
    window.double_click(cx, &dir.row(name));
    window.wait(cx, &dir.tab(name));
    window.wait_editor(cx, &dir.read(name));
}

/// ファイルの見張りが始まったことを、目印のファイルがツリーに出ることで確かめる。
/// 見張りは始まる前の変更を知らせないので、出るまで書き直す。
#[track_caller]
fn wait_for_watcher(cx: &mut TestAppContext, window: Win, dir: &Dir) {
    const CANARY: &str = "zz-canary.txt";
    // 最初の一覧の読み込みで目印が出ないよう、読み終わってから置く。
    window.wait(cx, &dir.path.display().to_string());
    let row = dir.row(CANARY);
    let mut written: Option<Instant> = None;
    let mut count = 0;
    wait_for(cx, "ファイルの見張り", |cx| {
        if written.is_none_or(|at| at.elapsed() > Duration::from_millis(200)) {
            count += 1;
            dir.write(CANARY, &count.to_string());
            written = Some(Instant::now());
        }
        window.has(cx, &row)
    });
    fs::remove_file(dir.join(CANARY)).expect("remove canary");
    window.wait_gone(cx, &row);
}

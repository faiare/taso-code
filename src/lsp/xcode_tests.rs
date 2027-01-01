//! Xcode のプロジェクトで `buildServer.json` を作る案内の流れを、偽の xcode-build-server と
//! sourcekit-lsp を通して確かめるテスト。

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{Subscription, TestAppContext};
use serde_json::json;

use super::LanguageServers;
use super::multi_server_tests::{Fixture, OPEN, Seen, Session, opened, script};
use super::tests::{logged, open_window, wait_until};
use crate::notifications::{Notice, NoticeAction};

const MISSING: &str = "xcode-build-server が見つかりません";
const OFFER: &str = "buildServer.json を生成しますか？";
const GENERATED: &str = "buildServer.json を生成しました";
const FAILED: &str = "buildServer.json を生成できません";
const STALE: &str = "buildServer.json を作り直しますか？";

// 生成した後に見せるファイルのエディタは、開いたタブと同じく持ち続ける（捨てると、閉じたのと同じ）。

/// 成功する xcode-build-server の本体。
const WRITE: &str = "echo '{}' > buildServer.json";

/// 自分と、渡されたプロジェクトの場所を書く xcode-build-server の本体。
const WRITE_CURRENT: &str = r#"printf '{"name":"xcode build server","kind":"xcode","argv":["%s"],"workspace":"%s/project.xcworkspace"}' "$0" "$3" > buildServer.json"#;

/// 偽の sourcekit-lsp を置いた、Xcode のプロジェクト。
struct Xcode {
    fixture: Fixture,
    server_log: PathBuf,
}

impl Xcode {
    fn new(containers: &[&str]) -> Self {
        let fixture = Fixture::empty();
        for container in containers {
            fs::create_dir_all(fixture.root.join(container)).unwrap();
        }
        let server_log = fixture.root.join("sourcekit.log");
        script(&fixture.bin.join("sourcekit-lsp"), &server_log, &json!({}));
        Self {
            fixture,
            server_log,
        }
    }

    /// 偽の xcode-build-server を置く。カレントディレクトリと引数を 1 行ずつ記録してから、
    /// `body` を実行する。`PATH` は偽物の場所だけなので、外部コマンドは絶対パスで呼ぶ。
    fn install_tool(&self, body: &str) {
        let tool = self.fixture.bin.join("xcode-build-server");
        let text = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$(pwd -P)\" \"$@\" >> '{}'\n{body}\n",
            self.record().display()
        );
        fs::write(&tool, text).unwrap();
        fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// 道具もプロジェクトも、書かれた場所になくなった `buildServer.json` を置く。
    fn write_stale_settings(&self) {
        let text = json!({
            "name": "xcode build server",
            "kind": "xcode",
            "argv": ["/no/such/place/xcode-build-server"],
            "workspace": "/no/such/place/App.xcodeproj/project.xcworkspace",
            "scheme": "My Scheme",
            "skip_validate_bin": true,
        });
        fs::write(self.path("buildServer.json"), text.to_string()).unwrap();
    }

    fn record(&self) -> PathBuf {
        self.fixture.bin.join("record")
    }

    /// xcode-build-server が記録した行。1 回の実行で 4 行。
    fn runs(&self) -> Vec<String> {
        fs::read_to_string(self.record())
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn path(&self, path: &str) -> PathBuf {
        self.fixture.root.join(path)
    }

    fn start(&self, cx: &mut TestAppContext) -> (Session, Buttons, Subscription) {
        let session = self.fixture.start(cx);
        let buttons = Buttons::default();
        let subscription = cx.update(|cx| {
            let buttons = buttons.clone();
            cx.subscribe(&session.servers, move |_, notice: &Notice, _| {
                if let Some(button) = notice.button() {
                    buttons.0.borrow_mut().push(button);
                }
            })
        });
        (session, buttons, subscription)
    }
}

/// 知らせに付いていたボタン（出た順）。
#[derive(Clone, Default)]
pub(super) struct Buttons(pub(super) Rc<RefCell<Vec<NoticeAction>>>);

impl Buttons {
    pub(super) fn press_last(&self, cx: &mut TestAppContext) {
        let button = self.0.borrow().last().cloned().expect("ボタンがない");
        cx.update(|cx| button.run(cx));
        cx.run_until_parked();
    }
}

/// 題が `title` の知らせの数。
fn count(session: &Session, title: &str) -> usize {
    session
        .count(|seen| matches!(seen, Seen::Notice(text) if text.starts_with(&format!("{title}: "))))
}

fn sorted_opened(log: &Path) -> Vec<String> {
    let mut names = opened(log);
    names.sort();
    names
}

#[gpui_kit::test]
async fn a_missing_generator_is_reported_once_and_is_looked_for_again(cx: &mut TestAppContext) {
    let project = Xcode::new(&["App.xcodeproj"]);
    let window = open_window(cx).await;
    let (session, buttons, _subscription) = project.start(cx);
    let _a = session.open(cx, window, &project.path("a.swift"), "let a = 1\n");
    wait_until(cx, |_| count(&session, MISSING) == 1);
    let _b = session.open(cx, window, &project.path("b.swift"), "let b = 1\n");
    cx.run_until_parked();

    assert_eq!(session.events.borrow().len(), 1);
    assert_eq!(buttons.0.borrow().len(), 1);
    assert!(format!("{:?}", buttons.0.borrow()[0]).contains("GitHub を開く"));
    buttons.press_last(cx);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/SolaWing/xcode-build-server")
    );

    // 後から入れれば、次のファイルで生成を尋ね、それまでに開いたファイルもサーバーに見せる。
    project.install_tool(WRITE);
    let _c = session.open(cx, window, &project.path("c.swift"), "let c = 1\n");
    wait_until(cx, |_| count(&session, OFFER) == 1);
    buttons.press_last(cx);
    wait_until(cx, |_| opened(&project.server_log).len() == 3);

    assert_eq!(
        sorted_opened(&project.server_log),
        ["a.swift", "b.swift", "c.swift"]
    );
}

#[gpui_kit::test]
async fn pressing_generate_runs_the_generator_once_and_shows_the_files_still_open(
    cx: &mut TestAppContext,
) {
    let project = Xcode::new(&["My App.xcodeproj"]);
    project.install_tool(WRITE);
    let window = open_window(cx).await;
    let (session, buttons, _subscription) = project.start(cx);
    let _a = session.open(cx, window, &project.path("a.swift"), "let a = 1\n");
    let closed = session.open(cx, window, &project.path("closed.swift"), "let b = 1\n");
    wait_until(cx, |_| count(&session, OFFER) == 1);
    cx.run_until_parked();

    // 尋ねるのは 1 度だけで、押すまでは何も実行しない。
    assert_eq!(session.events.borrow().len(), 1);
    assert!(format!("{:?}", buttons.0.borrow()[0]).contains("生成する"));
    assert_eq!(project.runs(), [] as [String; 0]);
    assert!(!project.path("buildServer.json").exists());

    // テストの実行器は、バックグラウンドの処理をこのスレッドで進めるので、同じ更新の中で
    // 続けて操作すると、生成中の操作になる。
    let button = buttons.0.borrow()[0].clone();
    cx.update(|cx| {
        button.run(cx);
        button.run(cx);
        session
            .servers
            .update(cx, |servers, cx| servers.close_document(&closed, cx));
    });
    wait_until(cx, |_| {
        count(&session, GENERATED) == 1 && !opened(&project.server_log).is_empty()
    });
    buttons.press_last(cx);
    // 生成した後に開いたファイルは、そのまま見せる。
    let _later = session.open(cx, window, &project.path("later.swift"), "let c = 1\n");
    wait_until(cx, |_| opened(&project.server_log).len() >= 2);

    assert_eq!(
        sorted_opened(&project.server_log),
        ["a.swift", "later.swift"]
    );
    let root = project.fixture.root.display().to_string();
    assert_eq!(
        project.runs(),
        [
            root.clone(),
            "config".to_owned(),
            "-project".to_owned(),
            format!("{root}/My App.xcodeproj"),
        ]
    );
    assert_eq!(count(&session, OFFER), 1);
    assert_eq!(count(&session, GENERATED), 1);
    assert_eq!(count(&session, FAILED), 0);
}

#[gpui_kit::test]
async fn each_project_is_offered_and_generated_in_its_own_directory(cx: &mut TestAppContext) {
    let project = Xcode::new(&[
        "App.xcodeproj",
        "sub/Inner.xcodeproj",
        "sub/Inner.xcworkspace",
    ]);
    project.install_tool(WRITE);
    let window = open_window(cx).await;
    let (session, buttons, _subscription) = project.start(cx);
    let _sub_a = session.open(cx, window, &project.path("sub/a.swift"), "let a = 1\n");
    wait_until(cx, |_| count(&session, OFFER) == 1);
    let _b = session.open(cx, window, &project.path("b.swift"), "let b = 1\n");
    wait_until(cx, |_| count(&session, OFFER) == 2);

    // 先に尋ねた、内側のプロジェクトのボタンを押す。
    let inner = buttons.0.borrow()[0].clone();
    cx.update(|cx| inner.run(cx));
    wait_until(cx, |_| !opened(&project.server_log).is_empty());

    let sub = project.path("sub").display().to_string();
    assert_eq!(
        project.runs(),
        [
            sub.clone(),
            "config".to_owned(),
            "-workspace".to_owned(),
            format!("{sub}/Inner.xcworkspace"),
        ]
    );
    // ほかのプロジェクトのファイルは、まだ見せない。
    assert_eq!(opened(&project.server_log), ["a.swift"]);
}

#[gpui_kit::test]
async fn a_failed_generation_is_reported_with_its_reason_and_can_be_retried(
    cx: &mut TestAppContext,
) {
    let project = Xcode::new(&["App.xcodeproj"]);
    project
        .install_tool("echo 'xcodebuild: error: no scheme' >&2\necho 'RuntimeError' >&2\nexit 1");
    let window = open_window(cx).await;
    let (session, buttons, _subscription) = project.start(cx);
    let _a = session.open(cx, window, &project.path("a.swift"), "let a = 1\n");
    wait_until(cx, |_| count(&session, OFFER) == 1);
    buttons.press_last(cx);
    wait_until(cx, |_| count(&session, FAILED) == 1);
    assert_eq!(
        session.events.borrow().last(),
        Some(&Seen::Notice(format!(
            "{FAILED}: xcodebuild: error: no scheme"
        )))
    );

    // 成功の終了コードでも、ファイルがなければ失敗。失敗の知らせのボタンでやり直す。
    project.install_tool("exit 0");
    buttons.press_last(cx);
    wait_until(cx, |_| count(&session, FAILED) == 2);
    assert_eq!(
        session.events.borrow().last(),
        Some(&Seen::Notice(format!(
            "{FAILED}: buildServer.json が作られませんでした"
        )))
    );
    assert_eq!(opened(&project.server_log), [] as [String; 0]);

    project.install_tool(WRITE);
    buttons.press_last(cx);
    wait_until(cx, |_| !opened(&project.server_log).is_empty());

    assert_eq!(opened(&project.server_log), ["a.swift"]);
    assert_eq!(project.runs().len(), 12);
    assert_eq!(count(&session, GENERATED), 1);
    assert!(
        format!("{:?}", session.shown.borrow()).contains("生成する"),
        "失敗の知らせにもボタンがある"
    );
}

#[gpui_kit::test]
async fn the_button_does_nothing_after_the_editors_are_detached(cx: &mut TestAppContext) {
    let project = Xcode::new(&["App.xcodeproj"]);
    project.install_tool(WRITE);
    let window = open_window(cx).await;
    let (session, buttons, _subscription) = project.start(cx);
    let _a = session.open(cx, window, &project.path("a.swift"), "let a = 1\n");
    wait_until(cx, |_| count(&session, OFFER) == 1);
    cx.update(|cx| {
        session.servers.update(cx, LanguageServers::detach_editors);
    });
    buttons.press_last(cx);

    // 押した時点で何もしないので、「生成しています」も出ない。
    assert_eq!(session.events.borrow().len(), 1);
    assert_eq!(project.runs(), [] as [String; 0]);
}

#[gpui_kit::test]
async fn nothing_is_offered_where_it_is_not_needed_or_cannot_be_decided(cx: &mut TestAppContext) {
    let project = Xcode::new(&[
        "two/A.xcodeproj",
        "two/B.xcodeproj",
        "built/App.xcodeproj",
        "app/App.xcodeproj",
    ]);
    fs::write(project.path("built/compile_commands.json"), "[]").unwrap();
    project.install_tool(WRITE);
    let window = open_window(cx).await;
    let (session, _buttons, _subscription) = project.start(cx);
    for file in [
        "two/a.swift",
        "built/b.swift",
        "no_project.swift",
        "app/c.txt",
        "app/e.swiftinterface",
    ] {
        session.open(cx, window, &project.path(file), "let a = 1\n");
    }
    cx.run_until_parked();
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);

    // 同じ条件で、要るプロジェクトには尋ねる。
    session.open(cx, window, &project.path("app/d.swift"), "let d = 1\n");
    wait_until(cx, |_| count(&session, OFFER) == 1);
    assert_eq!(session.events.borrow().len(), 1);
}

#[gpui_kit::test]
async fn a_stale_build_server_file_is_regenerated_and_sourcekit_lsp_is_restarted(
    cx: &mut TestAppContext,
) {
    let project = Xcode::new(&["App.xcodeproj"]);
    project.write_stale_settings();
    // 成功の終了コードでも、古いままなら失敗。
    project.install_tool("exit 0");
    let window = open_window(cx).await;
    let (session, buttons, _subscription) = project.start(cx);
    let _a = session.open(cx, window, &project.path("a.swift"), "let a = 1\n");
    wait_until(cx, |_| {
        count(&session, STALE) == 1 && opened(&project.server_log).len() == 1
    });
    let _b = session.open(cx, window, &project.path("b.swift"), "let b = 1\n");
    wait_until(cx, |_| opened(&project.server_log).len() == 2);

    // 尋ねるのは 1 度だけで、押すまでは何も実行しない。
    assert_eq!(session.events.borrow().len(), 1);
    assert!(format!("{:?}", buttons.0.borrow()[0]).contains("作り直す"));
    assert_eq!(project.runs(), [] as [String; 0]);

    buttons.press_last(cx);
    wait_until(cx, |_| count(&session, FAILED) == 1);
    assert_eq!(logged(&project.server_log, "initialize").len(), 1);
    assert_eq!(opened(&project.server_log).len(), 2);
    assert!(format!("{:?}", buttons.0.borrow().last()).contains("作り直す"));

    project.install_tool(WRITE_CURRENT);
    buttons.press_last(cx);
    wait_until(cx, |_| opened(&project.server_log).len() == 4);

    assert_eq!(logged(&project.server_log, "initialize").len(), 2);
    assert_eq!(logged(&project.server_log, OPEN).len(), 4);
    assert_eq!(
        sorted_opened(&project.server_log),
        ["a.swift", "a.swift", "b.swift", "b.swift"]
    );
    let root = project.fixture.root.display().to_string();
    let run = [
        root.clone(),
        "config".to_owned(),
        "-project".to_owned(),
        format!("{root}/App.xcodeproj"),
        "-scheme".to_owned(),
        "My Scheme".to_owned(),
        "--skip-validate-bin".to_owned(),
    ];
    assert_eq!(project.runs(), [run.clone(), run].concat());
    assert_eq!(count(&session, GENERATED), 1);

    // 作り直したものは古くないので、次のファイルでは尋ねない。
    let _c = session.open(cx, window, &project.path("c.swift"), "let c = 1\n");
    wait_until(cx, |_| opened(&project.server_log).len() == 5);
    assert_eq!(count(&session, STALE), 1);
}

#[gpui_kit::test]
async fn a_stale_build_server_file_without_the_generator_only_reports_that_it_is_missing(
    cx: &mut TestAppContext,
) {
    let project = Xcode::new(&["App.xcodeproj"]);
    project.write_stale_settings();
    let window = open_window(cx).await;
    let (session, _buttons, _subscription) = project.start(cx);
    let _a = session.open(cx, window, &project.path("a.swift"), "let a = 1\n");
    wait_until(cx, |_| {
        count(&session, MISSING) == 1 && opened(&project.server_log) == ["a.swift"]
    });

    assert_eq!(session.events.borrow().len(), 1);
}

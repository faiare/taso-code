//! プロジェクトを開いたまま `node_modules/typescript` が入れ替わったときの、サーバーの切り替えと
//! 起動し直しを、偽のサーバーを通して確かめるテスト。
//!
//! vtsls と Vue のサーバーは、`PATH` の代わりのディレクトリに置いた偽の `node` で、インストール先の
//! 偽のサーバーを動かす。TypeScript 7 の `tsc` は、プロジェクトの `node_modules` に偽のサーバーを置く。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use serde_json::{Value, json};

use super::multi_server_tests::{
    Fixture, OPEN, Seen, Session, arguments_file, opened, preparing, script,
};
use super::tests::{OnlyServers, logged, open_window, wait_until};
use super::vue_tests::install_vue_servers;
use super::{LanguageServers, Package, RESTART_DELAY, ServerKind};
use crate::file_watcher::FileChanges;

const CHANGE: &str = "textDocument/didChange";

const LEGACY: &str = "5.9.3";
const NATIVE: &str = "7.1.2";

const SOURCE: &str = "let a = 1;\n";

/// TypeScript を入れ替えるプロジェクト。
pub(super) struct Project {
    pub(super) fixture: Fixture,
    /// `vue` に依存しないプロジェクトで使う vtsls のログ。Vue のプロジェクトでは、Vue 用 vtsls の
    /// ログ。
    pub(super) vtsls_log: PathBuf,
    pub(super) tsc_log: PathBuf,
}

/// 実行できるファイルを置く。
fn write_program(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// TypeScript と、それを見せるサーバーだけを使う。
fn only_typescript(cx: &mut TestAppContext) {
    let only = OnlyServers(&[
        ServerKind::Vue,
        ServerKind::VueTypeScript,
        ServerKind::TypeScript,
    ]);
    cx.update(|cx| cx.set_global(only));
}

impl Project {
    /// TypeScript も vtsls もない、`node` だけがあるプロジェクト。
    pub(super) fn empty() -> Self {
        let fixture = Fixture::empty();
        write_program(&fixture.bin.join("node"), "#!/bin/sh\nexec \"$@\"\n");
        let vtsls_log = fixture.root.join("vtsls.log");
        let tsc_log = fixture.root.join("tsc.log");
        Self {
            fixture,
            vtsls_log,
            tsc_log,
        }
    }

    /// TypeScript 6 以前が入り、ふるまいが `config` の vtsls をインストールしたプロジェクト。
    fn legacy(config: &Value) -> Self {
        let project = Self::empty();
        project.install_vtsls(config);
        project.install_typescript(LEGACY);
        project
    }

    /// TypeScript 6 以前の入った、`vue` に依存するプロジェクト。
    fn legacy_vue() -> Self {
        let mut project = Self::empty();
        write(
            &project.path("package.json"),
            r#"{"dependencies":{"vue":"^3.5.0"}}"#,
        );
        let (_, vtsls_log) = install_vue_servers(&project.fixture, &json!({}), &json!({}));
        project.vtsls_log = vtsls_log;
        project.install_typescript(LEGACY);
        project
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.fixture.root.join(name)
    }

    pub(super) fn install_vtsls(&self, config: &Value) {
        let program = self.fixture.installed_file(
            Package::Vtsls,
            "vtsls",
            "node_modules/@vtsls/language-server/bin/vtsls.js",
        );
        script(&program, &self.vtsls_log, config);
    }

    /// `npm install` のように、`node_modules` の TypeScript を `version` にする。7 以降は、
    /// OS ごとのパッケージの `tsc` として偽のサーバーも置く。
    pub(super) fn install_typescript(&self, version: &str) {
        write(
            &self.path("node_modules/typescript/package.json"),
            &format!(r#"{{"name":"typescript","version":"{version}"}}"#),
        );
        if !version.starts_with("7.") {
            return;
        }
        let tsc = self.tsc();
        // 版を上げても中身は同じなので、書き直さない。起動し直すときに実行するファイルを、
        // 書き込みで開かないようにする。
        if !tsc.exists() {
            script(&tsc, &self.tsc_log, &json!({}));
        }
    }

    /// `node_modules` に置く `tsc`。
    pub(super) fn tsc(&self) -> PathBuf {
        let platform = match std::env::consts::OS {
            "macos" => "darwin",
            _ => "linux",
        };
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            _ => "x64",
        };
        self.path(&format!(
            "node_modules/@typescript/typescript-{platform}-{arch}/lib/tsc"
        ))
    }

    /// TypeScript を入れ替えた後に、見張りが届ける知らせ。
    fn typescript_changes(&self) -> FileChanges {
        FileChanges::of([self.path("node_modules/typescript/package.json")])
    }

    /// TypeScript を `version` に入れ替えて知らせ、変更が落ち着くまで時計を進める。
    pub(super) fn replace_typescript(
        &self,
        cx: &mut TestAppContext,
        session: &Session,
        version: &str,
    ) {
        self.install_typescript(version);
        session.files_changed(cx, &self.typescript_changes());
        settle(cx);
    }

    /// `name` を開き、`log` のサーバーに見せるまで待つ。
    fn open_and_wait(
        &self,
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        session: &Session,
        name: &str,
        log: &Path,
    ) -> Entity<EditorState> {
        let editor = session.open(cx, window, &self.path(name), SOURCE);
        wait_until(cx, |_| {
            opened(log).iter().any(|opened| name.ends_with(opened))
        });
        editor
    }
}

pub(super) fn advance(cx: &mut TestAppContext, duration: Duration) {
    cx.executor().advance_clock(duration);
    cx.run_until_parked();
}

/// 変更が落ち着いて、調べ直し終わるまで時計を進める。
pub(super) fn settle(cx: &mut TestAppContext) {
    advance(cx, RESTART_DELAY + Duration::from_millis(100));
}

pub(super) fn insert(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    text: &'static str,
) {
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| editor.insert(text, window, cx));
    })
    .unwrap();
}

/// `editor` の編集が `log` のサーバーに届くことを確かめる。起動し直したサーバーや、見せるのを
/// やめたサーバーには届かない。
fn assert_still_served(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    log: &Path,
) {
    let before = logged(log, CHANGE).len();
    insert(cx, window, editor, "// ");
    wait_until(cx, |_| logged(log, CHANGE).len() > before);
    assert_eq!(logged(log, "initialize").len(), 1);
    assert_eq!(logged(log, "exit"), [] as [Value; 0]);
}

/// `log` のサーバーの起動し直しが 1 回だけかを確かめる。さらに時計を進め、同じ版のままの
/// 知らせをもう一度届けても、起動し直さない。
fn assert_restarted_only_once(
    cx: &mut TestAppContext,
    project: &Project,
    session: &Session,
    log: &Path,
) {
    wait_until(cx, |_| !logged(log, "exit").is_empty());
    settle(cx);
    session.files_changed(cx, &project.typescript_changes());
    settle(cx);
    // 一緒に使うほかのサーバー（Vue など）は、まだ最初の起動の途中のことがある。
    wait_until(cx, |cx| preparing(cx, session).is_empty());
    assert_eq!(logged(log, "initialize").len(), 2);
    assert_eq!(logged(log, "exit").len(), 1);
}

#[gpui_kit::test]
async fn upgrading_to_typescript_7_moves_the_unsaved_text_from_vtsls_to_tsc(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let editor = project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);
    insert(cx, window, &editor, "// unsaved\n");
    let text = cx.update(|cx| editor.read(cx).text().to_string());
    assert_ne!(text, SOURCE);

    project.replace_typescript(cx, &session, NATIVE);

    wait_until(cx, |_| {
        !logged(&project.vtsls_log, "exit").is_empty() && !opened(&project.tsc_log).is_empty()
    });
    let shown = logged(&project.tsc_log, OPEN);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["params"]["textDocument"]["text"], text);
    assert_eq!(
        fs::read_to_string(arguments_file(&project.tsc_log)).unwrap(),
        "--lsp\n--stdio\n"
    );
}

#[gpui_kit::test]
async fn downgrading_from_typescript_7_switches_from_tsc_to_vtsls(cx: &mut TestAppContext) {
    only_typescript(cx);
    let project = Project::empty();
    project.install_vtsls(&json!({}));
    project.install_typescript(NATIVE);
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    project.open_and_wait(cx, window, &session, "src/main.ts", &project.tsc_log);

    project.replace_typescript(cx, &session, LEGACY);

    wait_until(cx, |_| {
        !logged(&project.tsc_log, "exit").is_empty() && !opened(&project.vtsls_log).is_empty()
    });
    assert_eq!(opened(&project.vtsls_log), ["main.ts"]);
}

#[gpui_kit::test]
async fn a_change_notice_that_asks_for_a_rescan_also_switches_the_server(cx: &mut TestAppContext) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);
    project.install_typescript(NATIVE);
    let changes = FileChanges::of((0..2_100).map(|n| project.path(&format!("dist/{n}.js"))));
    assert!(changes.needs_rescan());
    assert_eq!(changes.paths().len(), 0);

    session.files_changed(cx, &changes);
    settle(cx);

    wait_until(cx, |_| opened(&project.tsc_log) == ["main.ts"]);
}

#[gpui_kit::test]
async fn the_server_is_switched_only_after_the_last_change_has_settled(cx: &mut TestAppContext) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);
    project.install_typescript(NATIVE);
    let most_of_the_delay = RESTART_DELAY.mul_f32(0.7);

    session.files_changed(cx, &project.typescript_changes());
    advance(cx, most_of_the_delay);
    session.files_changed(cx, &project.typescript_changes());
    advance(cx, most_of_the_delay);
    // 最初の変更からは `RESTART_DELAY` を超えたが、最後の変更からはまだ。
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);

    settle(cx);
    wait_until(cx, |_| opened(&project.tsc_log) == ["main.ts"]);
}

#[gpui_kit::test]
async fn reinstalling_the_same_version_does_not_restart_the_server(cx: &mut TestAppContext) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let editor = project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);

    project.replace_typescript(cx, &session, LEGACY);

    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_still_served(cx, window, &editor, &project.vtsls_log);
}

#[gpui_kit::test]
async fn updating_typescript_before_7_restarts_vtsls_once_with_the_unsaved_text(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let editor = project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);
    insert(cx, window, &editor, "// unsaved\n");
    let text = cx.update(|cx| editor.read(cx).text().to_string());
    assert_ne!(text, SOURCE);

    project.replace_typescript(cx, &session, "5.9.4");

    wait_until(cx, |_| opened(&project.vtsls_log).len() == 2);
    let shown = logged(&project.vtsls_log, OPEN);
    assert_eq!(shown[1]["params"]["textDocument"]["text"], text);
    assert_restarted_only_once(cx, &project, &session, &project.vtsls_log);
}

#[gpui_kit::test]
async fn updating_typescript_7_restarts_tsc_even_though_its_path_is_the_same(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::empty();
    project.install_typescript(NATIVE);
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let editor = project.open_and_wait(cx, window, &session, "src/main.ts", &project.tsc_log);
    insert(cx, window, &editor, "// unsaved\n");
    let text = cx.update(|cx| editor.read(cx).text().to_string());

    project.replace_typescript(cx, &session, "7.2.0");

    wait_until(cx, |_| opened(&project.tsc_log).len() == 2);
    let shown = logged(&project.tsc_log, OPEN);
    assert_eq!(shown[1]["params"]["textDocument"]["text"], text);
    assert_restarted_only_once(cx, &project, &session, &project.tsc_log);
}

#[gpui_kit::test]
async fn changes_outside_typescript_do_not_switch_the_server(cx: &mut TestAppContext) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let editor = project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);
    // 調べ直せば違いに気づくようにしてから、関係のないパスだけを知らせる。
    project.install_typescript(NATIVE);

    session.files_changed(
        cx,
        &FileChanges::of([
            project.path("src/main.ts"),
            project.path("src/typescript/index.ts"),
            project.path("node_modules/lodash/index.js"),
            project.path("node_modules/typescript-eslint/package.json"),
        ]),
    );
    settle(cx);

    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_still_served(cx, window, &editor, &project.vtsls_log);
}

#[gpui_kit::test]
async fn the_server_is_kept_while_typescript_is_missing_during_an_install(cx: &mut TestAppContext) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let editor = project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);

    fs::remove_dir_all(project.path("node_modules/typescript")).unwrap();
    session.files_changed(cx, &project.typescript_changes());
    settle(cx);

    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_eq!(session.count(|seen| matches!(seen, Seen::Offer(_))), 0);
    assert_still_served(cx, window, &editor, &project.vtsls_log);

    project.replace_typescript(cx, &session, NATIVE);
    wait_until(cx, |_| {
        !logged(&project.vtsls_log, "exit").is_empty() && opened(&project.tsc_log) == ["main.ts"]
    });
}

#[gpui_kit::test]
async fn an_upgrade_while_vtsls_is_initializing_switches_to_tsc_once_it_has_started(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let dir = tempfile::tempdir().unwrap();
    let held = dir.path().join("initialize");
    fs::write(&held, "").unwrap();
    let project = Project::legacy(&json!({"holdAnswer": {"initialize": held}}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    session.open(cx, window, &project.path("src/main.ts"), SOURCE);
    wait_until(cx, |_| logged(&project.vtsls_log, "initialize").len() == 1);

    project.replace_typescript(cx, &session, NATIVE);
    assert_eq!(logged(&project.tsc_log, "initialize"), [] as [Value; 0]);
    fs::remove_file(&held).unwrap();

    wait_until(cx, |_| {
        !logged(&project.vtsls_log, "exit").is_empty() && opened(&project.tsc_log) == ["main.ts"]
    });
}

#[gpui_kit::test]
async fn an_upgrade_while_the_vtsls_download_is_offered_starts_tsc(cx: &mut TestAppContext) {
    only_typescript(cx);
    let project = Project::empty();
    project.install_typescript(LEGACY);
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    session.open(cx, window, &project.path("src/main.ts"), SOURCE);
    let offered = Seen::Offer(vec![Package::Vtsls]);
    wait_until(cx, |_| session.count(|seen| *seen == offered) == 1);

    project.replace_typescript(cx, &session, NATIVE);

    wait_until(cx, |_| opened(&project.tsc_log) == ["main.ts"]);
}

#[gpui_kit::test]
async fn upgrading_a_vue_project_moves_typescript_files_to_tsc_and_restarts_vtsls_for_vue_files(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::legacy_vue();
    let vue_log = project.path("vue.log");
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let component = project.open_and_wait(cx, window, &session, "a.vue", &project.vtsls_log);
    project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);

    project.replace_typescript(cx, &session, NATIVE);

    wait_until(cx, |_| {
        opened(&project.tsc_log) == ["main.ts"] && opened(&project.vtsls_log).len() == 3
    });
    assert_restarted_only_once(cx, &project, &session, &project.vtsls_log);
    // 起動し直した vtsls には、`.vue` だけを見せる。
    assert_eq!(opened(&project.vtsls_log)[2..], ["a.vue"]);
    assert_eq!(opened(&project.tsc_log), ["main.ts"]);
    assert_eq!(logged(&vue_log, "initialize").len(), 1);
    assert_eq!(logged(&vue_log, "exit"), [] as [Value; 0]);
    let changes = logged(&project.vtsls_log, CHANGE).len();
    insert(cx, window, &component, "// ");
    wait_until(cx, |_| logged(&project.vtsls_log, CHANGE).len() > changes);
}

#[gpui_kit::test]
async fn updating_typescript_in_a_vue_project_restarts_only_vtsls_once_and_shows_it_both_files(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::legacy_vue();
    let vue_log = project.path("vue.log");
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    project.open_and_wait(cx, window, &session, "a.vue", &project.vtsls_log);
    project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);

    project.replace_typescript(cx, &session, "5.9.4");

    wait_until(cx, |_| opened(&project.vtsls_log).len() == 4);
    assert_restarted_only_once(cx, &project, &session, &project.vtsls_log);
    let mut shown = opened(&project.vtsls_log).split_off(2);
    shown.sort();
    assert_eq!(shown, ["a.vue", "main.ts"]);
    assert_eq!(logged(&vue_log, "initialize").len(), 1);
    assert_eq!(logged(&vue_log, "exit"), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn upgrading_a_vue_project_with_only_typescript_files_stops_the_vue_vtsls(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::legacy_vue();
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);
    assert!(session.uses(cx, ServerKind::VueTypeScript));

    project.replace_typescript(cx, &session, NATIVE);

    wait_until(cx, |_| {
        !logged(&project.vtsls_log, "exit").is_empty() && opened(&project.tsc_log) == ["main.ts"]
    });
    assert!(!session.uses(cx, ServerKind::VueTypeScript));
}

#[gpui_kit::test]
async fn downgrading_a_vue_project_moves_typescript_files_to_the_vue_vtsls(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::legacy_vue();
    project.install_typescript(NATIVE);
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    project.open_and_wait(cx, window, &session, "src/main.ts", &project.tsc_log);

    project.replace_typescript(cx, &session, LEGACY);

    wait_until(cx, |_| {
        !logged(&project.tsc_log, "exit").is_empty() && opened(&project.vtsls_log) == ["main.ts"]
    });
    assert!(session.uses(cx, ServerKind::VueTypeScript));
    assert!(!session.uses(cx, ServerKind::TypeScript));
}

#[gpui_kit::test]
async fn without_an_open_typescript_file_the_old_server_stops_and_the_next_one_opens_tsc(
    cx: &mut TestAppContext,
) {
    only_typescript(cx);
    let project = Project::legacy(&json!({}));
    let window = open_window(cx).await;
    let session = project.fixture.start(cx);
    let editor = project.open_and_wait(cx, window, &session, "src/main.ts", &project.vtsls_log);
    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers: &mut LanguageServers, cx| {
                servers.close_document(&editor, cx);
            });
    });

    project.replace_typescript(cx, &session, NATIVE);

    wait_until(cx, |_| !logged(&project.vtsls_log, "exit").is_empty());
    assert!(!session.uses(cx, ServerKind::TypeScript));
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);

    project.open_and_wait(cx, window, &session, "src/other.ts", &project.tsc_log);
    assert_eq!(opened(&project.tsc_log), ["other.ts"]);
}

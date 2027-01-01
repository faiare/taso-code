//! `.astro` を言語サーバーに見せる流れと、設定の案内を、偽のサーバーを通して確かめるテスト。
//!
//! TypeScript 7 の `tsc` はプロジェクトの `node_modules` に、html-class-taso-lsp はインストール先に、
//! 偽のサーバーを置く。

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, Entity, Subscription, TestAppContext};
use serde_json::{Value, json};

use super::html_class_tests::install_html_class;
use super::multi_server_tests::{OPEN, Seen, Session, diagnostics, opened, preparing, script};
use super::tests::{OnlyServers, logged, open_window, wait_until};
use super::typescript_switch_tests::{Project, advance, insert, settle};
use super::vue_tests::{answering, completed, finish, format, plan, server, write};
use super::xcode_tests::Buttons;
use super::{Package, RESTART_DELAY, ServerKind, uri};
use crate::file_watcher::FileChanges;
use crate::notifications::Notice;

const CHANGE: &str = "textDocument/didChange";
const FORMATTING: &str = "textDocument/formatting";
const COMPLETION: &str = "textDocument/completion";
const DIAGNOSTIC: &str = "textDocument/diagnostic";
const WILL_RENAME: &str = "workspace/willRenameFiles";

const PACKAGE: &str = "@astrojs/ts-content-mapper";
const SETTING: &str =
    r#""contentMappers": [{ "package": "@astrojs/ts-content-mapper", "extensions": [".astro"] }],"#;
const TITLE: &str = "Astro の診断や補完などを使うには、設定が要ります: ";

const PAGE: &str = "---\nconst a = 1;\n---\n<p>{a}</p>\n";

/// Astro のプロジェクト。TypeScript は入れていない。
struct Astro {
    project: Project,
    class_log: PathBuf,
}

impl Astro {
    fn new(cx: &mut TestAppContext) -> Self {
        let only = OnlyServers(&[
            ServerKind::TypeScript,
            ServerKind::VueTypeScript,
            ServerKind::HtmlClass,
        ]);
        cx.update(|cx| cx.set_global(only));
        let project = Project::empty();
        // 診断と混ざらないように、診断を宣言せず、補完には何もないと答えるものにする。
        let class_log = install_html_class(
            &project.fixture,
            &json!({
                "capabilities": {"textDocumentSync": 2},
                "results": {COMPLETION: []}
            }),
        );
        Self { project, class_log }
    }

    /// TypeScript `version` が入ったプロジェクト。
    fn with(cx: &mut TestAppContext, version: &str) -> Self {
        let astro = Self::new(cx);
        astro.project.install_typescript(version);
        astro
    }

    /// `tsc` のふるまいを `config` にする。起動する前に呼ぶ。
    fn configure_tsc(&self, config: &Value) {
        script(&self.project.tsc(), &self.project.tsc_log, config);
    }

    /// `contentMappers` を書き、パッケージを入れる。
    fn set_up(&self) {
        self.write_setting("tsconfig.json");
        self.install_mapper();
    }

    fn write_setting(&self, name: &str) {
        write(&self.path(name), &format!("{{\n  {SETTING}\n}}\n"));
    }

    fn install_mapper(&self) {
        write(
            &self.path(&format!("node_modules/{PACKAGE}/package.json")),
            "{}",
        );
    }

    fn path(&self, name: &str) -> PathBuf {
        self.project.path(name)
    }

    fn tsc_log(&self) -> &Path {
        &self.project.tsc_log
    }

    /// `name` を開き、`log` のサーバーに見せるまで待つ。
    fn open(
        &self,
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        session: &Session,
        name: &str,
        log: &Path,
    ) -> Entity<EditorState> {
        let editor = session.open(cx, window, &self.path(name), PAGE);
        // `.astro` は html-class-taso-lsp にも見せるので、そちらの起動も終わらせる。
        let shown_to = |log: &Path| opened(log).iter().any(|opened| name.ends_with(opened));
        wait_until(cx, |_| {
            shown_to(log)
                && (Path::new(name).extension() != Some("astro".as_ref())
                    || shown_to(&self.class_log))
        });
        cx.run_until_parked();
        editor
    }

    /// `name` を `tsc` に見せるセッション。
    async fn started(
        &self,
        cx: &mut TestAppContext,
        name: &str,
    ) -> (AnyWindowHandle, Session, Entity<EditorState>) {
        let window = open_window(cx).await;
        let session = self.project.fixture.start(cx);
        let editor = self.open(cx, window, &session, name, self.tsc_log());
        (window, session, editor)
    }
}

/// 案内の知らせの本文。
fn guidance(session: &Session) -> Vec<String> {
    session
        .events
        .borrow()
        .iter()
        .filter_map(|seen| match seen {
            Seen::Notice(text) => Some(text.strip_prefix(TITLE).unwrap_or(text).to_owned()),
            _ => None,
        })
        .collect()
}

/// `log` のサーバーに開いたと知らせた `languageId`。
fn language_ids(log: &Path) -> Vec<String> {
    logged(log, OPEN)
        .iter()
        .map(|message| {
            let id = &message["params"]["textDocument"]["languageId"];
            id.as_str().unwrap().to_owned()
        })
        .collect()
}

async fn assert_shown_to_tsc_and_html_class(cx: &mut TestAppContext, astro: &Astro) {
    let window = open_window(cx).await;
    let session = astro.project.fixture.start(cx);
    session.open(cx, window, &astro.path("src/a.astro"), PAGE);
    wait_until(cx, |_| {
        !opened(astro.tsc_log()).is_empty() && !opened(&astro.class_log).is_empty()
    });

    for log in [astro.tsc_log(), astro.class_log.as_path()] {
        assert_eq!(opened(log), ["a.astro"]);
        assert_eq!(language_ids(log), ["astro"]);
    }
}

#[gpui_kit::test]
async fn astro_files_are_shown_to_tsc_of_typescript_7_1_and_to_html_class_taso_lsp(
    cx: &mut TestAppContext,
) {
    let astro = Astro::with(cx, "7.1.2");
    assert_shown_to_tsc_and_html_class(cx, &astro).await;

    let initialize = logged(astro.tsc_log(), "initialize");
    assert_eq!(
        initialize[0]["params"]["initializationOptions"],
        json!({"runExternalCode": true})
    );
    assert_eq!(
        initialize[0]["params"]["capabilities"]["workspace"]["diagnostics"]["refreshSupport"],
        true
    );
}

#[gpui_kit::test]
async fn without_typescript_astro_files_are_shown_to_the_downloaded_tsc(cx: &mut TestAppContext) {
    let astro = Astro::new(cx);
    let tsc = astro
        .project
        .fixture
        .installed_file(Package::Tsc, "typescript", "package/lib/tsc");
    script(&tsc, astro.tsc_log(), &json!({}));

    assert_shown_to_tsc_and_html_class(cx, &astro).await;
}

async fn assert_shown_to_html_class_only(cx: &mut TestAppContext, astro: &Astro) {
    let window = open_window(cx).await;
    let session = astro.project.fixture.start(cx);
    astro.open(cx, window, &session, "src/a.astro", &astro.class_log);

    assert!(!session.uses(cx, ServerKind::TypeScript));
    assert!(!session.uses(cx, ServerKind::VueTypeScript));
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    // 案内も、ダウンロードの確認も出さない。
    assert_eq!(*session.events.borrow(), []);
    assert_eq!(logged(astro.tsc_log(), "initialize"), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn astro_files_are_not_shown_to_tsc_of_typescript_7_0(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.0.2");
    assert_shown_to_html_class_only(cx, &astro).await;
}

#[gpui_kit::test]
async fn astro_files_are_not_shown_to_vtsls_before_typescript_7(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "5.9.3");
    assert_shown_to_html_class_only(cx, &astro).await;
}

#[gpui_kit::test]
async fn astro_files_of_a_legacy_vue_project_are_not_shown_to_vtsls(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "5.9.3");
    write(
        &astro.path("package.json"),
        r#"{"dependencies":{"vue":"^3.5.0"}}"#,
    );
    assert_shown_to_html_class_only(cx, &astro).await;
}

#[gpui_kit::test]
async fn typescript_files_are_formatted_by_tsc_but_astro_files_are_not(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.set_up();
    astro.configure_tsc(&server());
    let (window, session, page) = astro.started(cx, "src/a.astro").await;
    let typescript = astro.open(cx, window, &session, "src/main.ts", astro.tsc_log());

    assert!(format(cx, &session, &page).is_none());
    let task = format(cx, &session, &typescript).expect("整形できる");
    finish(cx, task).unwrap();

    let asked = logged(astro.tsc_log(), FORMATTING);
    assert_eq!(asked.len(), 1);
    let uri = asked[0]["params"]["textDocument"]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/main.ts"), "{uri}");
}

#[gpui_kit::test]
async fn diagnostics_are_asked_again_when_tsc_requests_it(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.set_up();
    let full = |message: &str| json!({"kind": "full", "items": [super::multi_server_tests::diagnostic(0, message)]});
    astro.configure_tsc(&json!({
        "answers": {DIAGNOSTIC: [full("before"), full("after")]},
        "send": {DIAGNOSTIC: [[{"id": 100, "method": "workspace/diagnostic/refresh"}]]}
    }));
    let (_, _session, editor) = astro.started(cx, "src/a.astro").await;

    wait_until(cx, |cx| {
        diagnostics(cx, &editor) == [(0, "after".to_owned())]
    });
    assert_eq!(logged(astro.tsc_log(), DIAGNOSTIC).len(), 2);
}

#[gpui_kit::test]
async fn functions_get_parentheses_in_the_script_and_expressions_of_astro(cx: &mut TestAppContext) {
    const TEXT: &str = "---\nconst value = { run() {} };\nvalue.\n---\n<p>{value.}</p>\n\
                        <style>\nvalue.\n</style>\n";
    const TYPESCRIPT: &str = "const value = { run() {} };\nvalue.\n";
    let astro = Astro::with(cx, "7.1.2");
    astro.set_up();
    astro.configure_tsc(&answering(COMPLETION, json!([{"label": "run", "kind": 2}])));
    let window = open_window(cx).await;
    let session = astro.project.fixture.start(cx);
    let page = session.open(cx, window, &astro.path("a.astro"), TEXT);
    let typescript = session.open(cx, window, &astro.path("main.ts"), TYPESCRIPT);
    wait_until(cx, |_| {
        opened(astro.tsc_log()).len() == 2 && !opened(&astro.class_log).is_empty()
    });

    let after = |text: &str, before: &str| text.find(before).unwrap() + "value.".len();
    let frontmatter = after(TEXT, "value.\n---");
    assert!(completed(cx, window, &page, frontmatter).ends_with("run()"));
    let expression = after(TEXT, "value.}");
    assert!(completed(cx, window, &page, expression).ends_with("run()"));
    let style = after(TEXT, "value.\n</style>");
    assert!(completed(cx, window, &page, style).ends_with("run"));
    let script = after(TYPESCRIPT, "value.\n");
    assert!(completed(cx, window, &typescript, script).ends_with("run()"));
}

/// `editor` の編集が `log` のサーバーに届くのを確かめる。
fn assert_served(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    log: &Path,
) {
    let before = logged(log, CHANGE).len();
    insert(cx, window, editor, "<i></i>");
    wait_until(cx, |_| logged(log, CHANGE).len() > before);
}

#[gpui_kit::test]
async fn upgrading_to_typescript_7_1_shows_the_open_astro_file_to_tsc(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "5.9.3");
    let window = open_window(cx).await;
    let session = astro.project.fixture.start(cx);
    // 開いているのは `.astro` だけで、TypeScript のサーバーは動いていない。
    let page = astro.open(cx, window, &session, "src/a.astro", &astro.class_log);
    insert(cx, window, &page, "<b></b>");
    let text = cx.update(|cx| page.read(cx).text().to_string());

    astro.project.replace_typescript(cx, &session, "7.1.2");

    wait_until(cx, |_| !opened(astro.tsc_log()).is_empty());
    let shown = logged(astro.tsc_log(), OPEN);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["params"]["textDocument"]["languageId"], "astro");
    assert_eq!(shown[0]["params"]["textDocument"]["text"], text);
    assert_served(cx, window, &page, astro.tsc_log());
    assert_served(cx, window, &page, &astro.class_log);
    // 見せ直すときにも、足りないものを案内する。
    assert_eq!(guidance(&session).len(), 1);
}

#[gpui_kit::test]
async fn upgrading_from_typescript_7_0_shows_the_open_astro_file_to_tsc(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.0.2");
    let window = open_window(cx).await;
    let session = astro.project.fixture.start(cx);
    astro.open(cx, window, &session, "src/a.astro", &astro.class_log);

    astro.project.replace_typescript(cx, &session, "7.1.2");

    wait_until(cx, |_| opened(astro.tsc_log()) == ["a.astro"]);
}

#[gpui_kit::test]
async fn downgrading_from_typescript_7_1_stops_tsc_that_had_only_astro_files(
    cx: &mut TestAppContext,
) {
    let astro = Astro::with(cx, "7.1.2");
    astro.project.install_vtsls(&json!({}));
    let (window, session, page) = astro.started(cx, "src/a.astro").await;

    astro.project.replace_typescript(cx, &session, "5.9.3");

    wait_until(cx, |_| !logged(astro.tsc_log(), "exit").is_empty());
    settle(cx);
    assert!(!session.uses(cx, ServerKind::TypeScript));
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_eq!(
        logged(&astro.project.vtsls_log, "initialize"),
        [] as [Value; 0]
    );
    assert_served(cx, window, &page, &astro.class_log);
}

#[gpui_kit::test]
async fn downgrading_moves_typescript_files_to_vtsls_and_leaves_astro_files_out(
    cx: &mut TestAppContext,
) {
    let astro = Astro::with(cx, "7.1.2");
    astro.project.install_vtsls(&json!({}));
    let (window, session, _page) = astro.started(cx, "src/a.astro").await;
    astro.open(cx, window, &session, "src/main.ts", astro.tsc_log());

    astro.project.replace_typescript(cx, &session, "5.9.3");

    wait_until(cx, |_| {
        !logged(astro.tsc_log(), "exit").is_empty() && !opened(&astro.project.vtsls_log).is_empty()
    });
    settle(cx);
    assert_eq!(opened(&astro.project.vtsls_log), ["main.ts"]);
}

#[gpui_kit::test]
async fn a_project_without_the_setting_gets_guidance_with_a_button_that_copies_it(
    cx: &mut TestAppContext,
) {
    let astro = Astro::with(cx, "7.1.2");
    write(&astro.path("tsconfig.json"), "{}\n");
    write(&astro.path("package.json"), "{}\n");
    let window = open_window(cx).await;
    let session = astro.project.fixture.start(cx);
    let (buttons, _subscription) = buttons(cx, &session);
    astro.open(cx, window, &session, "src/a.astro", astro.tsc_log());

    let shown = guidance(&session);
    assert_eq!(shown.len(), 1);
    assert!(
        shown[0].contains(&format!("npm install -D {PACKAGE}")),
        "{shown:?}"
    );
    assert!(shown[0].contains(SETTING), "{shown:?}");
    assert!(format!("{:?}", buttons.0.borrow()[0]).contains("設定をコピー"));
    buttons.press_last(cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(SETTING));
    // 案内するだけで、プロジェクトのファイルは書き換えない。
    for name in ["tsconfig.json", "package.json"] {
        assert_eq!(fs::read_to_string(astro.path(name)).unwrap(), "{}\n");
    }
    assert!(!astro.path("src/a.astro").exists());
}

/// 知らせに付いたボタンを集める。
fn buttons(cx: &mut TestAppContext, session: &Session) -> (Buttons, Subscription) {
    let buttons = Buttons::default();
    let subscription = cx.update(|cx| {
        let buttons = buttons.clone();
        cx.subscribe(&session.servers, move |_, notice: &Notice, _| {
            if let Some(button) = notice.button() {
                buttons.0.borrow_mut().push(button);
            }
        })
    });
    (buttons, subscription)
}

/// `src/a.astro` を開いたときの案内。
async fn guidance_on_opening(cx: &mut TestAppContext, astro: &Astro) -> Vec<String> {
    let (_, session, _) = astro.started(cx, "src/a.astro").await;
    guidance(&session)
}

#[gpui_kit::test]
async fn an_installed_package_without_the_setting_is_only_asked_for_the_setting(
    cx: &mut TestAppContext,
) {
    let astro = Astro::with(cx, "7.1.2");
    astro.install_mapper();

    let shown = guidance_on_opening(cx, &astro).await;

    assert_eq!(shown.len(), 1);
    assert!(shown[0].contains(SETTING), "{shown:?}");
    assert!(!shown[0].contains("npm install"), "{shown:?}");
}

#[gpui_kit::test]
async fn a_missing_package_of_the_setting_is_reported(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.write_setting("tsconfig.json");

    let shown = guidance_on_opening(cx, &astro).await;

    assert_eq!(shown.len(), 1);
    assert!(
        shown[0].contains(&format!("{PACKAGE} が見つかりません")),
        "{shown:?}"
    );
}

#[gpui_kit::test]
async fn a_missing_nodejs_is_reported_for_astro(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.set_up();
    fs::remove_file(astro.project.fixture.bin.join("node")).unwrap();

    let shown = guidance_on_opening(cx, &astro).await;

    assert_eq!(shown.len(), 1);
    assert!(shown[0].contains("Node.js が見つかりません"), "{shown:?}");
    assert!(shown[0].contains("Astro"), "{shown:?}");
}

#[gpui_kit::test]
async fn nothing_is_reported_when_everything_is_there_or_for_typescript_files(
    cx: &mut TestAppContext,
) {
    let astro = Astro::with(cx, "7.1.2");
    let (window, session, _) = astro.started(cx, "src/main.ts").await;
    assert_eq!(guidance(&session), [] as [&str; 0]);

    astro.set_up();
    astro.open(cx, window, &session, "src/a.astro", astro.tsc_log());
    assert_eq!(guidance(&session), [] as [&str; 0]);
}

#[gpui_kit::test]
async fn the_same_lack_is_reported_once_for_each_directory_of_settings(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    for name in ["one/tsconfig.json", "two/tsconfig.json"] {
        write(&astro.path(name), "{}");
    }
    let (window, session, _) = astro.started(cx, "one/a.astro").await;
    astro.open(cx, window, &session, "one/src/b.astro", astro.tsc_log());
    assert_eq!(guidance(&session).len(), 1);

    astro.open(cx, window, &session, "two/c.astro", astro.tsc_log());
    assert_eq!(guidance(&session).len(), 2);

    // 同じディレクトリでも、足りないものが変われば案内する。
    astro.write_setting("two/tsconfig.json");
    astro.open(cx, window, &session, "two/d.astro", astro.tsc_log());
    assert_eq!(guidance(&session).len(), 3);
}

/// `name` が変わったと知らせる。
fn changed(cx: &mut TestAppContext, astro: &Astro, session: &Session, name: &str) {
    session.files_changed(cx, &FileChanges::of([astro.path(name)]));
}

/// `tsc` が起動し直して、開いているファイルを見せ直し、それきりであることを確かめる。
fn assert_restarted_once(cx: &mut TestAppContext, astro: &Astro, session: &Session, name: &str) {
    wait_until(cx, |_| opened(astro.tsc_log()).len() == 2);
    changed(cx, astro, session, name);
    settle(cx);
    assert_eq!(preparing(cx, session), [] as [&str; 0]);
    assert_eq!(logged(astro.tsc_log(), "initialize").len(), 2);
    assert_eq!(logged(astro.tsc_log(), "exit").len(), 1);
}

fn assert_not_restarted(cx: &mut TestAppContext, astro: &Astro, session: &Session) {
    assert_eq!(preparing(cx, session), [] as [&str; 0]);
    assert_eq!(logged(astro.tsc_log(), "initialize").len(), 1);
    assert_eq!(logged(astro.tsc_log(), "exit"), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn tsc_is_restarted_once_after_the_package_is_installed(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.write_setting("tsconfig.json");
    let (_, session, _) = astro.started(cx, "src/a.astro").await;
    let installed = format!("node_modules/{PACKAGE}/package.json");

    // まだ足りないうちは、起動し直さない。
    changed(cx, &astro, &session, "package.json");
    settle(cx);
    assert_not_restarted(cx, &astro, &session);

    astro.install_mapper();
    // 関係のない変更では、確かめ直さない。
    changed(cx, &astro, &session, "src/main.ts");
    settle(cx);
    assert_not_restarted(cx, &astro, &session);

    changed(cx, &astro, &session, &installed);
    advance(cx, RESTART_DELAY.mul_f32(0.7));
    assert_not_restarted(cx, &astro, &session);
    settle(cx);
    assert_restarted_once(cx, &astro, &session, &installed);
}

#[gpui_kit::test]
async fn tsc_is_restarted_once_after_the_setting_is_written(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.install_mapper();
    let (window, session, _) = astro.started(cx, "src/a.astro").await;
    astro.open(cx, window, &session, "src/b.astro", astro.tsc_log());

    astro.write_setting("tsconfig.json");
    changed(cx, &astro, &session, "tsconfig.json");
    settle(cx);

    // 起動し直したサーバーには、開いている 2 つを見せ直す。
    wait_until(cx, |_| opened(astro.tsc_log()).len() == 4);
    changed(cx, &astro, &session, "tsconfig.json");
    settle(cx);
    assert_eq!(logged(astro.tsc_log(), "initialize").len(), 2);
    assert_eq!(logged(astro.tsc_log(), "exit").len(), 1);
}

#[gpui_kit::test]
async fn tsc_is_not_restarted_when_everything_was_there_from_the_start(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.set_up();
    let (_, session, _) = astro.started(cx, "src/a.astro").await;

    changed(cx, &astro, &session, "tsconfig.json");
    changed(
        cx,
        &astro,
        &session,
        &format!("node_modules/{PACKAGE}/package.json"),
    );
    settle(cx);

    assert_not_restarted(cx, &astro, &session);
}

/// `willRenameFiles` に答えると宣言し、直すところがないと答える設定。
fn will_rename() -> Value {
    json!({
        "capabilities": {
            "positionEncoding": "utf-16",
            "textDocumentSync": 2,
            "workspace": {"fileOperations": {"willRename": {"filters": [
                {"pattern": {"glob": "**/*"}}
            ]}}}
        },
        "results": {WILL_RENAME: null}
    })
}

#[gpui_kit::test]
fn moving_an_astro_file_alone_asks_tsc_of_typescript_7_1(cx: &mut TestAppContext) {
    let astro = Astro::with(cx, "7.1.2");
    astro.configure_tsc(&will_rename());
    let (from, to) = (astro.path("src/a.astro"), astro.path("src/b.astro"));
    write(&from, PAGE);
    let session = astro.project.fixture.start(cx);

    plan(cx, &session, &[(&from, &to)]);

    let asked = logged(astro.tsc_log(), WILL_RENAME);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0]["params"]["files"][0]["oldUri"],
        uri::from_path(&from).unwrap().as_str()
    );
    assert_eq!(language_ids(astro.tsc_log()), ["astro"]);
}

#[gpui_kit::test]
fn moving_an_astro_file_before_typescript_7_1_asks_no_typescript_server(cx: &mut TestAppContext) {
    for version in ["7.0.2", "5.9.3"] {
        let astro = Astro::with(cx, version);
        astro.project.install_vtsls(&json!({}));
        let (from, to) = (astro.path("src/a.astro"), astro.path("src/b.astro"));
        write(&from, PAGE);
        let session = astro.project.fixture.start(cx);

        plan(cx, &session, &[(&from, &to)]);

        assert!(!session.uses(cx, ServerKind::TypeScript), "{version}");
        for log in [astro.tsc_log(), &astro.project.vtsls_log] {
            assert_eq!(logged(log, "initialize"), [] as [Value; 0], "{version}");
        }
    }
}

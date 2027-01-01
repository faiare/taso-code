//! `.astro` と `.svelte` を言語サーバーに見せる流れと、設定の案内を、偽のサーバーを通して確かめるテスト。
//! 同じ流れは `ASTRO` で確かめ、言語で違うところだけを `SVELTE` でも確かめる。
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

/// content mapper で読む言語ごとの、期待するもの。
struct Language {
    /// `languageId` で、拡張子でもある。
    id: &'static str,
    package: &'static str,
    /// 公式のパッケージの `package.json`。
    manifest: &'static str,
    /// 案内する設定。
    setting: &'static str,
    /// 案内の題（知らせの本文の前に付く）。
    title: &'static str,
    page: &'static str,
}

const ASTRO: Language = Language {
    id: "astro",
    package: "@astrojs/ts-content-mapper",
    manifest: "{}",
    setting: r#""contentMappers": [{ "package": "@astrojs/ts-content-mapper", "extensions": [".astro"] }],"#,
    title: "Astro の診断や補完などを使うには、設定が要ります: ",
    page: "---\nconst a = 1;\n---\n<p>{a}</p>\n",
};

/// 公式のパッケージは、拡張子を自分で宣言しているので、設定には書かない。
const SVELTE: Language = Language {
    id: "svelte",
    package: "@sveltejs/ts-content-mapper",
    manifest: r#"{"typescript": {"contentMapper": {"extensions": [".svelte"]}}}"#,
    setting: r#""contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }],"#,
    title: "Svelte の診断や補完などを使うには、設定が要ります: ",
    page: "<script lang=\"ts\">\n  const a = 1;\n</script>\n<p>{a}</p>\n",
};

const PACKAGE: &str = ASTRO.package;
const SETTING: &str = ASTRO.setting;
const PAGE: &str = ASTRO.page;

/// content mapper で読むファイルのあるプロジェクト。TypeScript は入れていない。
struct Site {
    language: &'static Language,
    project: Project,
    class_log: PathBuf,
}

impl Site {
    /// Astro のプロジェクト。
    fn new(cx: &mut TestAppContext) -> Self {
        Self::of(cx, &ASTRO)
    }

    fn of(cx: &mut TestAppContext, language: &'static Language) -> Self {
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
        Self {
            language,
            project,
            class_log,
        }
    }

    /// TypeScript `version` が入ったプロジェクト。
    fn with(cx: &mut TestAppContext, version: &str) -> Self {
        Self::with_language(cx, &ASTRO, version)
    }

    fn with_language(cx: &mut TestAppContext, language: &'static Language, version: &str) -> Self {
        let site = Self::of(cx, language);
        site.project.install_typescript(version);
        site
    }

    /// `src` の下の、この言語のファイル `stem`。
    fn file(&self, stem: &str) -> String {
        format!("src/{stem}.{}", self.language.id)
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
        let setting = self.language.setting;
        write(&self.path(name), &format!("{{\n  {setting}\n}}\n"));
    }

    fn install_mapper(&self) {
        self.install(self.language);
    }

    /// `language` の公式のパッケージを入れる。
    fn install(&self, language: &Language) {
        write(&self.path(&manifest_of(language)), language.manifest);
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
        let editor = session.open(cx, window, &self.path(name), self.language.page);
        // `.astro` と `.svelte` は html-class-taso-lsp にも見せるので、そちらの起動も終わらせる。
        let shown_to = |log: &Path| opened(log).iter().any(|opened| name.ends_with(opened));
        wait_until(cx, |_| {
            shown_to(log)
                && (!["astro", "svelte"]
                    .map(|extension| Some(extension.as_ref()))
                    .contains(&Path::new(name).extension())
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

/// `language` の公式のパッケージの `package.json` の場所。
fn manifest_of(language: &Language) -> String {
    format!("node_modules/{}/package.json", language.package)
}

/// 案内の知らせの本文。
fn guidance(session: &Session) -> Vec<String> {
    guidance_of(session, &ASTRO)
}

/// 知らせの本文。`language` の案内の題は除く（ほかの題は残る）。
fn guidance_of(session: &Session, language: &Language) -> Vec<String> {
    session
        .events
        .borrow()
        .iter()
        .filter_map(|seen| match seen {
            Seen::Notice(text) => {
                Some(text.strip_prefix(language.title).unwrap_or(text).to_owned())
            }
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

async fn assert_shown_to_tsc_and_html_class(cx: &mut TestAppContext, site: &Site) {
    let window = open_window(cx).await;
    let session = site.project.fixture.start(cx);
    let file = site.file("a");
    session.open(cx, window, &site.path(&file), site.language.page);
    wait_until(cx, |_| {
        !opened(site.tsc_log()).is_empty() && !opened(&site.class_log).is_empty()
    });

    for log in [site.tsc_log(), site.class_log.as_path()] {
        assert_eq!(opened(log), [format!("a.{}", site.language.id)]);
        assert_eq!(language_ids(log), [site.language.id]);
    }
}

#[gpui_kit::test]
async fn astro_files_are_shown_to_tsc_of_typescript_7_1_and_to_html_class_taso_lsp(
    cx: &mut TestAppContext,
) {
    let astro = Site::with(cx, "7.1.2");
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
    let astro = Site::new(cx);
    let tsc = astro
        .project
        .fixture
        .installed_file(Package::Tsc, "typescript", "package/lib/tsc");
    script(&tsc, astro.tsc_log(), &json!({}));

    assert_shown_to_tsc_and_html_class(cx, &astro).await;
}

async fn assert_shown_to_html_class_only(cx: &mut TestAppContext, astro: &Site) {
    let window = open_window(cx).await;
    let session = astro.project.fixture.start(cx);
    astro.open(cx, window, &session, &astro.file("a"), &astro.class_log);

    assert!(!session.uses(cx, ServerKind::TypeScript));
    assert!(!session.uses(cx, ServerKind::VueTypeScript));
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    // 案内も、ダウンロードの確認も出さない。
    assert_eq!(*session.events.borrow(), []);
    assert_eq!(logged(astro.tsc_log(), "initialize"), [] as [Value; 0]);
}

#[gpui_kit::test]
async fn astro_files_are_not_shown_to_tsc_of_typescript_7_0(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.0.2");
    assert_shown_to_html_class_only(cx, &astro).await;
}

#[gpui_kit::test]
async fn astro_files_are_not_shown_to_vtsls_before_typescript_7(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "5.9.3");
    assert_shown_to_html_class_only(cx, &astro).await;
}

#[gpui_kit::test]
async fn astro_files_of_a_legacy_vue_project_are_not_shown_to_vtsls(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "5.9.3");
    write(
        &astro.path("package.json"),
        r#"{"dependencies":{"vue":"^3.5.0"}}"#,
    );
    assert_shown_to_html_class_only(cx, &astro).await;
}

/// `.ts` は `tsc` で整形し、content mapper で読むファイルは頼まない。
async fn assert_only_typescript_files_are_formatted_by_tsc(cx: &mut TestAppContext, site: &Site) {
    site.set_up();
    site.configure_tsc(&server());
    let (window, session, page) = site.started(cx, &site.file("a")).await;
    let typescript = site.open(cx, window, &session, "src/main.ts", site.tsc_log());

    assert!(format(cx, &session, &page).is_none());
    let task = format(cx, &session, &typescript).expect("整形できる");
    finish(cx, task).unwrap();

    let asked = logged(site.tsc_log(), FORMATTING);
    assert_eq!(asked.len(), 1);
    let uri = asked[0]["params"]["textDocument"]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/main.ts"), "{uri}");
}

#[gpui_kit::test]
async fn typescript_files_are_formatted_by_tsc_but_astro_files_are_not(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.1.2");
    assert_only_typescript_files_are_formatted_by_tsc(cx, &astro).await;
}

#[gpui_kit::test]
async fn svelte_files_are_not_formatted_by_tsc(cx: &mut TestAppContext) {
    let svelte = Site::with_language(cx, &SVELTE, "7.1.2");
    assert_only_typescript_files_are_formatted_by_tsc(cx, &svelte).await;
}

#[gpui_kit::test]
async fn diagnostics_are_asked_again_when_tsc_requests_it(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.1.2");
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
    let astro = Site::with(cx, "7.1.2");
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

#[gpui_kit::test]
async fn functions_get_parentheses_in_the_script_and_expressions_of_svelte(
    cx: &mut TestAppContext,
) {
    const TEXT: &str = "<script lang=\"ts\">\nconst value = { run() {} };\nvalue.\n</script>\n\
                        <p>{value.}</p>\n<style>\nvalue.\n</style>\n";
    let svelte = Site::with_language(cx, &SVELTE, "7.1.2");
    svelte.set_up();
    svelte.configure_tsc(&answering(COMPLETION, json!([{"label": "run", "kind": 2}])));
    let window = open_window(cx).await;
    let session = svelte.project.fixture.start(cx);
    let page = session.open(cx, window, &svelte.path("a.svelte"), TEXT);
    wait_until(cx, |_| {
        !opened(svelte.tsc_log()).is_empty() && !opened(&svelte.class_log).is_empty()
    });

    let after = |before: &str| TEXT.find(before).unwrap() + "value.".len();
    assert!(completed(cx, window, &page, after("value.\n</script>")).ends_with("run()"));
    assert!(completed(cx, window, &page, after("value.}")).ends_with("run()"));
    assert!(completed(cx, window, &page, after("value.\n</style>")).ends_with("run"));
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

async fn assert_shown_to_tsc_after_upgrading_to_7_1(cx: &mut TestAppContext, site: &Site) {
    let window = open_window(cx).await;
    let session = site.project.fixture.start(cx);
    // 開いているのは content mapper で読むファイルだけで、TypeScript のサーバーは動いていない。
    let page = site.open(cx, window, &session, &site.file("a"), &site.class_log);
    insert(cx, window, &page, "<b></b>");
    let text = cx.update(|cx| page.read(cx).text().to_string());

    site.project.replace_typescript(cx, &session, "7.1.2");

    wait_until(cx, |_| !opened(site.tsc_log()).is_empty());
    let shown = logged(site.tsc_log(), OPEN);
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0]["params"]["textDocument"]["languageId"],
        site.language.id
    );
    assert_eq!(shown[0]["params"]["textDocument"]["text"], text);
    assert_served(cx, window, &page, site.tsc_log());
    assert_served(cx, window, &page, &site.class_log);
    // 見せ直すときにも、足りないものを案内する。
    assert_eq!(guidance_of(&session, site.language).len(), 1);
}

#[gpui_kit::test]
async fn upgrading_to_typescript_7_1_shows_the_open_astro_file_to_tsc(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "5.9.3");
    assert_shown_to_tsc_after_upgrading_to_7_1(cx, &astro).await;
}

#[gpui_kit::test]
async fn upgrading_to_typescript_7_1_shows_the_open_svelte_file_to_tsc(cx: &mut TestAppContext) {
    let svelte = Site::with_language(cx, &SVELTE, "5.9.3");
    assert_shown_to_tsc_after_upgrading_to_7_1(cx, &svelte).await;
}

#[gpui_kit::test]
async fn upgrading_from_typescript_7_0_shows_the_open_astro_file_to_tsc(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.0.2");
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
    let astro = Site::with(cx, "7.1.2");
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
    let astro = Site::with(cx, "7.1.2");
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

async fn assert_guided_to_copy_the_setting(cx: &mut TestAppContext, site: &Site) {
    let Language {
        package, setting, ..
    } = *site.language;
    write(&site.path("tsconfig.json"), "{}\n");
    write(&site.path("package.json"), "{}\n");
    let window = open_window(cx).await;
    let session = site.project.fixture.start(cx);
    let (buttons, _subscription) = buttons(cx, &session);
    let file = site.file("a");
    site.open(cx, window, &session, &file, site.tsc_log());

    let events = session.events.borrow().clone();
    assert!(
        matches!(&events[..], [Seen::Notice(text)] if text.starts_with(site.language.title)),
        "{events:?}"
    );
    let shown = guidance_of(&session, site.language);
    assert!(
        shown[0].contains(&format!("npm install -D {package}")),
        "{shown:?}"
    );
    assert!(shown[0].contains(setting), "{shown:?}");
    assert!(format!("{:?}", buttons.0.borrow()[0]).contains("設定をコピー"));
    buttons.press_last(cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(setting));
    // 案内するだけで、プロジェクトのファイルは書き換えない。
    for name in ["tsconfig.json", "package.json"] {
        assert_eq!(fs::read_to_string(site.path(name)).unwrap(), "{}\n");
    }
    assert!(!site.path(&file).exists());
}

#[gpui_kit::test]
async fn a_project_without_the_setting_gets_guidance_with_a_button_that_copies_it(
    cx: &mut TestAppContext,
) {
    let astro = Site::with(cx, "7.1.2");
    assert_guided_to_copy_the_setting(cx, &astro).await;
}

#[gpui_kit::test]
async fn a_svelte_project_without_the_setting_gets_guidance_with_the_setting_of_svelte(
    cx: &mut TestAppContext,
) {
    let svelte = Site::with_language(cx, &SVELTE, "7.1.2");
    assert_guided_to_copy_the_setting(cx, &svelte).await;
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
async fn guidance_on_opening(cx: &mut TestAppContext, astro: &Site) -> Vec<String> {
    let (_, session, _) = astro.started(cx, "src/a.astro").await;
    guidance(&session)
}

#[gpui_kit::test]
async fn an_installed_package_without_the_setting_is_only_asked_for_the_setting(
    cx: &mut TestAppContext,
) {
    let astro = Site::with(cx, "7.1.2");
    astro.install_mapper();

    let shown = guidance_on_opening(cx, &astro).await;

    assert_eq!(shown.len(), 1);
    assert!(shown[0].contains(SETTING), "{shown:?}");
    assert!(!shown[0].contains("npm install"), "{shown:?}");
}

#[gpui_kit::test]
async fn a_missing_package_of_the_setting_is_reported(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.1.2");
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
    let astro = Site::with(cx, "7.1.2");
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
    let astro = Site::with(cx, "7.1.2");
    let (window, session, _) = astro.started(cx, "src/main.ts").await;
    assert_eq!(guidance(&session), [] as [&str; 0]);

    astro.set_up();
    astro.open(cx, window, &session, "src/a.astro", astro.tsc_log());
    assert_eq!(guidance(&session), [] as [&str; 0]);
}

#[gpui_kit::test]
async fn the_same_lack_is_reported_once_for_each_directory_of_settings(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.1.2");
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
fn changed(cx: &mut TestAppContext, astro: &Site, session: &Session, name: &str) {
    session.files_changed(cx, &FileChanges::of([astro.path(name)]));
}

/// `tsc` が起動し直して、開いているファイルを見せ直し、それきりであることを確かめる。
fn assert_restarted_once(cx: &mut TestAppContext, astro: &Site, session: &Session, name: &str) {
    wait_until(cx, |_| opened(astro.tsc_log()).len() == 2);
    changed(cx, astro, session, name);
    settle(cx);
    assert_eq!(preparing(cx, session), [] as [&str; 0]);
    assert_eq!(logged(astro.tsc_log(), "initialize").len(), 2);
    assert_eq!(logged(astro.tsc_log(), "exit").len(), 1);
}

fn assert_not_restarted(cx: &mut TestAppContext, astro: &Site, session: &Session) {
    assert_eq!(preparing(cx, session), [] as [&str; 0]);
    assert_eq!(logged(astro.tsc_log(), "initialize").len(), 1);
    assert_eq!(logged(astro.tsc_log(), "exit"), [] as [Value; 0]);
}

async fn assert_restarted_once_after_installing(cx: &mut TestAppContext, site: &Site) {
    site.write_setting("tsconfig.json");
    let (_, session, _) = site.started(cx, &site.file("a")).await;
    let shown = guidance_of(&session, site.language);
    let missing = format!("{} が見つかりません", site.language.package);
    assert!(
        matches!(&shown[..], [text] if text.contains(&missing)),
        "{shown:?}"
    );
    let installed = manifest_of(site.language);

    // まだ足りないうちは、起動し直さない。
    changed(cx, site, &session, "package.json");
    settle(cx);
    assert_not_restarted(cx, site, &session);

    site.install_mapper();
    // 関係のない変更では、確かめ直さない。
    changed(cx, site, &session, "src/main.ts");
    settle(cx);
    assert_not_restarted(cx, site, &session);

    changed(cx, site, &session, &installed);
    advance(cx, RESTART_DELAY.mul_f32(0.7));
    assert_not_restarted(cx, site, &session);
    settle(cx);
    assert_restarted_once(cx, site, &session, &installed);
}

#[gpui_kit::test]
async fn tsc_is_restarted_once_after_the_package_is_installed(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.1.2");
    assert_restarted_once_after_installing(cx, &astro).await;
}

#[gpui_kit::test]
async fn tsc_is_restarted_once_after_the_svelte_package_is_installed(cx: &mut TestAppContext) {
    let svelte = Site::with_language(cx, &SVELTE, "7.1.2");
    assert_restarted_once_after_installing(cx, &svelte).await;
}

/// `.astro` と `.svelte` を開いた、どちらのパッケージもないプロジェクト。
async fn lacking_both_packages(cx: &mut TestAppContext) -> (Site, Session) {
    let site = Site::with(cx, "7.1.2");
    write(
        &site.path("tsconfig.json"),
        &json!({"contentMappers": [
            {"package": ASTRO.package, "extensions": [".astro"]},
            {"package": SVELTE.package}
        ]})
        .to_string(),
    );
    let (window, session, _) = site.started(cx, "src/a.astro").await;
    site.open(cx, window, &session, "src/b.svelte", site.tsc_log());
    assert_eq!(session.events.borrow().len(), 2);
    (site, session)
}

#[gpui_kit::test]
async fn tsc_is_restarted_for_each_language_whose_package_is_installed_later(
    cx: &mut TestAppContext,
) {
    let (site, session) = lacking_both_packages(cx).await;

    for (installed, restarts) in [(&ASTRO, 1), (&SVELTE, 2)] {
        site.install(installed);
        changed(cx, &site, &session, &manifest_of(installed));
        settle(cx);
        // 起動し直したサーバーには、開いている 2 つを見せ直す。
        wait_until(cx, |_| opened(site.tsc_log()).len() == 2 + 2 * restarts);
        changed(cx, &site, &session, &manifest_of(installed));
        settle(cx);
        assert_eq!(
            logged(site.tsc_log(), "initialize").len(),
            1 + restarts,
            "{}",
            installed.id
        );
        assert_eq!(logged(site.tsc_log(), "exit").len(), restarts);
    }
}

#[gpui_kit::test]
async fn tsc_is_restarted_only_once_when_both_packages_are_installed_together(
    cx: &mut TestAppContext,
) {
    let (site, session) = lacking_both_packages(cx).await;

    site.install(&ASTRO);
    site.install(&SVELTE);
    changed(cx, &site, &session, &manifest_of(&ASTRO));
    settle(cx);
    wait_until(cx, |_| opened(site.tsc_log()).len() >= 4);
    // 起動し直したサーバーは両方を読めるので、後の変更でも起動し直さない。
    changed(cx, &site, &session, &manifest_of(&SVELTE));
    settle(cx);

    // 起動し直しがログに出るのは遅れるので、起動の途中のものがないことも確かめる。
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_eq!(logged(site.tsc_log(), "initialize").len(), 2);
    assert_eq!(logged(site.tsc_log(), "exit").len(), 1);
}

#[gpui_kit::test]
async fn tsc_is_restarted_once_after_the_setting_is_written(cx: &mut TestAppContext) {
    let astro = Site::with(cx, "7.1.2");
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
    let astro = Site::with(cx, "7.1.2");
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
    let astro = Site::with(cx, "7.1.2");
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
        let astro = Site::with(cx, version);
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

#[gpui_kit::test]
async fn svelte_files_are_shown_to_tsc_of_typescript_7_1_and_to_html_class_taso_lsp(
    cx: &mut TestAppContext,
) {
    let svelte = Site::with_language(cx, &SVELTE, "7.1.2");
    assert_shown_to_tsc_and_html_class(cx, &svelte).await;
}

#[gpui_kit::test]
async fn without_typescript_svelte_files_are_shown_to_the_downloaded_tsc(cx: &mut TestAppContext) {
    let svelte = Site::of(cx, &SVELTE);
    let tsc = svelte
        .project
        .fixture
        .installed_file(Package::Tsc, "typescript", "package/lib/tsc");
    script(&tsc, svelte.tsc_log(), &json!({}));

    assert_shown_to_tsc_and_html_class(cx, &svelte).await;
}

#[gpui_kit::test]
async fn svelte_files_are_not_shown_to_tsc_of_typescript_7_0(cx: &mut TestAppContext) {
    let svelte = Site::with_language(cx, &SVELTE, "7.0.2");
    assert_shown_to_html_class_only(cx, &svelte).await;
}

#[gpui_kit::test]
async fn svelte_files_are_not_shown_to_vtsls_before_typescript_7(cx: &mut TestAppContext) {
    let svelte = Site::with_language(cx, &SVELTE, "5.9.3");
    assert_shown_to_html_class_only(cx, &svelte).await;
}

#[gpui_kit::test]
async fn the_official_svelte_setting_without_extensions_needs_no_guidance(cx: &mut TestAppContext) {
    let svelte = Site::with_language(cx, &SVELTE, "7.1.2");
    svelte.set_up();

    let (_, session, _) = svelte.started(cx, "src/a.svelte").await;

    assert_eq!(*session.events.borrow(), []);
}

//! 偽のサーバーを通す、言語サーバーの結合テスト。PHP と Blade のファイルを php-taso-lsp と
//! Laravel LSP に見せる流れが中心。
//!
//! どれも偽のサーバー（`super::tests::fake_language_server`）を動かす。php-taso-lsp と
//! Laravel LSP は、インストール先に置いたスクリプトを通す。Laravel LSP を動かすのに要る
//! `php` は、`PATH` に置くだけで呼ばれない。ネットワークは使わない。どのスクリプトも、
//! 受け取った引数をログの隣のファイルに書く。

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{EditorState, GoToDefinition};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, Subscription, TestAppContext, WindowBounds,
    WindowOptions, point, px, size,
};
use lsp_types::{CompletionContext, CompletionResponse, CompletionTriggerKind, Position};
use serde_json::{Value, json};

use super::tests::{
    OnlyServers, hold, logged, new_editor, open_tabs_window, open_window, wait_until,
};
use super::{
    DownloadItem, DownloadOffer, Encoding, LanguageServers, LanguageServersEvent, Package,
    ServerKind, download, uri,
};
use crate::dependencies::DependencyVersions;
use crate::dependencies::tests::{FakeRegistry, MANIFEST, lock};
use crate::editor_scroll::tests::assert_centered;
use crate::file_watcher::FileChanges;
use crate::localization::{self, Language};
use crate::notifications::Notice;
use crate::settings::Settings;
use crate::test_wait;

pub(super) const OPEN: &str = "textDocument/didOpen";

pub(super) struct Fixture {
    /// 消えないよう持っておく。
    _dir: tempfile::TempDir,
    /// プロジェクトのルート。
    pub(super) root: PathBuf,
    pub(super) bin: PathBuf,
    pub(super) servers_dir: PathBuf,
    pub(super) php_log: PathBuf,
    pub(super) laravel_log: PathBuf,
}

pub(super) fn script(path: &Path, log: &Path, config: &Value) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        format!(
            "#!/bin/sh\nwhile [ -e '{}' ]; do sleep 0.02; done\n\
             export TASO_FAKE_LSP=1\nexport TASO_FAKE_LSP_LOG='{}'\n\
             export TASO_FAKE_LSP_CONFIG='{config}'\n\
             printf '%s\\n' \"$@\" > '{}'\n\
             exec '{}' --exact lsp::tests::fake_language_server --nocapture -q\n",
            hold(log).display(),
            log.display(),
            arguments_file(log).display(),
            std::env::current_exe().unwrap().display()
        ),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// `log` のサーバーが受け取った引数を、1 行 1 件で書くファイル。
pub(super) fn arguments_file(log: &Path) -> PathBuf {
    log.with_extension("arguments")
}

pub(super) fn make_app(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("artisan"), "#!/usr/bin/env php\n").unwrap();
    fs::write(
        dir.join("composer.json"),
        r#"{"require":{"laravel/framework":"^12.0"}}"#,
    )
    .unwrap();
}

impl Fixture {
    /// サーバーも PHP もない、空のプロジェクト。
    pub(super) fn empty() -> Self {
        // 既定の名前は `.` で始まる。yaml-language-server は、途中に隠しディレクトリのあるファイルの
        // スキーマを見つけない。
        let dir = tempfile::Builder::new().prefix("taso-").tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("project");
        let bin = base.join("bin");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&bin).unwrap();
        Self {
            root,
            bin,
            servers_dir: base.join("servers"),
            php_log: base.join("php-taso-lsp.log"),
            laravel_log: base.join("laravel.log"),
            _dir: dir,
        }
    }

    /// ルートが Laravel のアプリで、PHP があり、両方のサーバーをインストールしたプロジェクト。
    pub(super) fn laravel(php: &Value, laravel: &Value) -> Self {
        let fixture = Self::empty();
        make_app(&fixture.root);
        fixture.add_php_runtime();
        fixture.install_php_server(php);
        fixture.install_laravel(laravel);
        fixture
    }

    /// `PATH` の `php`。Laravel LSP を使えるかを決めるだけで、偽のサーバーは呼ばない。
    pub(super) fn add_php_runtime(&self) {
        use std::os::unix::fs::PermissionsExt as _;
        let php = self.bin.join("php");
        fs::write(&php, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(php, fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub(super) fn installed_file(&self, package: Package, slug: &str, marker: &str) -> PathBuf {
        let version = download::artifact(package).unwrap().version;
        self.servers_dir.join(slug).join(version).join(marker)
    }

    pub(super) fn php_server(&self) -> PathBuf {
        self.installed_file(Package::PhpTasoLsp, "php-taso-lsp", "php-taso-lsp")
    }

    /// 偽の php-taso-lsp を、インストール先に置く。
    pub(super) fn install_php_server(&self, config: &Value) {
        script(&self.php_server(), &self.php_log, config);
    }

    pub(super) fn install_laravel(&self, config: &Value) {
        let program = self.installed_file(Package::LaravelLsp, "laravel-lsp", "laravel-lsp");
        script(&program, &self.laravel_log, config);
    }

    pub(super) fn start(&self, cx: &mut TestAppContext) -> Session {
        let servers = cx.update(|cx| {
            cx.new(|_| {
                let mut servers =
                    LanguageServers::new(self.root.clone(), Some(self.servers_dir.clone()));
                // 利用者の PHP や `PATH` を使わない。
                servers.base_search_path = vec![self.bin.clone()];
                servers
            })
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let shown = Rc::new(RefCell::new(Vec::new()));
        let notices = cx.update(|cx| {
            let events = events.clone();
            let shown = shown.clone();
            cx.subscribe(&servers, move |_, notice: &Notice, _| {
                shown.borrow_mut().push(format!("{notice:?}"));
                events.borrow_mut().push(Seen::Notice(notice.text()));
            })
        });
        let subscription = cx.update(|cx| {
            let events = events.clone();
            cx.subscribe(&servers, move |_, event: &LanguageServersEvent, _| {
                events.borrow_mut().push(match event {
                    LanguageServersEvent::OfferDownload(offer) => {
                        Seen::Offer(offer.items.iter().map(|item| item.package).collect())
                    }
                    LanguageServersEvent::OpenLocation { path, encoding, .. } => {
                        Seen::Open(path.clone(), *encoding)
                    }
                    LanguageServersEvent::MovedWithin { from, .. } => Seen::MovedWithin(*from),
                    LanguageServersEvent::AnswersOutdated => Seen::Outdated,
                    LanguageServersEvent::ApplyAction(action) => {
                        Seen::Apply(action.title().to_owned())
                    }
                });
            })
        });
        Session {
            servers,
            events,
            shown,
            _subscriptions: [notices, subscription],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Seen {
    Offer(Vec<Package>),
    /// 「題: 本文」
    Notice(String),
    Open(PathBuf, Encoding),
    /// 同じファイルの中で移動した。移動する前の位置。
    MovedWithin(Position),
    /// サーバーが、本文に重ねるものを尋ね直すよう求めた。
    Outdated,
    /// メニューで選ばれた候補の名前。
    Apply(String),
}

pub(super) struct Session {
    pub(super) servers: Entity<LanguageServers>,
    pub(super) events: Rc<RefCell<Vec<Seen>>>,
    /// 知らせの種類を含む表示（`Debug`）。
    pub(super) shown: Rc<RefCell<Vec<String>>>,
    _subscriptions: [Subscription; 2],
}

impl Session {
    pub(super) fn open(
        &self,
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        path: &Path,
        text: &str,
    ) -> Entity<EditorState> {
        let editor = new_editor(cx, window, text);
        cx.update(|cx| {
            self.servers.update(cx, |servers, cx| {
                servers.open_document(path.to_path_buf(), editor.clone(), cx);
            });
        });
        editor
    }

    pub(super) fn saved(&self, cx: &mut TestAppContext, editor: &Entity<EditorState>) {
        cx.update(|cx| {
            self.servers
                .update(cx, |servers, cx| servers.saved(editor, cx));
        });
    }

    pub(super) fn files_changed(&self, cx: &mut TestAppContext, changes: &FileChanges) {
        cx.update(|cx| {
            self.servers
                .update(cx, |servers, cx| servers.files_changed(changes, cx));
        });
    }

    pub(super) fn uses(&self, cx: &mut TestAppContext, kind: ServerKind) -> bool {
        cx.update(|cx| self.servers.read(cx).servers.contains_key(&kind))
    }

    pub(super) fn count(&self, matches: impl Fn(&Seen) -> bool) -> usize {
        self.events
            .borrow()
            .iter()
            .filter(|seen| matches(seen))
            .count()
    }

    pub(super) fn laravel_enabled(&self) -> usize {
        self.count(is_laravel_enabled)
    }
}

/// Laravel LSP が使えるようになった知らせか。
pub(super) fn is_laravel_enabled(seen: &Seen) -> bool {
    matches!(seen, Seen::Notice(text) if text.starts_with("Laravel LSP を有効にしました: "))
}

/// 偽の clangd を `PATH` の代わりのディレクトリに置き、そのログを返す。
pub(super) fn publishing_clangd(fixture: &Fixture, config: &Value) -> PathBuf {
    let log = fixture.root.join("clangd.log");
    script(&fixture.bin.join("clangd"), &log, config);
    log
}

/// `log` のサーバーに開いたと知らせたファイルの名前。
pub(super) fn opened(log: &Path) -> Vec<String> {
    logged(log, OPEN)
        .iter()
        .map(|message| {
            let uri = message["params"]["textDocument"]["uri"].as_str().unwrap();
            uri.rsplit('/').next().unwrap().to_owned()
        })
        .collect()
}

/// エディタに出ている診断の文と行（出ている順）。
pub(super) fn diagnostics(
    cx: &mut TestAppContext,
    editor: &Entity<EditorState>,
) -> Vec<(u32, String)> {
    cx.update(|cx| {
        editor.read(cx).diagnostics().map_or_else(Vec::new, |set| {
            set.iter()
                .map(|entry| (entry.diagnostic.range.start.line, entry.message.to_string()))
                .collect()
        })
    })
}

pub(super) fn diagnostic(line: u32, message: &str) -> Value {
    json!({
        "range": {
            "start": {"line": line, "character": 0},
            "end": {"line": line, "character": 1}
        },
        "severity": 1,
        "message": message
    })
}

/// 診断を問い合わせて `items` を答える、UTF-16 のサーバー（php-taso-lsp の役）。
pub(super) fn pulling(items: &[Value]) -> Value {
    json!({"results": {"textDocument/diagnostic": {"kind": "full", "items": items}}})
}

/// 列の数え方を宣言せず、診断を送ってくるサーバー（Laravel LSP の役）。
pub(super) fn pushing(items: &[Value]) -> Value {
    json!({"capabilities": {"textDocumentSync": 2}, "publish": items})
}

/// 補完（`label`）・ホバーにも答える設定にする。
pub(super) fn answering(mut config: Value, label: &str) -> Value {
    config["results"]["textDocument/completion"] = json!([{"label": label}]);
    config["results"]["textDocument/hover"] = json!({"contents": label});
    config
}

pub(super) fn completions(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
) -> gpui_kit::Task<anyhow::Result<CompletionResponse>> {
    cx.update_window(window, |_, window, cx| {
        let editor = editor.read(cx);
        let text = editor.text().clone();
        let provider = editor.lsp().completion_provider.clone().unwrap();
        let context = CompletionContext {
            trigger_kind: CompletionTriggerKind::INVOKED,
            trigger_character: None,
        };
        provider.completions(&text, 0, context, window, cx)
    })
    .unwrap()
}

pub(super) async fn completion_labels(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
) -> Vec<String> {
    let Ok(CompletionResponse::Array(items)) = completions(cx, window, editor).await else {
        panic!("補完の候補がない");
    };
    items.into_iter().map(|item| item.label).collect()
}

/// `offset` の定義を尋ねる。答えは待たない。
pub(super) fn ask_definition(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
    offset: usize,
) -> gpui_kit::Task<anyhow::Result<Vec<lsp_types::LocationLink>>> {
    cx.update_window(window, |_, window, cx| {
        let editor = editor.read(cx);
        let text = editor.text().clone();
        let provider = editor.lsp().definition_provider.clone().unwrap();
        provider.definitions(&text, offset, window, cx)
    })
    .unwrap()
}

#[gpui_kit::test]
async fn php_and_blade_files_of_a_laravel_app_go_to_both_servers_as_php(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    session.open(
        cx,
        window,
        &fixture.root.join("resources/views/home.blade.php"),
        "<div></div>\n",
    );
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).len() == 2 && opened(&fixture.php_log).len() == 2
    });

    for log in [&fixture.php_log, &fixture.laravel_log] {
        let mut names = opened(log);
        names.sort();
        assert_eq!(names, ["home.blade.php", "web.php"]);
        for message in logged(log, OPEN) {
            assert_eq!(message["params"]["textDocument"]["languageId"], "php");
        }
    }
}

#[gpui_kit::test]
async fn a_blade_file_alone_starts_both_servers_and_is_shown_to_both(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.php_log).is_empty()
    });

    assert_eq!(opened(&fixture.laravel_log), ["home.blade.php"]);
    assert_eq!(opened(&fixture.php_log), ["home.blade.php"]);
}

#[gpui_kit::test]
async fn completions_of_the_same_name_are_taken_from_php_taso_lsp_only(cx: &mut TestAppContext) {
    let answering_labels = |mut config: Value, labels: &[&str]| {
        config["results"]["textDocument/completion"] =
            labels.iter().map(|label| json!({"label": label})).collect();
        config
    };
    let fixture = Fixture::laravel(
        // 1 つのサーバーの中の同じ名前は、別のもの。
        &answering_labels(json!({}), &["home", "foreach", "User", "User"]),
        &answering_labels(pushing(&[]), &["config", "home", "@foreach(...)"]),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.php_log).is_empty()
    });
    cx.executor().allow_parking();

    assert_eq!(
        completion_labels(cx, window, &editor).await,
        ["home", "foreach", "User", "User", "config"]
    );
}

#[gpui_kit::test]
async fn php_taso_lsp_runs_without_arguments_and_needs_neither_node_nor_php(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&pulling(&[diagnostic(0, "php")]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("index.php"), "<?php\n");
    wait_until(cx, |cx| !diagnostics(cx, &editor).is_empty());

    assert_eq!(diagnostics(cx, &editor), [(0, "php".to_owned())]);
    // 引数がなければ、空の 1 行だけになる。
    assert_eq!(
        fs::read_to_string(arguments_file(&fixture.php_log)).unwrap(),
        "\n"
    );
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

#[gpui_kit::test]
async fn servers_are_told_the_language_shown_when_they_start(cx: &mut TestAppContext) {
    cx.update(|cx| {
        Settings::init_with_file(None, cx);
        localization::follow_settings(cx);
    });
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    let logs = [&fixture.php_log, &fixture.laravel_log];
    let locales = |log: &Path| -> Vec<Value> {
        logged(log, "initialize")
            .iter()
            .map(|request| request["params"]["locale"].clone())
            .collect()
    };
    wait_until(cx, |_| logs.iter().all(|log| opened(log).len() == 1));

    cx.update(|cx| Settings::set_language(Some(Language::Korean), cx));
    session.files_changed(cx, &too_many_changes(&fixture.root));
    wait_until(cx, |_| logs.iter().all(|log| opened(log).len() == 2));

    for log in logs {
        assert_eq!(locales(log), ["ja", "ko"]);
    }
}

#[gpui_kit::test]
async fn only_php_taso_lsp_is_asked_to_have_diagnostics_refreshed(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.php_log).is_empty()
    });

    let workspace =
        |log: &Path| logged(log, "initialize")[0]["params"]["capabilities"]["workspace"].clone();
    let php = workspace(&fixture.php_log);
    assert_eq!(php["diagnostics"], json!({"refreshSupport": true}));
    assert_eq!(php.get("diagnostic"), None, "{php}");
    let laravel = workspace(&fixture.laravel_log);
    assert_eq!(laravel.get("diagnostics"), None, "{laravel}");
}

#[gpui_kit::test]
async fn diagnostics_are_asked_again_when_php_taso_lsp_requests_it(cx: &mut TestAppContext) {
    const PULL: &str = "textDocument/diagnostic";
    let fixture = Fixture::empty();
    let mut php = pulling(&[]);
    php["send"] = json!({"textDocument/didSave": [[
        {"id": "refresh", "method": "workspace/diagnostic/refresh"}
    ]]});
    fixture.install_php_server(&php);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("index.php"), "<?php\n");
    wait_until(cx, |_| !logged(&fixture.php_log, PULL).is_empty());
    let pulled = logged(&fixture.php_log, PULL).len();

    session.saved(cx, &editor);
    wait_until(cx, |_| {
        logged(&fixture.php_log, PULL).len() > pulled
            && !logged(&fixture.php_log, "$response").is_empty()
    });

    assert_eq!(logged(&fixture.php_log, "$response")[0]["id"], "refresh");
}

#[gpui_kit::test]
async fn a_php_project_without_laravel_uses_only_php_taso_lsp(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    fs::write(fixture.root.join("composer.json"), r#"{"require":{}}"#).unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), "<?php\n");
    wait_until(cx, |_| !opened(&fixture.php_log).is_empty());

    assert_eq!(opened(&fixture.php_log), ["index.php"]);
    assert!(!session.uses(cx, ServerKind::Laravel));
    assert!(!fixture.laravel_log.exists());
    assert_eq!(session.laravel_enabled(), 0);
}

#[gpui_kit::test]
async fn diagnostics_of_both_servers_are_shown_together_in_order_of_position(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::laravel(
        &pulling(&[diagnostic(2, "php")]),
        &pushing(&[diagnostic(3, "laravel 3"), diagnostic(0, "laravel 0")]),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(
        cx,
        window,
        &fixture.root.join("routes/web.php"),
        "<?php\n$a;\n$b;\n$c;\n",
    );
    wait_until(cx, |cx| diagnostics(cx, &editor).len() == 3);

    assert_eq!(
        diagnostics(cx, &editor),
        [
            (0, "laravel 0".to_owned()),
            (2, "php".to_owned()),
            (3, "laravel 3".to_owned())
        ]
    );
}

#[gpui_kit::test]
async fn a_diagnostic_of_laravel_lsp_at_the_range_of_php_taso_lsp_is_not_shown(
    cx: &mut TestAppContext,
) {
    // 2 行目の、`diagnostic` より広い範囲。
    let mut wider = diagnostic(1, "laravel wider");
    wider["range"]["end"]["character"] = 2.into();
    let mut php = pulling(&[
        diagnostic(0, "php"),
        diagnostic(0, "php again"),
        diagnostic(1, "php view"),
    ]);
    // 保存の知らせを受けたら落ちる。
    php["exitOn"] = "textDocument/didSave".into();
    let fixture = Fixture::laravel(
        &php,
        &pushing(&[
            diagnostic(1, "laravel view"),
            wider,
            diagnostic(2, "laravel"),
            diagnostic(2, "laravel again"),
        ]),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(
        cx,
        window,
        &fixture.root.join("routes/web.php"),
        "<?php\n$a;\n$b;\n",
    );
    let shown = |items: &[(u32, &str)]| -> Vec<(u32, String)> {
        items
            .iter()
            .map(|(line, message)| (*line, (*message).to_owned()))
            .collect()
    };
    let both = shown(&[
        (0, "php"),
        (0, "php again"),
        (1, "php view"),
        (1, "laravel wider"),
        (2, "laravel"),
        (2, "laravel again"),
    ]);
    wait_until(cx, |cx| diagnostics(cx, &editor) == both);

    // 前のサーバーがいなくなれば、隠していたものも出る。
    session.saved(cx, &editor);
    let alone = shown(&[
        (1, "laravel view"),
        (1, "laravel wider"),
        (2, "laravel"),
        (2, "laravel again"),
    ]);
    wait_until(cx, |cx| diagnostics(cx, &editor) == alone);
}

#[gpui_kit::test]
async fn when_one_server_exits_the_other_keeps_serving_the_file(cx: &mut TestAppContext) {
    let mut laravel = answering(pushing(&[diagnostic(1, "laravel")]), "from laravel");
    // 保存の知らせを受けたら落ちる。
    laravel["exitOn"] = "textDocument/didSave".into();
    let fixture = Fixture::laravel(
        &answering(pulling(&[diagnostic(0, "php")]), "from php"),
        &laravel,
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(
        cx,
        window,
        &fixture.root.join("routes/web.php"),
        "<?php\n$a;\n",
    );
    wait_until(cx, |cx| diagnostics(cx, &editor).len() == 2);
    assert_eq!(
        completion_labels(cx, window, &editor).await,
        ["from php", "from laravel"]
    );

    session.saved(cx, &editor);
    wait_until(cx, |cx| diagnostics(cx, &editor).len() == 1);

    assert_eq!(diagnostics(cx, &editor), [(0, "php".to_owned())]);
    assert_eq!(completion_labels(cx, window, &editor).await, ["from php"]);
    cx.update(|cx| {
        let lsp = editor.read(cx).lsp();
        assert!(lsp.completion_provider.is_some());
        assert!(lsp.hover_provider.is_some());
        assert!(lsp.definition_provider.is_some());
        assert!(lsp.show_document.is_some());
    });
    let hover = cx
        .update_window(window, |_, window, cx| {
            let editor = editor.read(cx);
            let text = editor.text().clone();
            let provider = editor.lsp().hover_provider.clone().unwrap();
            provider.hover(&text, 0, window, cx)
        })
        .unwrap()
        .await
        .unwrap();
    assert!(hover.is_some());
    let notices: Vec<_> = session
        .events
        .borrow()
        .iter()
        .filter_map(|seen| match seen {
            Seen::Notice(text) => Some(text.clone()),
            _ => None,
        })
        .collect();
    let [notice] = notices.as_slice() else {
        panic!("{notices:?}");
    };
    assert!(notice.starts_with("Laravel LSP を使えません: "), "{notice}");
    assert!(notice.contains("fake server crashed"), "{notice}");

    // 残ったサーバーには、編集も届き続ける。
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| editor.insert(" ", window, cx));
    })
    .unwrap();
    wait_until(cx, |_| {
        !logged(&fixture.php_log, "textDocument/didChange").is_empty()
    });
    assert_eq!(logged(&fixture.php_log, "textDocument/didChange").len(), 1);
}

#[gpui_kit::test]
async fn each_server_receives_positions_in_its_own_encoding(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let text = "<?php\n$名前 = route('x');\n";
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), text);
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.php_log).is_empty()
    });
    cx.executor().allow_parking();

    // 「$名前 = 」の後ろ。文字では 6、UTF-8 では 10 バイト。
    let offset = text.find("route").unwrap();
    let asked = ask_definition(cx, window, &editor, offset);
    wait_until(cx, |_| {
        !logged(&fixture.laravel_log, "textDocument/definition").is_empty()
            && !logged(&fixture.php_log, "textDocument/definition").is_empty()
    });
    drop(asked);

    let position =
        |log: &Path| logged(log, "textDocument/definition")[0]["params"]["position"].clone();
    assert_eq!(
        position(&fixture.laravel_log),
        json!({"line": 1, "character": 10})
    );
    assert_eq!(
        position(&fixture.php_log),
        json!({"line": 1, "character": 6})
    );

    // 編集の範囲も、同じ数え方で送る。
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(1, 6), window, cx);
            editor.insert("x", window, cx);
        });
    })
    .unwrap();
    wait_until(cx, |_| {
        !logged(&fixture.laravel_log, "textDocument/didChange").is_empty()
            && !logged(&fixture.php_log, "textDocument/didChange").is_empty()
    });
    let start = |log: &Path| {
        logged(log, "textDocument/didChange")[0]["params"]["contentChanges"][0]["range"]["start"]
            ["character"]
            .clone()
    };
    assert_eq!(start(&fixture.laravel_log), 10);
    assert_eq!(start(&fixture.php_log), 6);
}

#[gpui_kit::test]
async fn a_definition_answered_by_laravel_lsp_is_opened_with_its_encoding(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    let target = fixture.root.join("config/app.php");
    let location = json!({
        "uri": uri::from_path(&target).unwrap().as_str(),
        "range": {
            "start": {"line": 3, "character": 4},
            "end": {"line": 3, "character": 8}
        }
    });
    fixture.add_php_runtime();
    fixture.install_php_server(&json!({"results": {"textDocument/definition": null}}));
    let mut laravel = pushing(&[]);
    laravel["results"]["textDocument/definition"] = location;
    fixture.install_laravel(&laravel);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(
        cx,
        window,
        &fixture.root.join("routes/web.php"),
        "<?php\nconfig('app.name');\n",
    );
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.php_log).is_empty()
    });
    cx.executor().allow_parking();
    let links = ask_definition(cx, window, &editor, 15).await.unwrap();
    assert_eq!(links.len(), 1);

    cx.update_window(window, |_, window, cx| {
        let show = editor.read(cx).lsp().show_document.clone().unwrap();
        let params = lsp_types::ShowDocumentParams {
            uri: links[0].target_uri.clone(),
            external: None,
            take_focus: None,
            selection: Some(links[0].target_selection_range),
        };
        assert!(show(&params, window, cx));
    })
    .unwrap();
    cx.run_until_parked();

    assert_eq!(
        session.count(|seen| *seen == Seen::Open(target.clone(), Encoding::Utf8)),
        1,
        "{:?}",
        session.events.borrow()
    );
}

#[gpui_kit::test]
async fn a_definition_in_another_letter_case_is_opened_with_the_names_on_disk(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    let real = fixture.root.join("resources/js/Pages/qr/index.tsx");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    fs::write(&real, "export default function Index() {}\n").unwrap();
    // Laravel LSP は、Inertia のページのディレクトリを小文字に直して答える。
    let answered = fixture.root.join("resources/js/pages/qr/index.tsx");
    // 大文字と小文字を区別するディスクでは、別のパスで存在しないので、受け取ったまま開く。
    let expected = if answered.exists() {
        real
    } else {
        answered.clone()
    };
    let location = json!({
        "uri": uri::from_path(&answered).unwrap().as_str(),
        "range": {
            "start": {"line": 0, "character": 0},
            "end": {"line": 0, "character": 0}
        }
    });
    fixture.add_php_runtime();
    fixture.install_php_server(&json!({"results": {"textDocument/definition": null}}));
    let mut laravel = pushing(&[]);
    laravel["results"]["textDocument/definition"] = location;
    fixture.install_laravel(&laravel);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(
        cx,
        window,
        &fixture.root.join("routes/web.php"),
        "<?php\ninertia('qr/index');\n",
    );
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.php_log).is_empty()
    });
    cx.executor().allow_parking();
    let links = ask_definition(cx, window, &editor, 17).await.unwrap();
    assert_eq!(links.len(), 1);

    cx.update_window(window, |_, window, cx| {
        let show = editor.read(cx).lsp().show_document.clone().unwrap();
        let params = lsp_types::ShowDocumentParams {
            uri: links[0].target_uri.clone(),
            external: None,
            take_focus: None,
            selection: Some(links[0].target_selection_range),
        };
        assert!(show(&params, window, cx));
    })
    .unwrap();
    cx.run_until_parked();

    assert_eq!(
        session.count(|seen| *seen == Seen::Open(expected.clone(), Encoding::Utf8)),
        1,
        "{:?}",
        session.events.borrow()
    );
}

#[gpui_kit::test]
async fn going_to_a_definition_in_the_same_file_centers_its_line(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let path = fixture.root.join("long.php");
    fs::write(&path, format!("<?php\n{}", "$a;\n".repeat(300))).unwrap();
    fixture.install_php_server(&json!({"results": {"textDocument/definition": {
        "uri": uri::from_path(&path).unwrap().as_str(),
        "range": {
            "start": {"line": 150, "character": 0},
            "end": {"line": 150, "character": 2}
        }
    }}}));
    // 寄せるには描いたエディタが要るので、ウィンドウの `EditorTabs` でファイルを開く。
    let (window, tabs) = open_tabs_window(cx).await;
    let session = fixture.start(cx);
    cx.update_window(window, |_, window, cx| {
        tabs.update(cx, |tabs, cx| tabs.open(path.clone(), window, cx));
    })
    .unwrap();
    wait_until(cx, |cx| {
        cx.read(|cx| tabs.read(cx).active_editor().is_some())
    });
    let editor = cx.read(|cx| tabs.read(cx).active_editor().unwrap().clone());
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.open_document(path.clone(), editor.clone(), cx);
        });
    });
    wait_until(cx, |cx| {
        cx.read(|cx| editor.read(cx).lsp().definition_provider.is_some())
    });
    cx.executor().allow_parking();
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_cursor_position(Position::new(1, 0), window, cx);
        });
        window.render_frame(cx);
        window.dispatch_action(Box::new(GoToDefinition), cx);
    })
    .unwrap();
    wait_until(cx, |cx| {
        cx.read(|cx| editor.read(cx).cursor_position().line == 150)
    });
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();

    assert_centered(cx, &editor);
    // ほかのファイルを開く扱いにはしない。
    assert_eq!(session.count(|seen| matches!(seen, Seen::Open(..))), 0);
    // 移動する前の位置を、戻る先として知らせる。
    assert_eq!(
        session.count(|seen| *seen == Seen::MovedWithin(Position::new(1, 0))),
        1
    );
}

#[gpui_kit::test]
async fn missing_servers_are_offered_for_download_together_and_both_start_after_it(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_php_runtime();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| !session.events.borrow().is_empty());
    // 尋ねている間に開いたファイルでは、重ねて尋ねない。
    session.open(cx, window, &fixture.root.join("routes/api.php"), "<?php\n");
    cx.run_until_parked();

    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![Package::PhpTasoLsp, Package::LaravelLsp])]
    );

    // インストール済みのものは取得しないので、置いてから許可すると、ネットワークを使わない。
    fixture.install_php_server(&json!({}));
    fixture.install_laravel(&pushing(&[]));
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.download(Package::PhpTasoLsp, cx);
            servers.download(Package::LaravelLsp, cx);
        });
    });
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).len() == 2 && opened(&fixture.php_log).len() == 2
    });

    assert_eq!(opened(&fixture.php_log).len(), 2);
    assert_eq!(opened(&fixture.laravel_log).len(), 2);
    assert_eq!(session.laravel_enabled(), 1);
}

/// 偽の Node.js と HTML/CSS/JSON のサーバーを置き、そのログを返す。
fn install_json_server(fixture: &Fixture, config: &Value) -> PathBuf {
    let log = fixture.root.with_file_name("json.log");
    script(&fixture.bin.join("node"), &log, config);
    let artifact = download::artifact(Package::WebServers).unwrap();
    let bin = fixture
        .servers_dir
        .join("vscode-langservers-extracted")
        .join(artifact.version)
        .join("node_modules/vscode-langservers-extracted/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("vscode-html-language-server"), "").unwrap();
    log
}

/// `package.json` を、依存の版（偽のレジストリに尋ねる）とあわせて開く。
fn open_manifest(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    fixture: &Fixture,
    session: &Session,
) -> Entity<EditorState> {
    cx.update(|cx| crate::settings::Settings::init_with_file(None, cx));
    cx.update(FakeRegistry::install);
    fs::write(fixture.root.join("package-lock.json"), lock("1.0.0")).unwrap();
    let versions = cx.update(|cx| cx.new(|cx| DependencyVersions::new(true, cx)));
    session.servers.update(cx, |servers, cx| {
        servers.set_dependencies(versions.clone(), cx);
    });
    let path = fixture.root.join("package.json");
    let editor = session.open(cx, window, &path, MANIFEST);
    versions.update(cx, |versions, cx| {
        versions.open_document(path, editor.clone(), cx);
    });
    editor
}

/// `a` の版の文字列の終わりでの、補完の候補。
async fn version_labels(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    editor: &Entity<EditorState>,
) -> Vec<String> {
    let answer = cx
        .update_window(window, |_, window, cx| {
            let editor = editor.read(cx);
            let text = editor.text().clone();
            let offset = text.to_string().find("^1.0.0").unwrap() + "^1.0.0".len();
            let context = CompletionContext {
                trigger_kind: CompletionTriggerKind::INVOKED,
                trigger_character: None,
            };
            let provider = editor.lsp().completion_provider.clone().unwrap();
            provider.completions(&text, offset, context, window, cx)
        })
        .unwrap();
    let Ok(CompletionResponse::Array(items)) = answer.await else {
        panic!("補完の候補がない");
    };
    items.into_iter().map(|item| item.label).collect()
}

const VERSIONS: [&str; 7] = [
    "^2.1.0", "~2.1.0", "2.1.0", "^1.2.0", "^1.0.1", "^1.0.0", "schema",
];

#[gpui_kit::test]
async fn dependency_warnings_and_versions_live_with_the_json_server(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    // 2 つ目は、警告と同じ行。
    let config = pushing(&[diagnostic(0, "json"), diagnostic(2, "line")]);
    let mut config = answering(config, "schema");
    // 版の文字列を置き換える候補。
    config["results"]["textDocument/completion"] = json!([{"label": "schema", "filterText": "^1.0.0",
    "textEdit": {"newText": "schema", "range": {
        "start": {"line": 2, "character": 10}, "end": {"line": 2, "character": 16}
    }}}]);
    let log = install_json_server(&fixture, &config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_manifest(cx, window, &fixture, &session);
    let first_lines = |cx: &mut TestAppContext| -> Vec<(u32, String)> {
        diagnostics(cx, &editor)
            .into_iter()
            .map(|(line, message)| (line, message.lines().next().unwrap().to_owned()))
            .collect()
    };
    wait_until(cx, |cx| first_lines(cx).len() == 3);

    assert_eq!(opened(&log), ["package.json"]);
    let warning = "a 1.0.0 には既知の脆弱性が 1 件あります";
    assert_eq!(
        first_lines(cx),
        [
            (0, "json".to_owned()),
            (2, "line".to_owned()),
            (2, warning.to_owned())
        ]
    );
    cx.executor().allow_parking();
    assert_eq!(version_labels(cx, window, &editor).await, VERSIONS);

    // 問題の一覧にも、どちらも出る。
    let path = fixture.root.join("package.json");
    let listed = cx.update(|cx| session.servers.read(cx).problems_in(&path).len());
    assert_eq!(listed, 3);
}

#[gpui_kit::test]
async fn dependency_warnings_and_versions_are_shown_without_node(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = open_manifest(cx, window, &fixture, &session);
    wait_until(cx, |cx| {
        !diagnostics(cx, &editor).is_empty() && !session.events.borrow().is_empty()
    });

    assert_eq!(diagnostics(cx, &editor)[0].0, 2);
    assert_eq!(version_labels(cx, window, &editor).await, VERSIONS[..6]);
}

/// 本物と同じ流れでインストールさせるため、`npm` と Node を偽物にして、npm で入れるサーバーを使う。
#[gpui_kit::test]
async fn a_server_of_another_version_is_replaced_without_asking(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt as _;
    cx.update(|cx| cx.set_global(OnlyServers(&[ServerKind::Css])));
    let fixture = Fixture::empty();
    let log = fixture.root.with_file_name("css.log");
    script(&fixture.bin.join("node"), &log, &json!({}));
    let npm = fixture.bin.join("npm");
    let bin = "node_modules/vscode-langservers-extracted/bin";
    fs::write(
        &npm,
        format!("#!/bin/sh\n/bin/mkdir -p {bin}\necho > {bin}/vscode-html-language-server\n"),
    )
    .unwrap();
    fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).unwrap();
    let old = fixture
        .servers_dir
        .join("vscode-langservers-extracted/0.0.1");
    fs::create_dir_all(&old).unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);

    session.open(cx, window, &fixture.root.join("a.css"), "a {}\n");
    wait_until(cx, |_| opened(&log) == ["a.css"]);

    assert_eq!(*session.events.borrow(), []);
    assert!(!old.exists());
    let artifact = download::artifact(Package::WebServers).unwrap();
    assert!(artifact.installed(&fixture.servers_dir).is_some());
    cx.update(|cx| assert!(session.servers.read(cx).downloads().is_empty()));
}

#[gpui_kit::test]
async fn the_download_button_takes_every_offered_server(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_php_runtime();
    cx.update(gpui_kit::init);
    // ダイアログのボタンが画面に収まる大きさのウィンドウにする。
    let window: AnyWindowHandle = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(900.), px(900.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(crate::editor_tabs::EditorTabs::new),
            )
        })
        .await
        .expect("open test window")
        .0;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| !session.events.borrow().is_empty());

    let item = |package| {
        let artifact = download::artifact(package).unwrap();
        DownloadItem {
            package,
            name: artifact.name,
            source: artifact.source,
            version: artifact.version,
            megabytes: artifact.megabytes,
            purpose: artifact.purpose,
        }
    };
    let offer = DownloadOffer {
        items: vec![item(Package::PhpTasoLsp), item(Package::LaravelLsp)],
        destination: fixture.servers_dir.clone(),
    };
    // インストール済みのものは取得しないので、押してもネットワークを使わない。
    fixture.install_php_server(&json!({}));
    fixture.install_laravel(&pushing(&[]));
    cx.update_window(window, |_, window, cx| {
        crate::download_dialog::open(session.servers.downgrade(), &offer, window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("download", cx);
    })
    .unwrap();

    wait_until(cx, |_| {
        !opened(&fixture.php_log).is_empty() && !opened(&fixture.laravel_log).is_empty()
    });
}

#[gpui_kit::test]
async fn only_the_missing_server_is_offered_while_the_installed_one_starts(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_php_runtime();
    fixture.install_php_server(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !session.events.borrow().is_empty() && !opened(&fixture.php_log).is_empty()
    });

    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![Package::LaravelLsp])]
    );
    assert_eq!(opened(&fixture.php_log), ["web.php"]);
}

#[gpui_kit::test]
async fn without_php_only_laravel_lsp_is_missed_and_it_is_said_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.install_php_server(&json!({}));
    fixture.install_laravel(&pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !session.events.borrow().is_empty() && !opened(&fixture.php_log).is_empty()
    });
    session.open(cx, window, &fixture.root.join("routes/api.php"), "<?php\n");
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| opened(&fixture.php_log).len() == 3);

    let shown = session.shown.borrow();
    let [notice] = shown.as_slice() else {
        panic!("{shown:?}");
    };
    assert!(notice.contains("kind: Warning"), "{notice}");
    assert!(notice.contains("Laravel LSP を使えません"), "{notice}");
    assert!(notice.contains("PHP が見つかりません"), "{notice}");
    assert!(!fixture.laravel_log.exists());
}

#[gpui_kit::test]
async fn messages_of_a_server_are_always_shown_under_its_name(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({"send": {"textDocument/didOpen": [[
        {"method": "window/showMessage", "params": {"type": 1, "message": "broken"}},
        {"method": "window/showMessage", "params": {"type": 2, "message": "careful"}},
        {"method": "window/showMessage", "params": {"type": 3, "message": "hello"}},
        {
            "id": "ask",
            "method": "window/showMessageRequest",
            "params": {"type": 3, "message": "upgrade?", "actions": [{"title": "Yes"}]}
        },
    ]]}}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), "<?php\n");
    wait_until(cx, |_| {
        session.events.borrow().len() == 4 && !logged(&fixture.php_log, "$response").is_empty()
    });

    let shown = session.shown.borrow();
    for (notice, (kind, message)) in shown.iter().zip([
        ("Error", "broken"),
        ("Warning", "careful"),
        ("Info", "hello"),
        ("Info", "upgrade?"),
    ]) {
        assert!(notice.contains(&format!("kind: {kind}")), "{notice}");
        assert!(notice.contains(message), "{notice}");
        assert!(notice.contains("php-taso-lsp"), "{notice}");
    }
    // 選択は返さないが、要求には応える。
    let response = &logged(&fixture.php_log, "$response")[0];
    assert_eq!(response["id"], "ask");
    assert_eq!(response["result"], Value::Null);
}

#[gpui_kit::test]
async fn php_taso_lsp_is_told_about_changed_files_that_concern_its_index(cx: &mut TestAppContext) {
    const CHANGED: &str = "workspace/didChangeWatchedFiles";
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let root = fixture.root.clone();
    for file in ["app/User.php", "vendor/a/C.php", "storage/framework/v.php"] {
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), "<?php\n").unwrap();
    }
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.php_log).is_empty() && !opened(&fixture.laravel_log).is_empty()
    });

    session.files_changed(
        cx,
        &FileChanges::of(
            [
                "app",
                "app/User.php",
                "app/Gone.php",
                "vendor/a/C.php",
                "storage/framework/v.php",
                ".git/index",
                "node_modules/a/b.php",
                "public/app.js",
            ]
            .map(|path| root.join(path)),
        ),
    );
    wait_until(cx, |_| !logged(&fixture.php_log, CHANGED).is_empty());

    let sent = logged(&fixture.php_log, CHANGED);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let mut changes: Vec<(String, u64)> = sent[0]["params"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            (
                change["uri"].as_str().unwrap().to_owned(),
                change["type"].as_u64().unwrap(),
            )
        })
        .collect();
    changes.sort();
    let mut expected = [
        ("app", 1),
        ("app/User.php", 2),
        ("app/Gone.php", 3),
        ("vendor/a/C.php", 2),
    ]
    .map(|(path, kind)| {
        let uri = uri::from_path(&root.join(path)).unwrap();
        (uri.as_str().to_owned(), kind)
    });
    expected.sort();
    assert_eq!(changes, expected);
}

#[gpui_kit::test]
async fn an_installed_laravel_lsp_is_not_announced_and_told_only_about_relevant_changes(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    session.open(cx, window, &fixture.root.join("routes/api.php"), "<?php\n");
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).len() == 2 && opened(&fixture.php_log).len() == 2
    });
    session.open(cx, window, &fixture.root.join("app/User.php"), "<?php\n");
    wait_until(cx, |_| opened(&fixture.laravel_log).len() == 3);
    // ダウンロード済みなので、プロジェクトを開くたびには知らせない。
    assert_eq!(session.laravel_enabled(), 0);

    let root = &fixture.root;
    // 関係のないものだけなら、何も送らない。次の知らせより先に届くはずなので、件数で分かる。
    session.files_changed(
        cx,
        &FileChanges::of([root.join("storage/logs/laravel.log")]),
    );
    session.files_changed(
        cx,
        &FileChanges::of(
            [
                ".env",
                "routes/web.php",
                "resources/views/home.blade.php",
                "storage/framework/views/a.php",
                "vendor/autoload.php",
                "node_modules/a/index.js",
                ".git/index",
                "../outside.php",
            ]
            .map(|path| match path.strip_prefix("../") {
                Some(outside) => root.parent().unwrap().join(outside),
                None => root.join(path),
            }),
        ),
    );
    session.saved(cx, &editor);
    wait_until(cx, |_| {
        !logged(&fixture.laravel_log, "textDocument/didSave").is_empty()
            && !logged(&fixture.php_log, "textDocument/didSave").is_empty()
    });

    let sent = logged(&fixture.laravel_log, "workspace/didChangeWatchedFiles");
    assert_eq!(sent.len(), 1, "{sent:?}");
    let expected: Vec<Value> = [".env", "resources/views/home.blade.php", "routes/web.php"]
        .iter()
        .map(|path| json!({"uri": uri::from_path(&root.join(path)).unwrap().as_str(), "type": 2}))
        .collect();
    assert_eq!(sent[0]["params"]["changes"], Value::Array(expected));
}

#[gpui_kit::test]
async fn files_the_app_changed_are_told_to_php_taso_lsp_only(cx: &mut TestAppContext) {
    const CHANGED: &str = "workspace/didChangeWatchedFiles";
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let root = fixture.root.clone();
    for file in ["app/User.php", "lib/a.txt", "public/app.js"] {
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), "").unwrap();
    }
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.php_log).is_empty() && !opened(&fixture.laravel_log).is_empty()
    });
    let operated = |cx: &mut TestAppContext, paths: &[&str]| {
        let paths: Vec<PathBuf> = paths.iter().map(|path| root.join(path)).collect();
        cx.update(|cx| session.servers.read(cx).files_operated(&paths));
    };

    // 索引に関わらないものだけなら、何も送らない。次の知らせより先に届くはずなので、件数で分かる。
    operated(cx, &["public/app.js", "public/gone.css", ".git/index"]);
    operated(
        cx,
        &["app/User.php", "app/Gone.php", "lib", "public/app.js"],
    );
    session.saved(cx, &editor);
    wait_until(cx, |_| {
        !logged(&fixture.php_log, CHANGED).is_empty()
            && !logged(&fixture.laravel_log, "textDocument/didSave").is_empty()
    });

    let sent = logged(&fixture.php_log, CHANGED);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let change = |path: &str, kind: u8| json!({"uri": uri::from_path(&root.join(path)).unwrap().as_str(), "type": kind});
    assert_eq!(
        sent[0]["params"]["changes"],
        json!([
            change("app/Gone.php", 3),
            change("app/User.php", 2),
            change("lib", 1)
        ])
    );
    assert_eq!(logged(&fixture.laravel_log, CHANGED), [] as [Value; 0]);
}

/// `client/registerCapability`（`removed` なら外すほう）で、見張りを頼む要求。
fn watch_request(id: &str, removed: bool, watchers: &Value) -> Value {
    let watching = json!({
        "id": id,
        "method": "workspace/didChangeWatchedFiles",
        "registerOptions": {"watchers": watchers},
    });
    if removed {
        json!({
            "id": format!("{id}-removed"),
            "method": "client/unregisterCapability",
            "params": {"unregisterations": [watching]}
        })
    } else {
        json!({
            "id": id,
            "method": "client/registerCapability",
            "params": {"registrations": [watching]}
        })
    }
}

#[gpui_kit::test]
async fn php_taso_lsp_is_told_about_the_files_it_registered(cx: &mut TestAppContext) {
    const CHANGED: &str = "workspace/didChangeWatchedFiles";
    let fixture = Fixture::empty();
    let root = fixture.root.clone();
    let php = json!([{"globPattern": "**/*.php"}, {"globPattern": "**", "kind": 4}]);
    let text = json!([{"globPattern": "*.txt"}]);
    fixture.install_php_server(&json!({"send": {
        "initialized": [[watch_request("php", false, &php)]],
        // 保存するたびに、登録を変える。
        "textDocument/didSave": [
            [watch_request("text", false, &text), watch_request("php", true, &php)],
        ],
    }}));
    for file in ["app/User.php", "storage/framework/v.php", "a.txt"] {
        fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        fs::write(root.join(file), "").unwrap();
    }
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &root.join("index.php"), "<?php\n");
    let answered = |count: usize| logged(&fixture.php_log, "$response").len() == count;
    wait_until(cx, |_| answered(1));
    assert_eq!(
        logged(&fixture.php_log, "initialize")[0]["params"]["capabilities"]["workspace"]["didChangeWatchedFiles"],
        json!({"dynamicRegistration": true, "relativePatternSupport": true})
    );
    let told = |nth: usize| logged(&fixture.php_log, CHANGED)[nth]["params"]["changes"].clone();
    let change = |path: &str, kind: u8| json!({"uri": uri::from_path(&root.join(path)).unwrap().as_str(), "type": kind});
    let all = FileChanges::of(
        [
            "app",
            "storage/framework/v.php",
            "a.txt",
            "gone",
            ".git/index.lock",
        ]
        .map(|path| root.join(path)),
    );

    session.files_changed(cx, &all);
    wait_until(cx, |_| logged(&fixture.php_log, CHANGED).len() == 1);
    assert_eq!(
        told(0),
        json!([
            change("app/User.php", 2),
            change("gone", 3),
            change("storage/framework/v.php", 2),
        ])
    );

    session.saved(cx, &editor);
    wait_until(cx, |_| answered(3));
    session.files_changed(cx, &all);
    wait_until(cx, |_| logged(&fixture.php_log, CHANGED).len() == 2);
    assert_eq!(told(1), json!([change("a.txt", 2)]));
}

/// 多すぎて、どこが変わったかを言えない変更。
pub(super) fn too_many_changes(root: &Path) -> FileChanges {
    let changes = FileChanges::of((0..3_000).map(|ix| root.join(format!("app/{ix}.php"))));
    assert!(changes.needs_rescan());
    changes
}

#[gpui_kit::test]
async fn too_many_changes_restart_both_php_servers_without_announcing_it(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(
        &pulling(&[diagnostic(0, "php")]),
        &pushing(&[diagnostic(1, "laravel")]),
    );
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(
        cx,
        window,
        &fixture.root.join("routes/web.php"),
        "<?php\n$a;\n",
    );
    wait_until(cx, |cx| diagnostics(cx, &editor).len() == 2);

    session.files_changed(cx, &too_many_changes(&fixture.root));
    wait_until(cx, |cx| {
        opened(&fixture.laravel_log).len() == 2
            && opened(&fixture.php_log).len() == 2
            && diagnostics(cx, &editor).len() == 2
    });

    for log in [&fixture.php_log, &fixture.laravel_log] {
        assert_eq!(logged(log, "initialize").len(), 2);
        assert_eq!(opened(log), ["web.php", "web.php"]);
    }
    // 起動し直したことも、古いサーバーを止めたことも知らせない。
    assert_eq!(*session.events.borrow(), [] as [Seen; 0]);
}

#[gpui_kit::test]
async fn a_restart_with_no_open_file_waits_until_one_is_opened(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).len() == 1 && opened(&fixture.php_log).len() == 1
    });
    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, cx| servers.close_document(&editor, cx));
    });

    session.files_changed(cx, &too_many_changes(&fixture.root));
    wait_until(cx, |cx| {
        !session.uses(cx, ServerKind::Laravel) && !session.uses(cx, ServerKind::Php)
    });
    assert_eq!(logged(&fixture.laravel_log, "initialize").len(), 1);
    assert_eq!(logged(&fixture.php_log, "initialize").len(), 1);

    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).len() == 2 && opened(&fixture.php_log).len() == 2
    });
    assert_eq!(logged(&fixture.laravel_log, "initialize").len(), 2);
    assert_eq!(logged(&fixture.php_log, "initialize").len(), 2);
    assert_eq!(session.laravel_enabled(), 0);
}

#[gpui_kit::test]
async fn laravel_lsp_is_rooted_at_an_app_in_a_subdirectory(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let app = fixture.root.join("backend");
    make_app(&app);
    fixture.add_php_runtime();
    fixture.install_php_server(&json!({}));
    fixture.install_laravel(&pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &app.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.php_log).is_empty()
    });

    let params = |log: &Path| logged(log, "initialize")[0]["params"].clone();
    let uri_of = |path: &Path| uri::from_path(path).unwrap().as_str().to_owned();
    let laravel = params(&fixture.laravel_log);
    assert_eq!(laravel["rootUri"], uri_of(&app));
    assert_eq!(laravel["workspaceFolders"][0]["uri"], uri_of(&app));
    assert_eq!(
        laravel["initializationOptions"]["pestGenerateDocBlocks"],
        json!(false)
    );
    assert_eq!(params(&fixture.php_log)["rootUri"], uri_of(&fixture.root));

    // 変更が関係あるかも、アプリのディレクトリから見て決める。
    session.files_changed(
        cx,
        &FileChanges::of([fixture.root.join("routes/web.php"), app.join(".env")]),
    );
    wait_until(cx, |_| {
        !logged(&fixture.laravel_log, "workspace/didChangeWatchedFiles").is_empty()
    });
    let sent = logged(&fixture.laravel_log, "workspace/didChangeWatchedFiles");
    assert_eq!(
        sent[0]["params"]["changes"],
        json!([{"uri": uri_of(&app.join(".env")), "type": 2}])
    );
}

#[gpui_kit::test]
async fn opening_a_template_first_still_asks_for_every_download_at_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_php_runtime();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| !session.events.borrow().is_empty());
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    cx.run_until_parked();
    assert_eq!(
        *session.events.borrow(),
        [Seen::Offer(vec![
            Package::PhpTasoLsp,
            Package::LaravelLsp,
            Package::HtmlClassTasoLsp
        ])]
    );
}

pub(super) fn publish(items: &[Value]) -> Value {
    json!({"method": "textDocument/publishDiagnostics", "params": {"diagnostics": items}})
}

pub(super) fn progress(token: &str, value: &Value) -> Value {
    json!({"method": "$/progress", "params": {"token": token, "value": value}})
}

pub(super) fn begin(token: &str, title: &str) -> Value {
    progress(token, &json!({"kind": "begin", "title": title}))
}

pub(super) fn end(token: &str) -> Value {
    progress(token, &json!({"kind": "end"}))
}

#[gpui_kit::test]
async fn php_taso_lsp_is_not_waited_for_before_it_reports_indexing(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    // 時計を進めずに待つ。
    test_wait::wait_until(cx, |_| !opened(&fixture.php_log).is_empty());

    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    // 進み具合を受け取れると伝えないと、サーバーは知らせない。
    assert_eq!(
        logged(&fixture.php_log, "initialize")[0]["params"]["capabilities"]["window"]["workDoneProgress"],
        true
    );
}

#[gpui_kit::test]
async fn nothing_is_sent_again_and_no_diagnostic_is_hidden_around_indexing(
    cx: &mut TestAppContext,
) {
    let mut unresolved = diagnostic(0, "not found");
    unresolved["code"] = "worse.unresolved_name".into();
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({
        "capabilities": {"textDocumentSync": 2},
        "send": {
            "textDocument/didOpen": [[
                begin("index", "Indexing workspace"),
                publish(&[unresolved]),
            ]],
            "textDocument/didSave": [[end("index")]],
        }
    }));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    wait_until(cx, |cx| {
        !diagnostics(cx, &editor).is_empty() && preparing(cx, &session) == ["php-taso-lsp"]
    });
    assert_eq!(diagnostics(cx, &editor), [(0, "not found".to_owned())]);

    session.saved(cx, &editor);
    wait_until(cx, |cx| preparing(cx, &session).is_empty());
    session.saved(cx, &editor);
    wait_until(cx, |_| {
        logged(&fixture.php_log, "textDocument/didSave").len() == 2
    });

    assert_eq!(
        logged(&fixture.php_log, "textDocument/didChange"),
        [] as [Value; 0]
    );
}

/// `path` の先頭を定義とする答え。
pub(super) fn first_line(path: &Path) -> Value {
    json!({
        "uri": uri::from_path(path).unwrap().as_str(),
        "range": {
            "start": {"line": 0, "character": 0},
            "end": {"line": 0, "character": 2}
        }
    })
}

pub(super) fn preparing(cx: &mut TestAppContext, session: &Session) -> Vec<&'static str> {
    cx.read(|cx| session.servers.read(cx).preparing())
}

#[gpui_kit::test]
async fn a_definition_asked_while_the_servers_start_is_answered_when_one_is_ready(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    fs::write(hold(&fixture.php_log), "").unwrap();
    fs::write(hold(&fixture.laravel_log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    assert_eq!(preparing(cx, &session), ["Laravel LSP", "php-taso-lsp"]);
    cx.read(|cx| {
        let lsp = editor.read(cx).lsp();
        // 待たせるのは定義だけ。
        assert!(lsp.completion_provider.is_none());
        assert!(lsp.hover_provider.is_none());
    });
    cx.executor().allow_parking();
    let answer = ask_definition(cx, window, &editor, 3);

    // 残りのサーバーの起動は待たない。
    fs::remove_file(hold(&fixture.php_log)).unwrap();
    wait_until(cx, |_| answer.is_ready());
    assert_eq!(answer.await.unwrap().len(), 1);
    assert_eq!(preparing(cx, &session), ["Laravel LSP"]);

    fs::remove_file(hold(&fixture.laravel_log)).unwrap();
    wait_until(cx, |cx| preparing(cx, &session).is_empty());
}

#[gpui_kit::test]
async fn a_definition_asked_while_the_server_starts_ends_if_it_fails(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.install_php_server(&json!({"exitOn": "initialize"}));
    fs::write(hold(&fixture.php_log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    cx.executor().allow_parking();
    let answer = ask_definition(cx, window, &editor, 3);

    fs::remove_file(hold(&fixture.php_log)).unwrap();
    wait_until(cx, |_| answer.is_ready());
    assert!(answer.await.is_err());
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    cx.read(|cx| assert!(editor.read(cx).lsp().definition_provider.is_none()));
}

/// ファイルを開くと `busy` を知らせて定義を 1 度だけ「ない」と答え、保存すると `ready` を知らせる
/// サーバーに、準備が終わる前から定義を尋ねる。
pub(super) async fn asks_again_when_ready(
    cx: &mut TestAppContext,
    fixture: &Fixture,
    (program, log): (&Path, &Path),
    (file, name): (&str, &str),
    busy: Value,
    ready: Value,
) {
    let path = fixture.root.join(file);
    let config = json!({
        "capabilities": {"textDocumentSync": 2},
        "send": {"textDocument/didOpen": [[busy]], "textDocument/didSave": [[ready]]},
        "answers": {"textDocument/definition": [null, first_line(&path)]},
    });
    script(program, log, &config);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, "ab cd\n");
    wait_until(cx, |cx| {
        !opened(log).is_empty() && preparing(cx, &session) == [name]
    });
    cx.executor().allow_parking();
    let answer = ask_definition(cx, window, &editor, 4);
    wait_until(cx, |_| logged(log, "textDocument/definition").len() == 1);
    cx.run_until_parked();
    // 時間が経っても、準備が終わったと知らされるまでは答えない。
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert!(!answer.is_ready());

    session.saved(cx, &editor);
    wait_until(cx, |_| answer.is_ready());
    assert_eq!(answer.await.unwrap().len(), 1);
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_eq!(logged(log, "textDocument/definition").len(), 2);
}

#[gpui_kit::test]
async fn an_empty_definition_is_asked_again_when_php_taso_lsp_finishes_indexing(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    asks_again_when_ready(
        cx,
        &fixture,
        (&fixture.php_server(), &fixture.php_log),
        ("web.php", "php-taso-lsp"),
        begin("index", "Indexing workspace"),
        end("index"),
    )
    .await;
}

#[gpui_kit::test]
async fn an_empty_definition_is_asked_again_when_rust_analyzer_has_loaded_the_project(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let status = |quiescent: bool| {
        json!({
            "method": "experimental/serverStatus",
            "params": {"health": "ok", "quiescent": quiescent}
        })
    };
    asks_again_when_ready(
        cx,
        &fixture,
        (
            &fixture.bin.join("rust-analyzer"),
            &fixture.root.with_file_name("rust.log"),
        ),
        ("main.rs", "rust-analyzer"),
        status(false),
        status(true),
    )
    .await;
}

#[gpui_kit::test]
async fn a_definition_is_asked_again_when_the_content_was_modified_meanwhile(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    let path = fixture.root.join("web.php");
    let modified = json!({"error": {"code": -32801, "message": "content modified"}});
    let failed = json!({"error": {"code": -32603, "message": "internal error"}});
    fixture.install_php_server(&json!({
        "answers": {"textDocument/definition": [modified, first_line(&path), failed]},
    }));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &path, "ab cd\n");
    wait_until(cx, |cx| preparing(cx, &session).is_empty());
    cx.executor().allow_parking();

    assert_eq!(
        ask_definition(cx, window, &editor, 4).await.unwrap().len(),
        1
    );
    // ほかの失敗では、尋ね直さない。
    assert!(ask_definition(cx, window, &editor, 1).await.is_err());
    assert_eq!(logged(&fixture.php_log, "textDocument/definition").len(), 3);
}

#[gpui_kit::test]
async fn rust_analyzer_is_told_about_changed_files_and_is_not_restarted(cx: &mut TestAppContext) {
    const CHANGED: &str = "workspace/didChangeWatchedFiles";
    let fixture = Fixture::empty();
    let log = fixture.root.with_file_name("rust.log");
    script(&fixture.bin.join("rust-analyzer"), &log, &json!({}));
    let main = fixture.root.join("main.rs");
    let old = fixture.root.join("old.rs");
    fs::write(&main, "").unwrap();
    fs::write(&old, "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &main, "");
    wait_until(cx, |_| opened(&log) == ["main.rs"]);
    // 引き受けると伝えないと、rust-analyzer が自分で見張り、準備に時間がかかる。
    assert_eq!(
        logged(&log, "initialize")[0]["params"]["capabilities"]["workspace"]["didChangeWatchedFiles"]
            ["dynamicRegistration"],
        true
    );

    session.files_changed(
        cx,
        &FileChanges::of([main.clone(), fixture.root.join("logo.png")]),
    );
    wait_until(cx, |_| logged(&log, CHANGED).len() == 1);
    session.files_changed(cx, &too_many_changes(&fixture.root));
    wait_until(cx, |_| logged(&log, CHANGED).len() == 2);

    let sent: Vec<Vec<String>> = logged(&log, CHANGED)
        .iter()
        .map(|message| {
            let changes = message["params"]["changes"].as_array().unwrap();
            changes
                .iter()
                .map(|change| change["uri"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect();
    let uri = |path: &Path| uri::from_path(path).unwrap().as_str().to_owned();
    assert_eq!(sent, [vec![uri(&main)], vec![uri(&main), uri(&old)]]);
    assert_eq!(logged(&log, "initialize").len(), 1);
}

/// `code` の付いた診断。
fn coded(line: u32, code: &str) -> Value {
    let mut diagnostic = diagnostic(line, code);
    diagnostic["code"] = code.into();
    diagnostic
}

fn unbootable_notices(session: &Session) -> usize {
    session.count(|seen| {
        matches!(seen, Seen::Notice(text) if text.starts_with("Laravel のアプリを起動できません"))
    })
}

#[gpui_kit::test]
async fn diagnostics_that_need_the_app_wait_until_laravel_lsp_has_started_it(
    cx: &mut TestAppContext,
) {
    let mut laravel = pushing(&[coded(0, "env"), coded(1, "route")]);
    laravel["results"]["laravel/data"] = json!([{"key": "base_path", "path": "/app"}]);
    let fixture = Fixture::laravel(&json!({}), &laravel);
    // 答えを待たせるファイルは、設定に書いてから置く。
    let held = fixture.root.join("held");
    laravel["holdAnswer"]["laravel/data"] = held.to_str().unwrap().into();
    // 答えを待たせている間は次を読まないので、診断は、尋ねられたときに先に送る。
    let file = fixture.root.join("routes/web.php");
    laravel["send"]["laravel/data"] = json!([[{
        "method": "textDocument/publishDiagnostics",
        "params": {
            "uri": uri::from_path(&file).unwrap().as_str(),
            "diagnostics": [coded(0, "env"), coded(1, "route")]
        }
    }]]);
    laravel.as_object_mut().unwrap().remove("publish");
    fixture.install_laravel(&laravel);
    fs::write(&held, "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &file, "<?php\n$a;\n");

    let shows = |cx: &mut TestAppContext, code: &str| {
        let shown = diagnostics(cx, &editor);
        shown.iter().any(|(_, message)| message == code)
    };
    wait_until(cx, |cx| shows(cx, "env"));
    assert!(!shows(cx, "route"));

    fs::remove_file(&held).unwrap();
    wait_until(cx, |cx| shows(cx, "route"));
    assert!(shows(cx, "env"));
    assert_eq!(unbootable_notices(&session), 0);
}

#[gpui_kit::test]
async fn laravel_lsp_restarts_once_an_app_that_could_not_start_does(cx: &mut TestAppContext) {
    let mut laravel = pushing(&[coded(0, "env"), coded(1, "route")]);
    // 2 度目は、まだ起動できない。3 度目に起動できる。
    laravel["answers"]["laravel/data"] = json!([[], []]);
    laravel["results"]["laravel/data"] = json!([{"key": "base_path", "path": "/app"}]);
    let fixture = Fixture::laravel(&json!({}), &laravel);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let file = fixture.root.join("routes/web.php");
    let editor = session.open(cx, window, &file, "<?php\n$a;\n");
    let has_env =
        |cx: &mut TestAppContext| diagnostics(cx, &editor).contains(&(0, "env".to_owned()));
    wait_until(cx, |cx| unbootable_notices(&session) == 1 && has_env(cx));
    assert!(!diagnostics(cx, &editor).contains(&(1, "route".to_owned())));

    let log = &fixture.laravel_log;
    let failed = |cx: &mut TestAppContext| {
        cx.update(|cx| session.servers.read(cx).laravel_data.has_failed())
    };
    let retry = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            session
                .servers
                .update(cx, LanguageServers::retry_laravel_app);
        });
    };
    retry(cx);
    wait_until(cx, |cx| {
        logged(log, "laravel/data").len() == 2 && failed(cx)
    });
    // 知らせは繰り返さず、サーバーもそのまま使う。
    assert_eq!(unbootable_notices(&session), 1);
    assert_eq!(logged(log, "initialize").len(), 1);
    let told = logged(log, "workspace/didChangeWatchedFiles");
    let uri = told[0]["params"]["changes"][0]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/config/app.php"), "{uri}");

    retry(cx);
    wait_until(cx, |_| logged(log, "initialize").len() == 2);
}

#[gpui_kit::test]
async fn an_app_that_starts_is_not_asked_about_again(cx: &mut TestAppContext) {
    let mut laravel = pushing(&[coded(1, "route")]);
    laravel["results"]["laravel/data"] = json!([{"key": "base_path", "path": "/app"}]);
    let fixture = Fixture::laravel(&json!({}), &laravel);
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let file = fixture.root.join("routes/web.php");
    let editor = session.open(cx, window, &file, "<?php\n$a;\n");
    wait_until(cx, |cx| {
        diagnostics(cx, &editor).contains(&(1, "route".to_owned()))
    });

    cx.update(|cx| {
        session
            .servers
            .update(cx, LanguageServers::retry_laravel_app);
    });
    session.files_changed(cx, &FileChanges::of([fixture.root.join(".env")]));
    let log = &fixture.laravel_log;
    wait_until(cx, |_| {
        !logged(log, "workspace/didChangeWatchedFiles").is_empty()
    });
    assert_eq!(logged(log, "laravel/data").len(), 1);
    assert_eq!(logged(log, "workspace/didChangeWatchedFiles").len(), 1);
}

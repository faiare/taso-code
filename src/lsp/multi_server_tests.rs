//! 1 つのファイルを複数の言語サーバー（Phpactor と Laravel LSP）に見せる結合テスト。
//! `node` を置かないので、Intelephense は使えず、Phpactor が主として動く。Intelephense との
//! 併用は `super::php_servers_tests` で確かめる。
//!
//! どれも偽のサーバー（`super::tests::fake_language_server`）を動かす。Phpactor は偽の `php` を、
//! Intelephense は偽の `node` を、Laravel LSP はインストール先に置いたスクリプトを通す。
//! ネットワークは使わない。どのスクリプトも、受け取った `XDG_CACHE_HOME`・`XDG_CONFIG_HOME`・
//! 引数をログの隣のファイルに書く。

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::input::{EditorState, GoToDefinition};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Subscription, TestAppContext};
use lsp_types::{CompletionContext, CompletionResponse, CompletionTriggerKind, Position};
use serde_json::{Value, json};

use super::tests::{hold, logged, new_editor, open_tabs_window, open_window, wait_until};
use super::{Encoding, LanguageServers, LanguageServersEvent, Package, ServerKind, download, uri};
use crate::editor_scroll::tests::assert_centered;
use crate::file_watcher::FileChanges;
use crate::notifications::Notice;

pub(super) const OPEN: &str = "textDocument/didOpen";

pub(super) struct Fixture {
    /// 消えないよう持っておく。
    _dir: tempfile::TempDir,
    /// プロジェクトのルート。
    pub(super) root: PathBuf,
    pub(super) bin: PathBuf,
    pub(super) servers_dir: PathBuf,
    pub(super) phpactor_log: PathBuf,
    pub(super) laravel_log: PathBuf,
    pub(super) intelephense_log: PathBuf,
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
             printf '%s' \"${{XDG_CACHE_HOME-}}\" > '{}'\n\
             printf '%s' \"${{XDG_CONFIG_HOME-}}\" > '{}'\n\
             printf '%s' \"${{1-}}\" > '{}'\n\
             printf '%s\\n' \"$@\" > '{}'\n\
             exec '{}' --exact lsp::tests::fake_language_server --nocapture -q\n",
            hold(log).display(),
            log.display(),
            cache_home_file(log).display(),
            config_home_file(log).display(),
            argument_file(log).display(),
            arguments_file(log).display(),
            std::env::current_exe().unwrap().display()
        ),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// `log` のサーバーが受け取った `XDG_CACHE_HOME` を書くファイル。
fn cache_home_file(log: &Path) -> PathBuf {
    log.with_extension("cache-home")
}

/// `log` のサーバーが受け取った `XDG_CONFIG_HOME` を書くファイル。
pub(super) fn config_home_file(log: &Path) -> PathBuf {
    log.with_extension("config-home")
}

/// `log` のサーバーが受け取った最初の引数を書くファイル。
pub(super) fn argument_file(log: &Path) -> PathBuf {
    log.with_extension("argument")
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
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("project");
        let bin = base.join("bin");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&bin).unwrap();
        Self {
            root,
            bin,
            servers_dir: base.join("servers"),
            phpactor_log: base.join("phpactor.log"),
            laravel_log: base.join("laravel.log"),
            intelephense_log: base.join("intelephense.log"),
            _dir: dir,
        }
    }

    /// ルートが Laravel のアプリで、両方のサーバーをインストールしたプロジェクト。
    pub(super) fn laravel(phpactor: &Value, laravel: &Value) -> Self {
        let fixture = Self::empty();
        make_app(&fixture.root);
        fixture.add_php(phpactor);
        fixture.install_phpactor();
        fixture.install_laravel(laravel);
        fixture
    }

    /// 偽の `php`。引数（`phpactor.phar` など）は読まずに、偽のサーバーになる。
    pub(super) fn add_php(&self, phpactor: &Value) {
        script(&self.bin.join("php"), &self.phpactor_log, phpactor);
    }

    pub(super) fn installed_file(&self, package: Package, slug: &str, marker: &str) -> PathBuf {
        let version = download::artifact(package).unwrap().version;
        self.servers_dir.join(slug).join(version).join(marker)
    }

    pub(super) fn install_phpactor(&self) {
        let phar = self.installed_file(Package::Phpactor, "phpactor", "phpactor.phar");
        fs::create_dir_all(phar.parent().unwrap()).unwrap();
        fs::write(phar, "").unwrap();
    }

    pub(super) fn install_laravel(&self, config: &Value) {
        let program = self.installed_file(Package::LaravelLsp, "laravel-lsp", "laravel-lsp");
        script(&program, &self.laravel_log, config);
    }

    /// 偽の `node`。引数（`intelephense.js` など）は読まずに、偽のサーバーになる。
    pub(super) fn add_node(&self, intelephense: &Value) {
        script(&self.bin.join("node"), &self.intelephense_log, intelephense);
    }

    pub(super) fn install_intelephense(&self) {
        let script = self.installed_file(
            Package::Intelephense,
            "intelephense",
            "package/lib/intelephense.js",
        );
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(script, "").unwrap();
    }

    pub(super) fn start(&self, cx: &mut TestAppContext) -> Session {
        let servers = cx.update(|cx| {
            cx.new(|_| {
                let mut servers =
                    LanguageServers::new(self.root.clone(), Some(self.servers_dir.clone()));
                // 利用者の PHP や `PATH` を使わない。
                servers.search_path = vec![self.bin.clone()];
                servers
            })
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let shown = Rc::new(RefCell::new(Vec::new()));
        let ready = Rc::new(RefCell::new(Vec::new()));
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
            let ready = ready.clone();
            cx.subscribe(&servers, move |_, event: &LanguageServersEvent, _| {
                events.borrow_mut().push(match event {
                    LanguageServersEvent::OfferDownload(offer) => {
                        ready.borrow_mut().push(offer.phpactor_ready);
                        Seen::Offer(offer.items.iter().map(|item| item.package).collect())
                    }
                    LanguageServersEvent::OpenLocation { path, encoding, .. } => {
                        Seen::Open(path.clone(), *encoding)
                    }
                    LanguageServersEvent::MovedWithin { from, .. } => Seen::MovedWithin(*from),
                });
            })
        });
        Session {
            servers,
            events,
            shown,
            ready,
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
}

pub(super) struct Session {
    pub(super) servers: Entity<LanguageServers>,
    pub(super) events: Rc<RefCell<Vec<Seen>>>,
    /// 知らせの種類を含む表示（`Debug`）。
    pub(super) shown: Rc<RefCell<Vec<String>>>,
    /// ダウンロードの確認ごとの `phpactor_ready`。
    pub(super) ready: Rc<RefCell<Vec<bool>>>,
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
        cx.update(|cx| self.servers.update(cx, |servers, _| servers.saved(editor)));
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

/// `node` がないプロジェクトで出る、Phpactor を使うという知らせ。
fn uses_phpactor_instead() -> Seen {
    Seen::Notice(
        "PHP には Phpactor を使います: Node.js を入れると、型をより詳しく追える Intelephense を使えます\
         （無料。PATH に Node.js が見つかりませんでした）。"
            .to_owned(),
    )
}

/// Laravel LSP が使えるようになった知らせか。
pub(super) fn is_laravel_enabled(seen: &Seen) -> bool {
    matches!(seen, Seen::Notice(text) if text.starts_with("Laravel LSP を有効にしました: "))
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

/// 診断を問い合わせて `items` を答える、UTF-16 のサーバー（Phpactor の役）。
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
async fn php_files_of_a_laravel_app_go_to_both_servers_and_blade_only_to_laravel_lsp(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let php = session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    session.open(
        cx,
        window,
        &fixture.root.join("resources/views/home.blade.php"),
        "<div></div>\n",
    );
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).len() == 2 && !opened(&fixture.phpactor_log).is_empty()
    });
    // 保存の知らせが届けば、それより前に送ったものはすべて届いている。
    session.saved(cx, &php);
    wait_until(cx, |_| {
        !logged(&fixture.phpactor_log, "textDocument/didSave").is_empty()
    });

    let mut laravel = opened(&fixture.laravel_log);
    laravel.sort();
    assert_eq!(laravel, ["home.blade.php", "web.php"]);
    assert_eq!(opened(&fixture.phpactor_log), ["web.php"]);
}

#[gpui_kit::test]
async fn a_blade_file_alone_starts_phpactor_but_is_not_shown_to_it(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |cx| {
        opened(&fixture.laravel_log).len() == 1
            && cx.update(|cx| {
                matches!(
                    session.servers.read(cx).servers.get(&ServerKind::Php),
                    Some(super::Server::Running(_))
                )
            })
    });
    assert_eq!(opened(&fixture.laravel_log), ["home.blade.php"]);
    assert!(session.uses(cx, ServerKind::Php));

    // 後から開いた PHP のファイルだけが、Phpactor に届く。
    session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    wait_until(cx, |_| !opened(&fixture.phpactor_log).is_empty());
    assert_eq!(opened(&fixture.phpactor_log), ["web.php"]);
}

#[gpui_kit::test]
async fn a_php_project_without_laravel_uses_only_phpactor(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    fs::write(fixture.root.join("composer.json"), r#"{"require":{}}"#).unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), "<?php\n");
    wait_until(cx, |_| !opened(&fixture.phpactor_log).is_empty());

    assert_eq!(opened(&fixture.phpactor_log), ["index.php"]);
    assert!(!session.uses(cx, ServerKind::Laravel));
    assert!(!fixture.laravel_log.exists());
    assert_eq!(session.laravel_enabled(), 0);
}

#[gpui_kit::test]
async fn diagnostics_of_both_servers_are_shown_together_in_order_of_position(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::laravel(
        &pulling(&[diagnostic(2, "phpactor")]),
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
            (2, "phpactor".to_owned()),
            (3, "laravel 3".to_owned())
        ]
    );
}

#[gpui_kit::test]
async fn when_one_server_exits_the_other_keeps_serving_the_file(cx: &mut TestAppContext) {
    let mut laravel = answering(pushing(&[diagnostic(1, "laravel")]), "from laravel");
    // 保存の知らせを受けたら落ちる。
    laravel["exitOn"] = "textDocument/didSave".into();
    let fixture = Fixture::laravel(
        &answering(pulling(&[diagnostic(0, "phpactor")]), "from phpactor"),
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
        ["from phpactor", "from laravel"]
    );

    session.saved(cx, &editor);
    wait_until(cx, |cx| diagnostics(cx, &editor).len() == 1);

    assert_eq!(diagnostics(cx, &editor), [(0, "phpactor".to_owned())]);
    assert_eq!(
        completion_labels(cx, window, &editor).await,
        ["from phpactor"]
    );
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
    let [instead, notice] = notices.as_slice() else {
        panic!("{notices:?}");
    };
    assert_eq!(Seen::Notice(instead.clone()), uses_phpactor_instead());
    assert!(notice.starts_with("Laravel LSP を使えません: "), "{notice}");
    assert!(notice.contains("fake server crashed"), "{notice}");

    // 残ったサーバーには、編集も届き続ける。
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |editor, cx| editor.insert(" ", window, cx));
    })
    .unwrap();
    wait_until(cx, |_| {
        !logged(&fixture.phpactor_log, "textDocument/didChange").is_empty()
    });
    assert_eq!(
        logged(&fixture.phpactor_log, "textDocument/didChange").len(),
        1
    );
}

#[gpui_kit::test]
async fn each_server_receives_positions_in_its_own_encoding(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let text = "<?php\n$名前 = route('x');\n";
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), text);
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.phpactor_log).is_empty()
    });
    cx.executor().allow_parking();

    // 「$名前 = 」の後ろ。文字では 6、UTF-8 では 10 バイト。
    let offset = text.find("route").unwrap();
    let asked = ask_definition(cx, window, &editor, offset);
    wait_until(cx, |_| {
        !logged(&fixture.laravel_log, "textDocument/definition").is_empty()
            && !logged(&fixture.phpactor_log, "textDocument/definition").is_empty()
    });
    drop(asked);

    let position =
        |log: &Path| logged(log, "textDocument/definition")[0]["params"]["position"].clone();
    assert_eq!(
        position(&fixture.laravel_log),
        json!({"line": 1, "character": 10})
    );
    assert_eq!(
        position(&fixture.phpactor_log),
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
            && !logged(&fixture.phpactor_log, "textDocument/didChange").is_empty()
    });
    let start = |log: &Path| {
        logged(log, "textDocument/didChange")[0]["params"]["contentChanges"][0]["range"]["start"]
            ["character"]
            .clone()
    };
    assert_eq!(start(&fixture.laravel_log), 10);
    assert_eq!(start(&fixture.phpactor_log), 6);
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
    fixture.add_php(&json!({"results": {"textDocument/definition": null}}));
    fixture.install_phpactor();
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
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.phpactor_log).is_empty()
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
async fn going_to_a_definition_in_the_same_file_centers_its_line(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let path = fixture.root.join("long.php");
    fs::write(&path, format!("<?php\n{}", "$a;\n".repeat(300))).unwrap();
    fixture.add_php(&json!({"results": {"textDocument/definition": {
        "uri": uri::from_path(&path).unwrap().as_str(),
        "range": {
            "start": {"line": 150, "character": 0},
            "end": {"line": 150, "character": 2}
        }
    }}}));
    fixture.install_phpactor();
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
    fixture.add_php(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| session.events.borrow().len() == 2);
    // 尋ねている間に開いたファイルでは、重ねて尋ねない。
    session.open(cx, window, &fixture.root.join("routes/api.php"), "<?php\n");
    cx.run_until_parked();

    assert_eq!(
        *session.events.borrow(),
        [
            uses_phpactor_instead(),
            Seen::Offer(vec![Package::Phpactor, Package::LaravelLsp])
        ]
    );
    assert_eq!(*session.ready.borrow(), [false]);

    // インストール済みのものは取得しないので、置いてから許可すると、ネットワークを使わない。
    fixture.install_phpactor();
    fixture.install_laravel(&pushing(&[]));
    cx.update(|cx| {
        session.servers.update(cx, |servers, cx| {
            servers.download(Package::Phpactor, cx);
            servers.download(Package::LaravelLsp, cx);
        });
    });
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).len() == 2 && opened(&fixture.phpactor_log).len() == 2
    });

    assert_eq!(opened(&fixture.phpactor_log).len(), 2);
    assert_eq!(opened(&fixture.laravel_log).len(), 2);
    assert_eq!(session.laravel_enabled(), 1);
}

#[gpui_kit::test]
async fn only_the_missing_server_is_offered_while_the_installed_one_starts(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_php(&json!({}));
    fixture.install_phpactor();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        session.events.borrow().len() == 2 && !opened(&fixture.phpactor_log).is_empty()
    });

    assert_eq!(
        *session.events.borrow(),
        [
            uses_phpactor_instead(),
            Seen::Offer(vec![Package::LaravelLsp])
        ]
    );
    assert_eq!(*session.ready.borrow(), [true]);
    assert_eq!(opened(&fixture.phpactor_log), ["web.php"]);
}

#[gpui_kit::test]
async fn without_php_it_is_reported_only_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.install_phpactor();
    fixture.install_laravel(&pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| !session.events.borrow().is_empty());
    session.open(cx, window, &fixture.root.join("routes/api.php"), "<?php\n");
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    cx.run_until_parked();

    let events = session.events.borrow();
    let [Seen::Notice(message)] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert!(message.contains("PHP"), "{message}");
    assert!(!fixture.phpactor_log.exists());
    assert!(!fixture.laravel_log.exists());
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
        opened(&fixture.laravel_log).len() == 2 && opened(&fixture.phpactor_log).len() == 2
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
            && !logged(&fixture.phpactor_log, "textDocument/didSave").is_empty()
    });

    let sent = logged(&fixture.laravel_log, "workspace/didChangeWatchedFiles");
    assert_eq!(sent.len(), 1, "{sent:?}");
    let expected: Vec<Value> = [".env", "resources/views/home.blade.php", "routes/web.php"]
        .iter()
        .map(|path| json!({"uri": uri::from_path(&root.join(path)).unwrap().as_str(), "type": 2}))
        .collect();
    assert_eq!(sent[0]["params"]["changes"], Value::Array(expected));
    assert_eq!(
        logged(&fixture.phpactor_log, "workspace/didChangeWatchedFiles"),
        [] as [Value; 0]
    );
}

/// 多すぎて、どこが変わったかを言えない変更。
pub(super) fn too_many_changes(root: &Path) -> FileChanges {
    let changes = FileChanges::of((0..3_000).map(|ix| root.join(format!("app/{ix}.php"))));
    assert!(changes.needs_rescan());
    changes
}

#[gpui_kit::test]
async fn too_many_changes_restart_laravel_lsp_without_announcing_it(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(
        &pulling(&[diagnostic(0, "phpactor")]),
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
        opened(&fixture.laravel_log).len() == 2 && diagnostics(cx, &editor).len() == 2
    });

    assert_eq!(logged(&fixture.laravel_log, "initialize").len(), 2);
    assert_eq!(opened(&fixture.laravel_log), ["web.php", "web.php"]);
    assert_eq!(diagnostics(cx, &editor).len(), 2);
    assert_eq!(logged(&fixture.phpactor_log, "initialize").len(), 1);
    assert_eq!(opened(&fixture.phpactor_log), ["web.php"]);
    // 起動し直したことも、古いサーバーを止めたことも知らせない。
    assert_eq!(*session.events.borrow(), [uses_phpactor_instead()]);
}

#[gpui_kit::test]
async fn a_restart_with_no_open_file_waits_until_one_is_opened(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| opened(&fixture.laravel_log).len() == 1);
    cx.update(|cx| {
        session
            .servers
            .update(cx, |servers, _| servers.close_document(&editor));
    });

    session.files_changed(cx, &too_many_changes(&fixture.root));
    wait_until(cx, |cx| !session.uses(cx, ServerKind::Laravel));
    assert!(!session.uses(cx, ServerKind::Laravel));
    assert_eq!(logged(&fixture.laravel_log, "initialize").len(), 1);

    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| opened(&fixture.laravel_log).len() == 2);
    assert_eq!(logged(&fixture.laravel_log, "initialize").len(), 2);
    assert_eq!(session.laravel_enabled(), 0);
}

#[gpui_kit::test]
async fn laravel_lsp_is_rooted_at_an_app_in_a_subdirectory(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    let app = fixture.root.join("backend");
    make_app(&app);
    fixture.add_php(&json!({}));
    fixture.install_phpactor();
    fixture.install_laravel(&pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &app.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.laravel_log).is_empty() && !opened(&fixture.phpactor_log).is_empty()
    });

    let params = |log: &Path| logged(log, "initialize")[0]["params"].clone();
    let uri_of = |path: &Path| uri::from_path(path).unwrap().as_str().to_owned();
    let laravel = params(&fixture.laravel_log);
    assert_eq!(laravel["rootUri"], uri_of(&app));
    assert_eq!(laravel["workspaceFolders"][0]["uri"], uri_of(&app));
    assert_eq!(
        laravel["initializationOptions"],
        json!({"pestGenerateDocBlocks": false})
    );
    assert_eq!(
        params(&fixture.phpactor_log)["rootUri"],
        uri_of(&fixture.root)
    );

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
async fn opening_a_template_first_still_asks_for_both_downloads_at_once(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    make_app(&fixture.root);
    fixture.add_php(&json!({}));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    wait_until(cx, |_| session.events.borrow().len() == 2);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    cx.run_until_parked();
    assert_eq!(
        *session.events.borrow(),
        [
            uses_phpactor_instead(),
            Seen::Offer(vec![Package::Phpactor, Package::LaravelLsp])
        ]
    );
}

/// Phpactor の、クラスや関数が見つからないという診断。
fn unresolved(line: u32, message: &str) -> Value {
    let mut diagnostic = diagnostic(line, message);
    diagnostic["code"] = "worse.unresolved_name".into();
    diagnostic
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

/// 最初のファイルを開くと索引を作り始め、2 回目の保存で終える Phpactor。
fn indexing_phpactor() -> Value {
    let checked_again = publish(&[unresolved(1, "still unresolved")]);
    json!({
        "capabilities": {"textDocumentSync": 2},
        "send": {
            "textDocument/didOpen": [
                [
                    begin("index", "Indexing workspace"),
                    publish(&[
                        unresolved(0, "not indexed yet"),
                        diagnostic(1, "syntax"),
                        {
                            let mut other = diagnostic(2, "another code");
                            other["code"] = "worse.missing_return_type".into();
                            other
                        },
                    ]),
                ],
                [publish(&[unresolved(0, "not indexed yet"), diagnostic(1, "syntax")])],
            ],
            "textDocument/didSave": [
                // 別の進み具合が終わっても、索引はまだできていない。
                [
                    begin("optimise", "optimising index"),
                    end("optimise"),
                    end("unknown"),
                    publish(&[unresolved(0, "not indexed yet"), diagnostic(1, "after optimising")]),
                ],
                [end("index")],
            ],
            "textDocument/didChange": [[checked_again.clone()], [checked_again]],
        }
    })
}

#[gpui_kit::test]
async fn unresolved_names_are_hidden_until_indexing_ends_and_open_files_are_checked_again(
    cx: &mut TestAppContext,
) {
    let phpactor = indexing_phpactor();
    let fixture = Fixture::laravel(&phpactor, &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let web_text = "<?php\n$a;\n$b;\n";
    let api_text = "<?php\n$c;\n";
    let web = session.open(cx, window, &fixture.root.join("routes/web.php"), web_text);
    wait_until(cx, |cx| diagnostics(cx, &web).len() == 2);
    assert_eq!(
        diagnostics(cx, &web),
        [(1, "syntax".to_owned()), (2, "another code".to_owned())]
    );
    let api = session.open(cx, window, &fixture.root.join("routes/api.php"), api_text);
    wait_until(cx, |cx| diagnostics(cx, &api).len() == 1);
    assert_eq!(diagnostics(cx, &api), [(1, "syntax".to_owned())]);
    // Phpactor に見せないファイルは、送り直さない。
    session.open(cx, window, &fixture.root.join("home.blade.php"), "<div>\n");
    // 進み具合を受け取れると伝えないと、サーバーは知らせない。
    assert_eq!(
        logged(&fixture.phpactor_log, "initialize")[0]["params"]["capabilities"]["window"]["workDoneProgress"],
        true
    );

    // 保存は、ファイルを見せ終えたサーバーにだけ知らせる。最後に数えるので、起動を待っておく。
    wait_until(cx, |_| {
        opened(&fixture.laravel_log).contains(&"web.php".to_owned())
    });

    session.saved(cx, &web);
    wait_until(cx, |cx| {
        diagnostics(cx, &web) == [(1, "after optimising".to_owned())]
    });
    assert_eq!(diagnostics(cx, &web), [(1, "after optimising".to_owned())]);

    session.saved(cx, &web);
    wait_until(cx, |cx| {
        [&web, &api]
            .iter()
            .all(|editor| diagnostics(cx, editor) == [(1, "still unresolved".to_owned())])
    });
    assert_eq!(diagnostics(cx, &web), [(1, "still unresolved".to_owned())]);
    assert_eq!(diagnostics(cx, &api), [(1, "still unresolved".to_owned())]);

    // 保存の知らせが届けば、それより前に送ったものはすべて届いている。
    session.saved(cx, &web);
    wait_until(cx, |_| {
        logged(&fixture.phpactor_log, "textDocument/didSave").len() == 3
            && logged(&fixture.laravel_log, "textDocument/didSave").len() == 3
    });

    let log = fs::read_to_string(&fixture.phpactor_log).unwrap();
    let methods: Vec<String> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["method"].clone())
        .filter_map(|method| method.as_str().map(str::to_owned))
        .filter(|method| {
            ["textDocument/didSave", "textDocument/didChange"].contains(&method.as_str())
        })
        .collect();
    // 送り直すのは索引が終わった後（2 回目の保存の後）だけで、ファイルごとに 1 回。
    assert_eq!(
        methods,
        [
            "textDocument/didSave",
            "textDocument/didSave",
            "textDocument/didChange",
            "textDocument/didChange",
            "textDocument/didSave",
        ]
    );
    let resent: Vec<Value> = logged(&fixture.phpactor_log, "textDocument/didChange")
        .iter()
        .map(|message| message["params"].clone())
        .collect();
    let full = |path: &str, text: &str| {
        let uri = uri::from_path(&fixture.root.join(path)).unwrap();
        json!({
            "textDocument": {"uri": uri.as_str(), "version": 2},
            "contentChanges": [{"text": text}]
        })
    };
    assert_eq!(
        resent,
        [
            full("routes/web.php", web_text),
            full("routes/api.php", api_text)
        ]
    );
    assert_eq!(
        logged(&fixture.laravel_log, "textDocument/didChange"),
        [] as [Value; 0]
    );
}

#[gpui_kit::test]
async fn phpactor_is_not_asked_for_definitions_where_there_is_no_name(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let text = "<?php\n/** */\nroute();\n";
    let editor = session.open(cx, window, &fixture.root.join("routes/web.php"), text);
    wait_until(cx, |_| {
        !opened(&fixture.phpactor_log).is_empty() && !opened(&fixture.laravel_log).is_empty()
    });
    let asked = |log: &Path| logged(log, "textDocument/definition").len();

    // Laravel LSP には、どこでも尋ねる。
    let comment = ask_definition(cx, window, &editor, text.find("**").unwrap());
    wait_until(cx, |_| asked(&fixture.laravel_log) == 1);
    let name = ask_definition(cx, window, &editor, text.find("route").unwrap());
    wait_until(cx, |_| {
        asked(&fixture.laravel_log) == 2 && asked(&fixture.phpactor_log) > 0
    });
    assert_eq!(
        logged(&fixture.phpactor_log, "textDocument/definition")[0]["params"]["position"],
        json!({"line": 2, "character": 0})
    );
    drop((comment, name));
}

#[gpui_kit::test]
async fn only_phpactor_is_given_the_place_of_its_index(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.phpactor_log).is_empty() && !opened(&fixture.laravel_log).is_empty()
    });

    let cache_home = |log: &Path| fs::read_to_string(cache_home_file(log)).unwrap();
    let index = fixture.installed_file(Package::Phpactor, "phpactor", "cache-1");
    assert_eq!(cache_home(&fixture.phpactor_log), index.to_str().unwrap());
    // Laravel LSP には、アプリの環境のまま。
    assert_eq!(
        cache_home(&fixture.laravel_log),
        std::env::var("XDG_CACHE_HOME").unwrap_or_default()
    );
}

#[gpui_kit::test]
async fn only_phpactor_is_given_the_stubs_for_laravel(cx: &mut TestAppContext) {
    let fixture = Fixture::laravel(&json!({}), &pushing(&[]));
    fs::create_dir_all(fixture.root.join("config")).unwrap();
    fs::write(
        fixture.root.join("config/app.php"),
        "<?php\nreturn [\n    'aliases' => [\n        'DB' => Illuminate\\Support\\Facades\\DB::class,\n    ],\n];\n",
    )
    .unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("routes/web.php"), "<?php\n");
    wait_until(cx, |_| {
        !opened(&fixture.phpactor_log).is_empty() && !opened(&fixture.laravel_log).is_empty()
    });

    let config_home = |log: &Path| fs::read_to_string(config_home_file(log)).unwrap();
    let given = PathBuf::from(config_home(&fixture.phpactor_log));
    assert!(given.starts_with(&fixture.servers_dir), "{given:?}");
    let config = fs::read_to_string(given.join("phpactor/phpactor.json")).unwrap();
    let config: Value = serde_json::from_str(&config).unwrap();
    let stubs = config["indexer.stub_paths"].as_array().unwrap();
    let index = Path::new(stubs.last().unwrap().as_str().unwrap());
    let aliases = fs::read_to_string(index.join("aliases.php")).unwrap();
    assert!(
        aliases.contains("class DB extends \\Illuminate\\Support\\Facades\\DB {}"),
        "{aliases}"
    );
    // 不具合を直すスクリプトを通す。
    let script = PathBuf::from(fs::read_to_string(argument_file(&fixture.phpactor_log)).unwrap());
    assert_eq!(script.file_name().unwrap(), "launcher.php");
    assert!(script.with_file_name("phpactor.phar").is_file());
    assert!(script.is_file());
    // Laravel LSP には、アプリの環境のまま。
    assert_eq!(
        config_home(&fixture.laravel_log),
        std::env::var("XDG_CONFIG_HOME").unwrap_or_default()
    );
}

#[gpui_kit::test]
async fn a_php_project_without_laravel_keeps_the_config_of_the_user(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.add_php(&json!({}));
    fixture.install_phpactor();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    session.open(cx, window, &fixture.root.join("index.php"), "<?php\n");
    wait_until(cx, |_| !opened(&fixture.phpactor_log).is_empty());
    assert_eq!(
        fs::read_to_string(config_home_file(&fixture.phpactor_log)).unwrap(),
        std::env::var("XDG_CONFIG_HOME").unwrap_or_default()
    );
    let script = fs::read_to_string(argument_file(&fixture.phpactor_log)).unwrap();
    // Laravel でなくても、不具合を直すスクリプトを通す。
    assert!(script.ends_with("/launcher.php"), "{script}");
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
    fs::write(hold(&fixture.phpactor_log), "").unwrap();
    fs::write(hold(&fixture.laravel_log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    assert_eq!(
        preparing(cx, &session),
        ["Intelephense", "Laravel LSP", "Phpactor"]
    );
    cx.read(|cx| {
        let lsp = editor.read(cx).lsp();
        // 待たせるのは定義だけ。
        assert!(lsp.completion_provider.is_none());
        assert!(lsp.hover_provider.is_none());
    });
    cx.executor().allow_parking();
    let answer = ask_definition(cx, window, &editor, 3);

    // 残りのサーバーの起動は待たない。
    fs::remove_file(hold(&fixture.phpactor_log)).unwrap();
    wait_until(cx, |_| answer.is_ready());
    assert_eq!(answer.await.unwrap().len(), 1);
    assert_eq!(preparing(cx, &session), ["Laravel LSP"]);

    fs::remove_file(hold(&fixture.laravel_log)).unwrap();
    wait_until(cx, |cx| preparing(cx, &session).is_empty());
}

#[gpui_kit::test]
async fn a_definition_asked_while_the_server_starts_ends_if_it_fails(cx: &mut TestAppContext) {
    let fixture = Fixture::empty();
    fixture.add_php(&json!({"exitOn": "initialize"}));
    fixture.install_phpactor();
    fs::write(hold(&fixture.phpactor_log), "").unwrap();
    let window = open_window(cx).await;
    let session = fixture.start(cx);
    let editor = session.open(cx, window, &fixture.root.join("web.php"), "<?php\n");
    cx.executor().allow_parking();
    let answer = ask_definition(cx, window, &editor, 3);

    fs::remove_file(hold(&fixture.phpactor_log)).unwrap();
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
    assert!(!answer.is_ready());

    session.saved(cx, &editor);
    wait_until(cx, |_| answer.is_ready());
    assert_eq!(answer.await.unwrap().len(), 1);
    assert_eq!(preparing(cx, &session), [] as [&str; 0]);
    assert_eq!(logged(log, "textDocument/definition").len(), 2);
}

#[gpui_kit::test]
async fn an_empty_definition_is_asked_again_when_phpactor_finishes_indexing(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::empty();
    fixture.install_phpactor();
    asks_again_when_ready(
        cx,
        &fixture,
        (&fixture.bin.join("php"), &fixture.phpactor_log),
        ("web.php", "Phpactor"),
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
    fixture.add_php(&json!({
        "answers": {"textDocument/definition": [modified, first_line(&path), failed]},
    }));
    fixture.install_phpactor();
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
    assert_eq!(
        logged(&fixture.phpactor_log, "textDocument/definition").len(),
        3
    );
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

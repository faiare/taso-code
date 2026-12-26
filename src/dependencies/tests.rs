//! 偽のレジストリとディスクを通すテスト。ネットワークは使わない。

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui_kit::component::input::EditorState;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Entity, TestAppContext};
use serde_json::json;

use super::{DependencyVersions, EDIT_DELAY, registry};
use crate::file_watcher::FileChanges;
use crate::settings::Settings;

/// 決めた版と脆弱性だけを答える、偽のレジストリ。
#[derive(Clone, Default)]
pub struct FakeRegistry {
    /// 尋ねられた URL（脆弱性は、送られた中身も）。
    asked: Arc<Mutex<Vec<String>>>,
    offline: Arc<Mutex<bool>>,
}

impl FakeRegistry {
    pub fn install(cx: &mut App) -> Self {
        let this = Self::default();
        let answering = this.clone();
        registry::init(
            Arc::new(move |requests| {
                requests
                    .iter()
                    .map(|request| answering.answer(request))
                    .collect()
            }),
            cx,
        );
        this
    }

    fn answer(&self, request: &registry::Request) -> Option<Vec<u8>> {
        let body = request.body.as_deref();
        self.asked
            .lock()
            .unwrap()
            .push(body.unwrap_or(&request.url).to_owned());
        if *self.offline.lock().unwrap() {
            return None;
        }
        let packages: HashMap<&str, &[&str]> = HashMap::from([
            ("a", &["1.0.0", "1.0.1", "1.2.0", "2.1.0"][..]),
            ("b", &["3.0.0"][..]),
        ]);
        let answer = if body.is_some() {
            json!({"a": [{"title": "Bad a", "severity": "high", "vulnerable_versions": "<1.0.1"}]})
        } else {
            let name = request.url.rsplit('/').next()?;
            let versions = packages.get(name)?;
            let releases: HashMap<_, _> = versions.iter().map(|it| (it, json!({}))).collect();
            json!({"dist-tags": {"latest": versions.last()}, "versions": releases})
        };
        Some(answer.to_string().into_bytes())
    }

    /// 前に見てから尋ねられたもの。
    pub fn take_asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

pub const MANIFEST: &str =
    "{\n  \"dependencies\": {\n    \"a\": \"^1.0.0\",\n    \"b\": \"^3.0.0\"\n  }\n}\n";

pub fn lock(a: &str) -> String {
    json!({"packages": {
        "node_modules/a": {"version": a, "resolved": "https://registry.npmjs.org/a.tgz"},
        "node_modules/b": {"version": "3.0.0", "resolved": "https://registry.npmjs.org/b.tgz"},
    }})
    .to_string()
}

struct Opened {
    dir: tempfile::TempDir,
    window: AnyWindowHandle,
    editor: Entity<EditorState>,
    versions: Entity<DependencyVersions>,
    registry: FakeRegistry,
}

impl Opened {
    async fn new(cx: &mut TestAppContext, trusted: bool) -> Self {
        let (window, _) = crate::editor_tabs::tests::setup(cx).await;
        cx.update(|cx| Settings::init_with_file(None, cx));
        let registry = cx.update(FakeRegistry::install);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("package-lock.json"), lock("1.0.0")).unwrap();
        let editor = cx
            .update_window(window, |_, window, cx| {
                cx.new(|cx| EditorState::new(window, cx).default_value(MANIFEST))
            })
            .unwrap();
        let versions = cx.update(|cx| cx.new(|cx| DependencyVersions::new(trusted, cx)));
        let this = Self {
            dir,
            window,
            editor,
            versions,
            registry,
        };
        this.open(cx);
        this
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("package.json")
    }

    fn open(&self, cx: &mut TestAppContext) {
        let (path, editor) = (self.path(), self.editor.clone());
        self.versions
            .update(cx, |versions, cx| versions.open_document(path, editor, cx));
        cx.run_until_parked();
    }

    fn set_text(&self, cx: &mut TestAppContext, from: &str, to: &str) {
        cx.update_window(self.window, |_, window, cx| {
            self.editor.update(cx, |editor, cx| {
                let at = editor.text().to_string().find(from).unwrap();
                editor.set_selected_range(at..at + from.len(), cx);
                editor.replace(to.to_owned(), window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn lock_changed(&self, cx: &mut TestAppContext, name: &str) {
        let changes = FileChanges::of([self.dir.path().join(name)]);
        self.versions
            .update(cx, |versions, cx| versions.files_changed(&changes, cx));
        cx.run_until_parked();
    }

    /// 行（1 から）と、その右に出す版。
    fn hints(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            let text = self.editor.read(cx).text().to_string();
            let hints = self.versions.read(cx).hints(&self.editor);
            hints
                .iter()
                .flat_map(|hints| hints.iter())
                .map(|hint| {
                    assert_eq!(text.as_bytes()[hint.line_end], b'\n');
                    let line = text[..hint.line_end].lines().count();
                    let parts: String = hint.parts.iter().map(|(text, _)| text.as_str()).collect();
                    format!("{line}: {parts}")
                })
                .collect()
        })
    }

    /// 警告の行（0 から）と、文の 1 行目。
    fn warnings(&self, cx: &mut TestAppContext) -> Vec<(u32, String)> {
        let path = self.path();
        cx.update(|cx| {
            self.versions
                .read(cx)
                .warnings(&path)
                .iter()
                .map(|it| {
                    let line = it.message.lines().next().unwrap().to_owned();
                    (it.range.start.line, line)
                })
                .collect()
        })
    }
}

const WARNING: &str = "a 1.0.0 には既知の脆弱性が 1 件あります";

#[gpui_kit::test]
async fn versions_and_warnings_are_shown_beside_the_dependencies(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, true).await;

    assert_eq!(opened.hints(cx), ["3: 1.0.0 / 1.2.0 / 2.1.0", "4: 3.0.0"]);
    assert_eq!(opened.warnings(cx), [(2, WARNING.to_owned())]);
    assert_eq!(
        opened.registry.take_asked(),
        [
            "https://registry.npmjs.org/a",
            "https://registry.npmjs.org/b",
            r#"{"a":["1.0.0"],"b":["3.0.0"]}"#
        ]
    );

    // 行がずれれば、すぐに付いていく。同じものを尋ね直さない。
    opened.set_text(cx, "{\n  \"dep", "{\n\n  \"dep");
    assert_eq!(opened.hints(cx)[0], "4: 1.0.0 / 1.2.0 / 2.1.0");
    assert_eq!(opened.warnings(cx)[0].0, 3);
    cx.executor().advance_clock(EDIT_DELAY);
    cx.run_until_parked();
    assert_eq!(opened.registry.take_asked(), [""; 0]);
}

#[gpui_kit::test]
async fn changed_locks_and_dependencies_are_looked_up_again(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, true).await;
    opened.registry.take_asked();

    fs::write(opened.dir.path().join("package-lock.json"), lock("1.2.0")).unwrap();
    opened.lock_changed(cx, "src/main.js");
    assert_eq!(opened.hints(cx)[0], "3: 1.0.0 / 1.2.0 / 2.1.0");
    opened.lock_changed(cx, "package-lock.json");
    assert_eq!(opened.hints(cx)[0], "3: 1.2.0 / 1.2.0 / 2.1.0");
    assert_eq!(opened.warnings(cx), []);
    // 版の一覧は、覚えているものを使う。
    assert_eq!(opened.registry.take_asked(), [r#"{"a":["1.2.0"]}"#]);

    opened.set_text(cx, "^1.0.0", "^2.0.0");
    assert_eq!(opened.hints(cx), ["4: 3.0.0"]);
    cx.executor().advance_clock(EDIT_DELAY);
    cx.run_until_parked();
    assert_eq!(opened.hints(cx)[0], "3: 1.2.0 / 2.1.0 / 2.1.0");
    assert_eq!(opened.registry.take_asked(), [""; 0]);
}

#[gpui_kit::test]
async fn nothing_is_asked_in_restricted_mode(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, false).await;
    assert_eq!(opened.hints(cx), ["3: 1.0.0", "4: 3.0.0"]);
    assert_eq!(opened.registry.take_asked(), [""; 0]);

    let trust = |cx: &mut TestAppContext, trusted| {
        opened
            .versions
            .update(cx, |versions, cx| versions.set_trusted(trusted, cx));
        cx.run_until_parked();
    };
    trust(cx, true);
    assert_eq!(opened.hints(cx)[0], "3: 1.0.0 / 1.2.0 / 2.1.0");
    assert_eq!(opened.warnings(cx).len(), 1);
    // 取り消すと、覚えている答えも出さない。
    trust(cx, false);
    assert_eq!(opened.hints(cx), ["3: 1.0.0", "4: 3.0.0"]);
    assert_eq!(opened.warnings(cx), []);
}

#[gpui_kit::test]
async fn turning_it_off_removes_everything_and_asks_nothing(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, true).await;
    opened.registry.take_asked();

    cx.update(|cx| Settings::set_shows_dependency_versions(false, cx));
    cx.run_until_parked();
    assert_eq!(opened.hints(cx), [""; 0]);
    assert_eq!(opened.warnings(cx), []);
    fs::write(opened.dir.path().join("package-lock.json"), lock("1.2.0")).unwrap();
    opened.lock_changed(cx, "package-lock.json");
    assert_eq!(opened.hints(cx), [""; 0]);
    assert_eq!(opened.registry.take_asked(), [""; 0]);

    cx.update(|cx| Settings::set_shows_dependency_versions(true, cx));
    cx.run_until_parked();
    assert_eq!(opened.hints(cx)[0], "3: 1.2.0 / 1.2.0 / 2.1.0");
}

#[gpui_kit::test]
async fn packages_of_another_registry_are_not_asked(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, false).await;
    let npmrc = opened.dir.path().join(".npmrc");
    fs::write(npmrc, "registry=https://npm.example.com/\n").unwrap();
    opened
        .versions
        .update(cx, |versions, cx| versions.set_trusted(true, cx));
    cx.run_until_parked();

    assert_eq!(opened.hints(cx), ["3: 1.0.0", "4: 3.0.0"]);
    assert_eq!(opened.registry.take_asked(), [""; 0]);
}

#[gpui_kit::test]
async fn offline_only_the_installed_versions_are_shown_without_asking_again(
    cx: &mut TestAppContext,
) {
    let opened = Opened::new(cx, false).await;
    *opened.registry.offline.lock().unwrap() = true;
    opened
        .versions
        .update(cx, |versions, cx| versions.set_trusted(true, cx));
    cx.run_until_parked();
    assert_eq!(opened.hints(cx), ["3: 1.0.0", "4: 3.0.0"]);
    assert_eq!(opened.registry.take_asked().len(), 3);

    opened.lock_changed(cx, "package-lock.json");
    assert_eq!(opened.registry.take_asked(), [""; 0]);
}

#[gpui_kit::test]
async fn closing_the_file_stops_watching_it(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, true).await;
    opened.versions.update(cx, |versions, cx| {
        versions.close_document(&opened.editor, cx);
    });
    assert_eq!(opened.hints(cx), [""; 0]);
    opened.registry.take_asked();
    opened.lock_changed(cx, "package-lock.json");
    assert_eq!(opened.registry.take_asked(), [""; 0]);
    // 開き直せば、覚えている答えで出す。
    opened.open(cx);
    assert_eq!(opened.hints(cx).len(), 2);
    assert_eq!(opened.registry.take_asked(), [""; 0]);
}

#[gpui_kit::test]
async fn unsaved_repositories_of_composer_are_respected(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, true).await;
    opened.registry.take_asked();
    let text = r#"{"repositories": [{"type": "vcs", "url": "https://example.com"}],
        "require": {"corp/secret": "^1.0"}}"#;
    let editor = cx
        .update_window(opened.window, |_, window, cx| {
            cx.new(|cx| EditorState::new(window, cx).default_value(text))
        })
        .unwrap();
    // ディスクのものには、まだ書いていない。
    let path = opened.dir.path().join("composer.json");
    fs::write(&path, "{}").unwrap();
    opened
        .versions
        .update(cx, |versions, cx| versions.open_document(path, editor, cx));
    cx.run_until_parked();
    assert_eq!(opened.registry.take_asked(), [""; 0]);
}

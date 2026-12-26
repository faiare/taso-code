//! `package.json` と `composer.json` の依存の、入っている版・範囲内の最新・最新と、既知の脆弱性。
//!
//! 入っている版は、ロックファイルと `node_modules` を読んで決める（プログラムは動かさない）。版の一覧と
//! 脆弱性は、信頼したプロジェクトでだけ、公開のレジストリに尋ねる。

mod completion;
mod composer;
mod ecosystem;
mod installed;
mod json;
mod manifest;
mod overlay;
mod registries;
pub mod registry;
mod semver;
mod status;
#[cfg(test)]
pub mod tests;
mod yaml;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{EditorState, InputEditsEvent, Rope, RopeExt as _};
use gpui_kit::{
    AppContext as _, AsyncApp, Context, Entity, EventEmitter, Global, Subscription, Task,
    WeakEntity,
};
use lsp_types::{Diagnostic, DiagnosticSeverity, Range};

pub use completion::VersionCompletions;
use ecosystem::Ecosystem;
use installed::{Installed, Origin};
use manifest::{Dependency, Manifest};
pub use overlay::{Hint, overlay};
use registries::PrivateRegistries;
use registry::{Advisory, Versions};
use status::Status;

use crate::document;
use crate::file_watcher::FileChanges;
use crate::settings::Settings;

/// 依存の記述を変えてから、尋ねるまでの時間。打ちかけの名前を送らないよう、長めに待つ。
const EDIT_DELAY: Duration = Duration::from_secs(1);

/// 答えを使い回す時間。
const LIFETIME: Duration = Duration::from_hours(1);
/// 失敗した（オフライン・ない名前）ものを、尋ね直さない時間。
const RETRY_AFTER: Duration = Duration::from_mins(5);

/// 1 度に尋ねる数。これごとに、届いたものを画面に出す。
const BATCH: usize = 24;

/// 読むファイルと応答の大きさの上限（`next` の版の一覧は、展開すると 26 MB ほど）。
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// `path` の中身。ないか、大きすぎれば `None`。
fn read_bytes(path: &Path) -> Option<Vec<u8>> {
    // 名前付きパイプなどを開くと、書かれるまで止まる。
    if !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

fn read_text(path: &Path) -> Option<String> {
    String::from_utf8(read_bytes(path)?).ok()
}

type PackageKey = (Ecosystem, String);
type AdvisoryKey = (Ecosystem, String, String);

/// 覚えた答え。`None` は、答えがなかったこと。
struct Answer<T> {
    value: Option<Arc<T>>,
    at: Instant,
}

impl<T> Answer<T> {
    fn new(value: Option<T>) -> Self {
        Self {
            value: value.map(Arc::new),
            at: Instant::now(),
        }
    }

    fn is_fresh(&self) -> bool {
        let lifetime = if self.value.is_some() {
            LIFETIME
        } else {
            RETRY_AFTER
        };
        self.at.elapsed() < lifetime
    }
}

/// レジストリの答え。すべてのウィンドウで分け合い、保存はしない。
#[derive(Default)]
struct Answers {
    versions: HashMap<PackageKey, Answer<Versions>>,
    advisories: HashMap<AdvisoryKey, Answer<Vec<Advisory>>>,
}

impl Global for Answers {}

impl Answers {
    fn forget_old(&mut self) {
        self.versions.retain(|_, answer| answer.is_fresh());
        self.advisories.retain(|_, answer| answer.is_fresh());
    }

    fn versions(&self, key: &PackageKey) -> Option<Arc<Versions>> {
        self.versions.get(key)?.value.clone()
    }
}

/// `path` の脆弱性の警告が変わった。
pub struct WarningsChanged(pub PathBuf);

/// 1 つのプロジェクトの、開いている `package.json` と `composer.json`。
pub struct DependencyVersions {
    /// 信頼したプロジェクトか。信頼するまでは、入っている版を読むだけで、どこにも尋ねない。
    trusted: bool,
    enabled: bool,
    files: Vec<OpenManifest>,
    /// 調べ直すファイル。
    pending: BTreeSet<PathBuf>,
    /// `pending` を順に調べている処理。同じものを 2 度尋ねないよう、1 つずつ行う。
    refreshing: Option<Task<()>>,
    _settings: Subscription,
}

impl EventEmitter<WarningsChanged> for DependencyVersions {}

struct OpenManifest {
    path: PathBuf,
    ecosystem: Ecosystem,
    editor: Entity<EditorState>,
    /// いまの本文から読んだ依存。
    manifest: Manifest,
    statuses: HashMap<Dependency, Status>,
    hints: Rc<[Hint]>,
    warnings: Vec<Rc<Diagnostic>>,
    /// 編集が止まるのを待っている。
    waiting: Option<Task<()>>,
    _edits: Subscription,
}

/// 1 つの依存について、ディスクから分かったこと。
struct Local {
    dependency: Dependency,
    installed: Installed,
    /// 尋ねてよい名前。
    published: Option<String>,
}

impl OpenManifest {
    fn read(&mut self, text: &Rope) {
        self.manifest = Manifest::parse(self.ecosystem, &text.to_string());
    }

    fn dependencies(&self) -> HashSet<&Dependency> {
        self.manifest
            .entries
            .iter()
            .map(|entry| &entry.dependency)
            .collect()
    }

    /// 見せるものを、`text` の位置で作り直す。
    fn present(&mut self, text: &Rope) {
        let mut rows: HashMap<usize, usize> = HashMap::new();
        for entry in &self.manifest.entries {
            let row = text.offset_to_point(entry.value.end).row;
            *rows.entry(row).or_default() += 1;
        }
        let mut hints = Vec::new();
        let mut warnings = Vec::new();
        for entry in &self.manifest.entries {
            let Some(status) = self.statuses.get(&entry.dependency) else {
                continue;
            };
            let row = text.offset_to_point(entry.value.end).row;
            let parts = status.label(self.ecosystem);
            // 1 行に詰めて書いてあると、どの依存のものか分からない。
            if rows[&row] == 1 && !parts.is_empty() {
                hints.push(Hint {
                    line_end: text.line_end_offset(row),
                    parts,
                });
            }
            if let Some(message) = status.warning(&entry.dependency.name) {
                warnings.push(Rc::new(Diagnostic {
                    range: Range::new(
                        text.offset_to_position(entry.value.start),
                        text.offset_to_position(entry.value.end),
                    ),
                    severity: Some(DiagnosticSeverity::WARNING),
                    source: Some(self.ecosystem.registry_name().into()),
                    message,
                    ..Diagnostic::default()
                }));
            }
        }
        self.hints = hints.into();
        self.warnings = warnings;
    }
}

impl DependencyVersions {
    pub fn new(trusted: bool, cx: &mut Context<Self>) -> Self {
        Self {
            trusted,
            enabled: Settings::shows_dependency_versions(cx),
            files: Vec::new(),
            pending: BTreeSet::new(),
            refreshing: None,
            _settings: cx.observe_global::<Settings>(|this, cx| {
                let enabled = Settings::shows_dependency_versions(cx);
                if this.enabled != enabled {
                    this.enabled = enabled;
                    this.start_over(cx);
                }
            }),
        }
    }

    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        if self.trusted != trusted {
            self.trusted = trusted;
            self.start_over(cx);
        }
    }

    /// 分かったことを捨て、使うなら調べ直す。途中の問い合わせの続きはしない。
    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.refreshing = None;
        self.pending.clear();
        for ix in 0..self.files.len() {
            self.files[ix].statuses.clear();
            self.files[ix].waiting = None;
            self.present(ix, cx);
            self.refresh(self.files[ix].path.clone(), cx);
        }
    }

    /// エディタで開いたファイルが依存を書くものなら、版を調べる。
    pub fn open_document(
        &mut self,
        path: PathBuf,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let Some(ecosystem) = Ecosystem::of_manifest(&path) else {
            return;
        };
        let text = editor.read(cx).text().clone();
        if text.len() > document::LIGHT_BYTES || self.files.iter().any(|it| it.editor == editor) {
            return;
        }
        let edits = cx.subscribe(&editor, |this, editor, _: &InputEditsEvent, cx| {
            this.edited(&editor, cx);
        });
        let mut file = OpenManifest {
            path: path.clone(),
            ecosystem,
            editor,
            manifest: Manifest::default(),
            statuses: HashMap::new(),
            hints: Rc::default(),
            warnings: Vec::new(),
            waiting: None,
            _edits: edits,
        };
        file.read(&text);
        self.files.push(file);
        self.refresh(path, cx);
    }

    pub fn close_document(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        if let Some(ix) = self.files.iter().position(|file| file.editor == *editor) {
            let file = self.files.remove(ix);
            self.pending.remove(&file.path);
            cx.notify();
        }
    }

    /// ロックファイルか、尋ねる相手を決める設定が変わっていれば、調べ直す。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        if self.files.is_empty()
            || !(changes.needs_rescan()
                || changes
                    .paths()
                    .iter()
                    .any(|path| installed::is_relevant(path)))
        {
            return;
        }
        let paths: Vec<_> = self.files.iter().map(|file| file.path.clone()).collect();
        for path in paths {
            self.refresh(path, cx);
        }
    }

    /// `editor` の行の右に重ねる版。
    pub fn hints(&self, editor: &Entity<EditorState>) -> Option<Rc<[Hint]>> {
        let file = self.files.iter().find(|file| file.editor == *editor)?;
        (!file.hints.is_empty()).then(|| file.hints.clone())
    }

    /// `path` の脆弱性の警告。位置はエディタの単位。
    pub fn warnings(&self, path: &Path) -> Vec<Rc<Diagnostic>> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map_or_default(|file| file.warnings.clone())
    }

    /// `path` の版の補完。依存を書くファイルでなければ `None`。
    pub fn completions(path: &Path, cx: &Context<Self>) -> Option<VersionCompletions> {
        Some(VersionCompletions {
            versions: cx.weak_entity(),
            ecosystem: Ecosystem::of_manifest(path)?,
            path: path.into(),
        })
    }

    fn edited(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        let Some(ix) = self.files.iter().position(|file| file.editor == *editor) else {
            return;
        };
        let text = editor.read(cx).text().clone();
        let file = &mut self.files[ix];
        let before = std::mem::take(&mut file.manifest);
        file.read(&text);
        let known: HashSet<_> = before.entries.iter().map(|it| &it.dependency).collect();
        if !file.dependencies().is_subset(&known) {
            let timer = cx.background_executor().timer(EDIT_DELAY);
            let path = file.path.clone();
            file.waiting = Some(cx.spawn(async move |this, cx| {
                timer.await;
                this.update(cx, |this, cx| this.refresh(path, cx)).ok();
            }));
        }
        self.present(ix, cx);
    }

    /// `ix` のファイルに見せるものを作り直す。
    fn present(&mut self, ix: usize, cx: &mut Context<Self>) {
        let file = &mut self.files[ix];
        let text = file.editor.read(cx).text().clone();
        let had_warnings = !file.warnings.is_empty();
        file.present(&text);
        // 部品は、編集のたびに診断を捨てる。位置が変わっていなくても出し直す。
        if had_warnings || !file.warnings.is_empty() {
            cx.emit(WarningsChanged(file.path.clone()));
        }
        cx.notify();
    }

    /// `path` を調べる。ほかを調べていれば、その後にする。
    fn refresh(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        self.pending.insert(path);
        if self.refreshing.is_some() {
            return;
        }
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            while let Ok(Some(path)) = this.update(cx, |this, _| {
                let next = this.pending.pop_first();
                if next.is_none() {
                    this.refreshing = None;
                }
                next
            }) {
                look_up(&this, &path, cx).await;
            }
        }));
    }

    /// 通信してよければ、その手段。
    fn transport(&self, cx: &Context<Self>) -> Option<registry::Transport> {
        (self.trusted && self.enabled)
            .then(|| registry::transport(cx))
            .flatten()
    }

    /// 覚えている答えで `path` の版を決め直し、見せる。
    fn show(&mut self, path: &Path, locals: &[Local], cx: &mut Context<Self>) {
        let Some(ix) = self.files.iter().position(|file| file.path == path) else {
            return;
        };
        let ecosystem = self.files[ix].ecosystem;
        let answers = cx.default_global::<Answers>();
        let statuses = locals
            .iter()
            .map(|local| {
                let name = local.published.as_ref().filter(|_| self.trusted);
                let versions = name.and_then(|name| answers.versions(&(ecosystem, name.clone())));
                let advisories = name
                    .zip(local.installed.version.as_ref())
                    .and_then(|(name, version)| {
                        let key = (ecosystem, name.clone(), version.clone());
                        answers.advisories.get(&key)?.value.clone()
                    })
                    .unwrap_or_default();
                let constraint = local
                    .dependency
                    .published(ecosystem)
                    .map_or("", |(_, constraint)| constraint);
                let status = Status::new(
                    ecosystem,
                    constraint,
                    local.installed.version.clone(),
                    versions.as_deref(),
                    &advisories,
                );
                (local.dependency.clone(), status)
            })
            .collect();
        self.files[ix].statuses = statuses;
        self.present(ix, cx);
    }

    /// 補完のための `dependency` の版の一覧。覚えていなければ、尋ねてよいかを確かめて尋ねる。
    fn versions_for(
        &mut self,
        path: &Path,
        mut manifest: Manifest,
        dependency: &Dependency,
        text: String,
        cx: &mut Context<Self>,
    ) -> Task<Option<Arc<Versions>>> {
        let Some(ecosystem) = Ecosystem::of_manifest(path) else {
            return Task::ready(None);
        };
        let (Some(transport), Some((name, _))) =
            (self.transport(cx), dependency.published(ecosystem))
        else {
            return Task::ready(None);
        };
        let key = (ecosystem, name.to_owned());
        let answers = cx.default_global::<Answers>();
        if let Some(answer) = answers.versions.get(&key).filter(|it| it.is_fresh()) {
            return Task::ready(answer.value.clone());
        }
        let dir = path.parent().unwrap_or(path).to_path_buf();
        manifest.entries.retain(|it| it.dependency == *dependency);
        cx.spawn(async move |_, cx| {
            let fetched = cx
                .background_spawn(async move {
                    let allowed = read_locals(ecosystem, &dir, &manifest, &text)
                        .iter()
                        .any(|local| local.published.is_some());
                    allowed.then(|| fetch_versions(ecosystem, vec![key.1], &transport))
                })
                .await?;
            cx.update(|cx| {
                let answers = cx.default_global::<Answers>();
                let versions = fetched.first().and_then(|(_, answer)| answer.value.clone());
                answers.versions.extend(fetched);
                versions
            })
        })
    }
}

/// `path` の依存を調べ、分かったものから見せる。
async fn look_up(this: &WeakEntity<DependencyVersions>, path: &Path, cx: &mut AsyncApp) {
    let Ok(Some((ecosystem, manifest, text))) = this.update(cx, |this, cx| {
        let file = this.files.iter().find(|file| file.path == path)?;
        let text = file.editor.read(cx).text().to_string();
        Some((file.ecosystem, file.manifest.clone(), text))
    }) else {
        return;
    };
    let dir = path.parent().unwrap_or(path).to_path_buf();
    let locals = cx
        .background_spawn(async move { read_locals(ecosystem, &dir, &manifest, &text) })
        .await;
    let show = |cx: &mut AsyncApp| {
        this.update(cx, |this, cx| this.show(path, &locals, cx))
            .ok()
    };
    show(cx);

    let Ok(Some((transport, names, installed))) = this.update(cx, |this, cx| {
        let transport = this.transport(cx)?;
        let answers = cx.default_global::<Answers>();
        answers.forget_old();
        let mut names = BTreeSet::new();
        let mut installed = BTreeSet::new();
        for local in &locals {
            let Some(name) = &local.published else {
                continue;
            };
            if !answers.versions.contains_key(&(ecosystem, name.clone())) {
                names.insert(name.clone());
            }
            if let Some(version) = &local.installed.version {
                let key = (ecosystem, name.clone(), version.clone());
                if !answers.advisories.contains_key(&key) {
                    installed.insert((name.clone(), version.clone()));
                }
            }
        }
        Some((transport, names, installed))
    }) else {
        return;
    };
    let names: Vec<_> = names.into_iter().collect();
    for batch in names.chunks(BATCH) {
        // 信頼の取り消しや設定の変更では、このタスクごと捨てられるので、続きは尋ねない。
        let (batch, transport) = (batch.to_vec(), transport.clone());
        let fetched = cx
            .background_spawn(async move { fetch_versions(ecosystem, batch, &transport) })
            .await;
        cx.update(|cx| cx.default_global::<Answers>().versions.extend(fetched));
        show(cx);
    }
    if !installed.is_empty() {
        let installed: Vec<_> = installed.into_iter().collect();
        let fetched = cx
            .background_spawn(async move { fetch_advisories(ecosystem, installed, &transport) })
            .await;
        cx.update(|cx| cx.default_global::<Answers>().advisories.extend(fetched));
        show(cx);
    }
}

/// `dir` の `manifest` の依存の、入っている版と、尋ねてよい名前。`text` は、`manifest` の本文。
fn read_locals(ecosystem: Ecosystem, dir: &Path, manifest: &Manifest, text: &str) -> Vec<Local> {
    let home = crate::app_data::home_dir();
    let mut registries = PrivateRegistries::read(ecosystem, dir, home.as_deref());
    // 別の置き場所とそのパッケージを書き足して、まだ保存していないことがある。
    registries.add_manifest(ecosystem, text);
    installed::read(ecosystem, dir, manifest)
        .into_iter()
        .map(|(dependency, installed)| {
            let published = dependency
                .published(ecosystem)
                .map(|(name, _)| name)
                .filter(|_| installed.origin != Origin::Private)
                .filter(|name| {
                    registries.allows(ecosystem, name, installed.origin == Origin::Public)
                })
                .map(str::to_owned);
            Local {
                dependency,
                installed,
                published,
            }
        })
        .collect()
}

fn fetch_versions(
    ecosystem: Ecosystem,
    names: Vec<String>,
    transport: &registry::Transport,
) -> Vec<(PackageKey, Answer<Versions>)> {
    let requests: Vec<_> = names
        .iter()
        .map(|name| registry::versions_request(ecosystem, name))
        .collect();
    transport(&requests)
        .into_iter()
        .zip(names)
        .map(|(response, name)| {
            let versions =
                response.and_then(|response| registry::parse_versions(ecosystem, &name, &response));
            ((ecosystem, name), Answer::new(versions))
        })
        .collect()
}

fn fetch_advisories(
    ecosystem: Ecosystem,
    installed: Vec<(String, String)>,
    transport: &registry::Transport,
) -> Vec<(AdvisoryKey, Answer<Vec<Advisory>>)> {
    let request = registry::advisories_request(ecosystem, &installed);
    let found = transport(&[request])
        .pop()
        .flatten()
        .and_then(|response| registry::parse_advisories(ecosystem, &installed, &response));
    let found: Vec<_> = match found {
        Some(found) => found.into_iter().map(Some).collect(),
        None => vec![None; installed.len()],
    };
    installed
        .into_iter()
        .zip(found)
        .map(|((name, version), found)| ((ecosystem, name, version), Answer::new(found)))
        .collect()
}

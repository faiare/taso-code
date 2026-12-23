//! 言語サーバー（LSP）。
//!
//! プロジェクトを信頼したときだけ使う。サーバーは言語ごとに、その言語のファイルを
//! 初めて開いたときに起動し、プロジェクトのウィンドウを閉じると止める。

mod client;
mod combined;
mod definitions;
mod download;
mod intelephense;
mod laravel;
mod moved_imports;
#[cfg(test)]
mod multi_server_tests;
#[cfg(test)]
mod php_servers_tests;
mod phpactor_stubs;
mod position;
mod providers;
mod refactoring;
#[cfg(test)]
mod refactoring_tests;
mod rust_files;
mod servers;
mod transport;
mod uri;
mod workspace_edit;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::{mpsc as async_mpsc, oneshot};
use gpui_kit::component::input::{EditorState, InputEditsEvent, Rope, RopeExt as _};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, Subscription, Task, Window,
};
use lsp_types::notification::{
    DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument, DidOpenTextDocument,
    DidSaveTextDocument, Initialized, Notification as _, Progress, PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{DocumentDiagnosticRequest, Initialize};
use lsp_types::{
    ClientCapabilities, ClientInfo, CompletionClientCapabilities, CompletionItemCapability,
    Diagnostic, DidChangeTextDocumentParams, DidChangeWatchedFilesClientCapabilities,
    DidChangeWatchedFilesParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, DocumentDiagnosticParams, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, FileChangeType, FileEvent, GeneralClientCapabilities,
    GotoCapability, HoverClientCapabilities, InitializeParams, InitializeResult, MarkupKind,
    MessageType, NumberOrString, PartialResultParams, Position, PositionEncodingKind,
    ProgressParams, ProgressParamsValue, ProgressToken, PublishDiagnosticsClientCapabilities,
    PublishDiagnosticsParams, ResourceOperationKind, ShowMessageParams,
    TextDocumentClientCapabilities, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentSyncCapability, TextDocumentSyncClientCapabilities,
    TextDocumentSyncKind, Uri, VersionedTextDocumentIdentifier, WindowClientCapabilities,
    WorkDoneProgress, WorkDoneProgressParams, WorkspaceEditClientCapabilities,
    WorkspaceFileOperationsClientCapabilities, WorkspaceFolder,
};

use serde_json::{Value, json};

use crate::editor_scroll::center_cursor;
use crate::file_watcher::FileChanges;
use crate::languages;
use crate::notifications::Notice;
use client::{LanguageServer, ServerMessage};
use combined::CombinedProvider;
use definitions::DefinitionSource;
pub use download::{Package, Progress as DownloadProgress, Terms};
pub use position::{Encoding, to_editor as to_editor_position};
use providers::DocumentProvider;
pub use refactoring::Symbol;
use rust_files::RustFiles;
use servers::Located;
pub use servers::ServerKind;
pub use workspace_edit::{Move, ProjectEdit};

/// 言語サーバーからウィンドウに頼むこと。
pub enum LanguageServersEvent {
    /// ほかのファイルの位置を開く（定義へ移動）。位置はサーバーの単位で数えている。
    OpenLocation {
        path: PathBuf,
        position: Position,
        encoding: Encoding,
    },
    /// `editor` のファイルの中で、`from`（エディタの単位の位置）から定義へ移動した。
    MovedWithin {
        editor: Entity<EditorState>,
        from: Position,
    },
    /// サーバーが見つからないので、ダウンロードしてよいかを利用者に尋ねる。
    /// よければ [`LanguageServers::download`] を呼ぶ。
    OfferDownload(DownloadOffer),
}

/// ダウンロードを尋ねるときに見せること。一緒に使うものは、1 度にまとめて尋ねる。
pub struct DownloadOffer {
    pub items: Vec<DownloadItem>,
    /// Intelephense を断っても、インストール済みの Phpactor で動く。
    pub phpactor_ready: bool,
    pub destination: PathBuf,
}

#[derive(Clone)]
pub struct DownloadItem {
    pub package: Package,
    pub name: &'static str,
    pub source: &'static str,
    pub version: &'static str,
    pub megabytes: u32,
    pub purpose: &'static str,
    pub terms: Option<Terms>,
}

/// ダウンロードしているサーバー。
pub struct Download {
    package: Package,
    pub name: &'static str,
    pub progress: DownloadProgress,
}

/// 1 つのプロジェクトの言語サーバーと、それに見せているファイル。
pub struct LanguageServers {
    root: PathBuf,
    search_path: Vec<PathBuf>,
    /// ダウンロードしたサーバーを置くディレクトリ。`None` ならダウンロードを使わない。
    servers_dir: Option<PathBuf>,
    /// Laravel LSP に見せるアプリのディレクトリ。最初に見つけたものにし、ほかのアプリの
    /// ファイルは見せない（1 つのサーバーは 1 つのアプリしか扱えない）。
    laravel_app: Option<PathBuf>,
    /// Laravel LSP が次に起動したら、使えるようになったことを知らせる。ダウンロードした直後だけ
    /// 立てる（プロジェクトを開くたびや、起動し直したときには知らせない）。
    announce_laravel: bool,
    /// 変更が落ち着いたら起動し直すサーバー。
    restarts: HashMap<ServerKind, Task<()>>,
    /// 使えるようになった Phpactor を起動するコマンド。
    phpactor: Option<servers::Launch>,
    /// Phpactor を、Intelephense の代わりに主として動かしている。そうでなければ、
    /// Intelephense の答えられない定義だけを尋ねる。
    phpactor_is_primary: bool,
    servers: HashMap<ServerKind, Server>,
    /// ダウンロードしている最中のもの。始めた順に並べる。
    downloads: Vec<Download>,
    documents: Vec<Document>,
    /// 診断の問い合わせ。次の問い合わせを決めたら、前のものは捨てる。
    pulls: HashMap<ServerKind, Task<()>>,
    /// 準備が進むのを待っている、定義の問い合わせ。捨てると知らせになる。
    waiting: Vec<oneshot::Sender<()>>,
}

/// 編集が止まってから、診断を問い合わせるまでの時間。
const PULL_DELAY: Duration = Duration::from_millis(300);

/// rust-analyzer が、プロジェクトを読み込み終えたか（`quiescent`）などを知らせる拡張。
const SERVER_STATUS: &str = "experimental/serverStatus";

/// Phpactor の、クラスや関数が見つからないという診断。
const UNRESOLVED_NAME: &str = "worse.unresolved_name";

/// 起動してから、索引を作り始めたと知らせてくるのを待つ時間。その間は、実在する定義も
/// 「ない」と答えうる。
const INDEXING_GRACE: Duration = Duration::from_secs(3);

/// 大量の変更が落ち着いてから、サーバーを起動し直すまでの時間。
const RESTART_DELAY: Duration = Duration::from_secs(1);

enum Server {
    /// 許可を受けて、ダウンロードしている。終わったら起動する。
    Downloading,
    /// 探している・起動して初期化している。
    Starting,
    /// `Package` をダウンロードしてよいかを尋ねている。断られたら、プロジェクトを開き直す
    /// までこのまま。
    Offered(Package),
    /// 使えるが、要るまで起動しない（補助としての Phpactor）。
    Standby,
    Running(Running),
    /// 見つからない・起動できない・終了した。プロジェクトを開き直すまで起動し直さない。
    Unavailable,
}

/// PHP のファイルを見せるサーバー。答えを並べる順。
const PHP_SERVERS: [ServerKind; 2] = [ServerKind::Intelephense, ServerKind::Php];

#[allow(clippy::struct_excessive_bools)]
struct Running {
    server: Rc<LanguageServer>,
    encoding: Encoding,
    full_sync: bool,
    /// 診断を、サーバーが送ってくるのではなく、こちらから問い合わせる（`textDocument/diagnostic`）。
    pull_diagnostics: bool,
    trigger_characters: Vec<String>,
    /// PHP のサーバーがプロジェクトの索引を作っている間の、進み具合の知らせの印。
    indexing: Option<ProgressToken>,
    /// rust-analyzer がプロジェクトを読み込んでいる（`SERVER_STATUS`）。または、PHP の
    /// サーバーが索引を作り始めるのを待っている（`INDEXING_GRACE`）。
    loading: bool,
    /// 起動した直後で、読み込みや索引の作成を始めると知らせてくるかもしれない。参照の書き換えは、
    /// 揃っていない答えを使わないよう、これが下りるまで待つ。
    unreported: bool,
    /// `unreported` を時間で下ろすタイマー。索引を更新させるときは、前のものを捨てる。
    grace: Option<Task<()>>,
    /// ファイルを移す前に、参照の書き換えを尋ねられる（`workspace/willRenameFiles`）。
    will_rename: bool,
    /// ファイルの変更の渡し先（`report_rust_files`）。rust-analyzer だけ。
    rust_changes: Option<async_mpsc::UnboundedSender<FileChanges>>,
    _messages: Task<()>,
}

struct Document {
    uri: Uri,
    path: PathBuf,
    editor: Entity<EditorState>,
    /// このファイルを見せるサーバー。答えを並べるときは、この順にする。
    views: Vec<ServerView>,
    _edits: Subscription,
}

/// 1 つのサーバーに見せているファイルの状態。
struct ServerView {
    kind: ServerKind,
    version: i32,
    /// サーバーに送ったテキスト。次の編集の範囲は、これの上で数える。
    synced: Rope,
    /// サーバーへの問い合わせ。`didOpen` を送るまで（サーバーの起動を待っている間）は `None`。
    provider: Option<Rc<DocumentProvider>>,
    /// このサーバーの診断。位置はエディタの単位。
    diagnostics: Vec<Diagnostic>,
}

impl Server {
    /// 使えるようになるのを待てば、いまはない答えが得られるかもしれない。
    fn is_preparing(&self) -> bool {
        match self {
            Self::Downloading | Self::Starting => true,
            Self::Running(running) => running.loading || running.indexing.is_some(),
            Self::Offered(_) | Self::Standby | Self::Unavailable => false,
        }
    }
}

impl Document {
    fn view_mut(&mut self, kind: ServerKind) -> Option<&mut ServerView> {
        self.views.iter_mut().find(|view| view.kind == kind)
    }

    /// `didOpen` を送ってあるサーバー。
    fn opened(&self) -> impl Iterator<Item = ServerKind> {
        self.views
            .iter()
            .filter(|view| view.provider.is_some())
            .map(|view| view.kind)
    }

    /// すべてのサーバーの診断を、まとめてエディタに出す。
    fn show_diagnostics(&self, cx: &mut App) {
        let mut diagnostics: Vec<Diagnostic> = self
            .views
            .iter()
            .flat_map(|view| view.diagnostics.iter().cloned())
            .collect();
        // エディタは、位置の順に並んでいるものとして探す。
        diagnostics.sort_by_key(|diagnostic| diagnostic.range.start);
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            if let Some(set) = editor.diagnostics_mut() {
                set.reset(&text);
                set.extend(diagnostics);
            }
            cx.notify();
        });
    }
}

impl ServerView {
    /// `event` の編集を、`running` のサーバーに送る形にする。`text` は編集の後の全体。
    fn changes(
        &self,
        event: &InputEditsEvent,
        text: &Rope,
        running: &Running,
    ) -> Vec<TextDocumentContentChangeEvent> {
        let in_sync = event
            .edits()
            .iter()
            .all(|(edit, _)| edit.old_end_byte <= self.synced.len());
        if running.full_sync || !in_sync {
            return vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: text.to_string(),
            }];
        }
        let mut before = &self.synced;
        let mut changes = Vec::new();
        for (edit, after) in event.edits() {
            let start = position::to_lsp(before, edit.start_byte, running.encoding);
            let end = position::to_lsp(before, edit.old_end_byte, running.encoding);
            changes.push(TextDocumentContentChangeEvent {
                range: Some(lsp_types::Range::new(start, end)),
                range_length: None,
                text: after.slice(edit.start_byte..edit.new_end_byte).to_string(),
            });
            before = after;
        }
        changes
    }
}

/// `kind` が PHP のサーバーなら、Laravel のアプリ（`app`）のためのスタブを読ませる。ファイルを
/// 読み書きするので、バックグラウンドで呼ぶ。
fn add_laravel_stubs(
    kind: ServerKind,
    launch: &mut servers::Launch,
    app: &Path,
    root: &Path,
    servers_dir: &Path,
) {
    if kind == ServerKind::Intelephense {
        match intelephense::write_stubs(app, servers_dir) {
            Ok(stubs) => launch.settings = intelephense::settings(Some(&stubs)),
            // スタブがなくても、別名などが見つからないだけで使える。
            Err(error) => eprintln!("Laravel のスタブを用意できません: {error}"),
        }
        return;
    }
    if kind != ServerKind::Php {
        return;
    }
    let base = servers_dir.join("phpactor-projects");
    let user_config = phpactor_stubs::user_config_dir();
    match phpactor_stubs::prepare(app, root, &base, user_config.as_deref()) {
        Ok(config_home) => launch.env.push(("XDG_CONFIG_HOME", config_home)),
        // スタブがなくても、別名などが見つからないだけで使える。
        Err(error) => {
            eprintln!("Laravel のスタブを用意できません: {error}");
        }
    }
}

/// `kind` が Phpactor なら、不具合を直して動かすスクリプトを通して起動させる。ファイルを
/// 書くので、バックグラウンドで呼ぶ。
fn patch_phpactor(kind: ServerKind, launch: &mut servers::Launch) {
    if kind != ServerKind::Php {
        return;
    }
    let Some(phar) = launch.args.first_mut() else {
        return;
    };
    match phpactor_stubs::write_launcher(Path::new(phar)) {
        Ok(launcher) => *phar = launcher.to_string_lossy().into_owned(),
        Err(error) => eprintln!("Phpactor の起動スクリプトを用意できません: {error}"),
    }
}

impl EventEmitter<LanguageServersEvent> for LanguageServers {}
impl EventEmitter<Notice> for LanguageServers {}

impl LanguageServers {
    pub fn new(root: PathBuf, servers_dir: Option<PathBuf>) -> Self {
        let search_path = servers::search_path(
            std::env::var_os("PATH").as_deref(),
            crate::app_data::home_dir().as_deref(),
        );
        Self {
            root,
            search_path,
            servers_dir,
            laravel_app: None,
            announce_laravel: false,
            restarts: HashMap::new(),
            phpactor: None,
            phpactor_is_primary: false,
            servers: HashMap::new(),
            downloads: Vec::new(),
            documents: Vec::new(),
            pulls: HashMap::new(),
            waiting: Vec::new(),
        }
    }

    /// エディタで開いたファイルを、その言語のサーバーに見せる。サーバーがなければ何もしない。
    pub fn open_document(
        &mut self,
        path: PathBuf,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let kinds = self.kinds_for(&path);
        self.show_to(&kinds, path, editor, cx);
    }

    /// `path` を見せるサーバー。
    fn kinds_for(&mut self, path: &Path) -> Vec<ServerKind> {
        let Some(kind) = ServerKind::for_language(languages::language_for(path)) else {
            return Vec::new();
        };
        if kind != ServerKind::Php {
            return vec![kind];
        }
        let php = PHP_SERVERS.to_vec();
        let Some(app) = laravel::app_dir(path, &self.root) else {
            return php;
        };
        // PHP のサーバーは Blade の構文を知らず、誤った診断を出すので、Laravel のアプリでは見せない。
        let mut kinds = if laravel::is_blade(path) {
            Vec::new()
        } else {
            php
        };
        if *self.laravel_app.get_or_insert_with(|| app.clone()) == app {
            kinds.push(ServerKind::Laravel);
        }
        kinds
    }

    /// `kind` のサーバーに見せるディレクトリ。
    fn root_for(&self, kind: ServerKind) -> &Path {
        match (kind, &self.laravel_app) {
            (ServerKind::Laravel, Some(app)) => app,
            _ => &self.root,
        }
    }

    /// `path` を、`kinds` のサーバーに見せる。起動していなければ起動する。
    fn show_to(
        &mut self,
        kinds: &[ServerKind],
        path: PathBuf,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        if kinds.is_empty() {
            return;
        }
        let Some(uri) = uri::from_path(&path) else {
            return;
        };
        if self
            .documents
            .iter()
            .any(|document| document.editor == editor)
        {
            return;
        }
        let edits = cx.subscribe(&editor, |this, editor, event: &InputEditsEvent, cx| {
            this.sync_edits(&editor, event, cx);
        });
        let synced = editor.read(cx).text().clone();
        self.documents.push(Document {
            uri,
            path,
            editor,
            views: kinds
                .iter()
                .map(|kind| ServerView {
                    kind: *kind,
                    version: 0,
                    synced: synced.clone(),
                    provider: None,
                    diagnostics: Vec::new(),
                })
                .collect(),
            _edits: edits,
        });
        let ix = self.documents.len() - 1;
        let mut missing = Vec::new();
        for kind in kinds {
            match self.servers.get(kind) {
                None => missing.push(*kind),
                Some(Server::Running(_)) => self.open_on_server(ix, *kind, cx),
                Some(Server::Downloading | Server::Starting) => self.connect_editor(ix, cx),
                Some(Server::Offered(_) | Server::Standby | Server::Unavailable) => {}
            }
        }
        // Laravel のアプリでは PHP のサーバーも使うので、Blade を先に開いても一緒に起動する
        // （ダウンロードの確認や、PHP がないことの知らせを 2 度に分けない）。
        if missing.contains(&ServerKind::Laravel) {
            let php = PHP_SERVERS
                .into_iter()
                .filter(|kind| !missing.contains(kind) && !self.servers.contains_key(kind))
                .collect::<Vec<_>>();
            missing.splice(0..0, php);
        }
        if !missing.is_empty() {
            self.start(missing, self.documents[ix].path.clone(), cx);
        }
    }

    /// 保存したことを知らせる。
    pub fn saved(&mut self, editor: &Entity<EditorState>) {
        let Some(document) = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)
        else {
            return;
        };
        for kind in document.opened() {
            let Some(Server::Running(running)) = self.servers.get(&kind) else {
                continue;
            };
            running
                .server
                .notify::<DidSaveTextDocument>(&DidSaveTextDocumentParams {
                    text_document: TextDocumentIdentifier {
                        uri: document.uri.clone(),
                    },
                    text: None,
                });
        }
    }

    /// エディタで閉じたファイルを、サーバーから外す。
    pub fn close_document(&mut self, editor: &Entity<EditorState>) {
        let Some(ix) = self
            .documents
            .iter()
            .position(|document| document.editor == *editor)
        else {
            return;
        };
        let document = self.documents.remove(ix);
        for kind in document.opened() {
            let Some(Server::Running(running)) = self.servers.get(&kind) else {
                continue;
            };
            running
                .server
                .notify::<DidCloseTextDocument>(&DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier {
                        uri: document.uri.clone(),
                    },
                });
        }
    }

    /// 開いているファイルのパスが変わった。新しいパスの言語のサーバーに見せ直す。
    pub fn rename_document(
        &mut self,
        path: PathBuf,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        self.close_document(editor);
        editor.update(cx, |editor, cx| {
            clear_language_features(editor);
            cx.notify();
        });
        self.open_document(path, editor.clone(), cx);
    }

    /// エディタから補完などの受け口と診断を外す。信頼を取り消したときに呼ぶ。
    pub fn detach_editors(&mut self, cx: &mut Context<Self>) {
        for document in self.documents.drain(..) {
            document.editor.update(cx, |editor, cx| {
                clear_language_features(editor);
                cx.notify();
            });
        }
        self.servers.clear();
        self.readiness_changed(cx);
    }

    /// `kinds` のサーバーを探して起動する。プロジェクトや `PATH` になく、ダウンロードした
    /// ものもなければ、ダウンロードしてよいかをまとめて尋ねる。
    fn start(&mut self, kinds: Vec<ServerKind>, file: PathBuf, cx: &mut Context<Self>) {
        for kind in &kinds {
            self.servers.insert(*kind, Server::Starting);
        }
        self.accept_definitions(&kinds, cx);
        let root = self.root.clone();
        let search_path = self.search_path.clone();
        let servers_dir = self.servers_dir.clone();
        let laravel_app = self.laravel_app.clone();
        cx.spawn(async move |this, cx| {
            let located = cx
                .background_spawn(async move {
                    kinds
                        .into_iter()
                        .map(|kind| {
                            let mut located = servers::locate(
                                kind,
                                &file,
                                &root,
                                &search_path,
                                servers_dir.as_deref(),
                            );
                            if let Located::Ready(launch) = &mut located {
                                patch_phpactor(kind, launch);
                            }
                            if let (Located::Ready(launch), Some(app), Some(servers_dir)) =
                                (&mut located, &laravel_app, &servers_dir)
                            {
                                add_laravel_stubs(kind, launch, app, &root, servers_dir);
                            }
                            (kind, located)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                let mut downloads = Vec::new();
                let mut without_runtime = Vec::new();
                for (kind, located) in located {
                    match located {
                        Located::Ready(launch) => this.launch(kind, launch, cx),
                        Located::Download(package) => downloads.push((kind, package)),
                        Located::NeedsRuntime(runtime) => {
                            without_runtime.push((kind, runtime));
                            this.unavailable(kind, None, cx);
                        }
                        Located::Unavailable => this.unavailable(kind, None, cx),
                    }
                }
                if let Some(notice) = runtime_notice(&without_runtime) {
                    cx.emit(notice);
                }
                this.offer_downloads(downloads, cx);
                this.assign_phpactor(cx);
            })
            .ok();
        })
        .detach();
    }

    fn offer_downloads(&mut self, downloads: Vec<(ServerKind, Package)>, cx: &mut Context<Self>) {
        let mut items: Vec<DownloadItem> = Vec::new();
        for (kind, package) in downloads {
            let Some(artifact) = download::artifact(package).filter(|_| self.servers_dir.is_some())
            else {
                self.unavailable(kind, None, cx);
                continue;
            };
            // HTML・CSS・JSON は 1 つのパッケージを分け合う。尋ねている最中なら、重ねて尋ねない。
            let asked = self
                .servers
                .values()
                .any(|server| matches!(server, Server::Offered(offered) if *offered == package));
            self.servers.insert(kind, Server::Offered(package));
            self.disconnect(kind, cx);
            self.readiness_changed(cx);
            if !asked {
                items.push(DownloadItem {
                    package,
                    name: artifact.name,
                    source: artifact.source,
                    version: artifact.version,
                    megabytes: artifact.megabytes,
                    purpose: artifact.purpose,
                    terms: artifact.terms,
                });
            }
        }
        if let Some(destination) = self.servers_dir.clone()
            && !items.is_empty()
        {
            cx.emit(LanguageServersEvent::OfferDownload(DownloadOffer {
                items,
                phpactor_ready: self.phpactor.is_some(),
                destination,
            }));
        }
    }

    /// ダウンロードしている最中のもの。変わるたびに `notify` する。
    pub fn downloads(&self) -> &[Download] {
        &self.downloads
    }

    /// `package` のダウンロードの進み具合を覚える。終わったら `None` を渡す。
    pub fn set_download_progress(
        &mut self,
        package: Package,
        progress: Option<DownloadProgress>,
        cx: &mut Context<Self>,
    ) {
        let ix = self
            .downloads
            .iter()
            .position(|download| download.package == package);
        match (ix, progress) {
            (Some(ix), Some(progress)) => self.downloads[ix].progress = progress,
            (Some(ix), None) => {
                self.downloads.remove(ix);
            }
            (None, Some(progress)) => {
                let Some(artifact) = download::artifact(package) else {
                    return;
                };
                self.downloads.push(Download {
                    package,
                    name: artifact.name,
                    progress,
                });
            }
            (None, None) => return,
        }
        cx.notify();
    }

    /// 尋ねた `package` をダウンロードして、それを待っているサーバーを起動する。
    pub fn download(&mut self, package: Package, cx: &mut Context<Self>) {
        let (Some(servers_dir), Some(artifact)) =
            (self.servers_dir.clone(), download::artifact(package))
        else {
            return;
        };
        let kinds: Vec<ServerKind> = self
            .servers
            .iter()
            .filter(|(_, server)| matches!(server, Server::Offered(offered) if *offered == package))
            .map(|(kind, _)| *kind)
            .collect();
        if kinds.is_empty() {
            return;
        }
        for kind in &kinds {
            self.servers.insert(*kind, Server::Downloading);
        }
        self.accept_definitions(&kinds, cx);
        let search_path = self.search_path.clone();
        let root = self.root.clone();
        let laravel_app = self.laravel_app.clone();
        self.set_download_progress(package, Some(artifact.first_step()), cx);
        let (report, mut progress) = async_mpsc::unbounded();
        cx.spawn(async move |this, cx| {
            let installing = kinds.clone();
            let installed = cx.background_spawn(async move {
                let dir = download::install(artifact, &servers_dir, &search_path, &|progress| {
                    report.unbounded_send(progress).ok();
                })?;
                let runtime = servers::find_runtime(package, &search_path)
                    .map_err(|label| anyhow::anyhow!("{label} が見つかりません"))?;
                let launches = installing.into_iter().map(|kind| {
                    let mut launch =
                        servers::installed_launch(kind, package, &dir, runtime.as_deref());
                    patch_phpactor(kind, &mut launch);
                    if let Some(app) = &laravel_app {
                        add_laravel_stubs(kind, &mut launch, app, &root, &servers_dir);
                    }
                    (kind, launch)
                });
                anyhow::Ok(launches.collect::<Vec<_>>())
            });
            // 終わると `report` が捨てられて抜ける。プロジェクトが閉じても、ダウンロードは
            // 終わりまで続ける。
            while let Some(progress) = progress.next().await {
                this.update(cx, |this, cx| {
                    this.set_download_progress(package, Some(progress), cx);
                })
                .ok();
            }
            let installed = installed.await;
            this.update(cx, |this, cx| {
                this.set_download_progress(package, None, cx);
                match installed {
                    Ok(launches) => {
                        this.announce_laravel |= package == Package::LaravelLsp;
                        for (kind, launch) in launches {
                            this.servers.insert(kind, Server::Starting);
                            this.readiness_changed(cx);
                            this.launch(kind, launch, cx);
                        }
                        this.assign_phpactor(cx);
                    }
                    Err(error) => {
                        for kind in kinds {
                            this.unavailable(
                                kind,
                                Some(format!("ダウンロードできません: {error:#}")),
                                cx,
                            );
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 使えるようになった `kind` のサーバーを起動する。Phpactor は控えさせるだけなので、
    /// 後で [`Self::assign_phpactor`] を呼ぶ。
    fn launch(&mut self, kind: ServerKind, launch: servers::Launch, cx: &mut Context<Self>) {
        if kind == ServerKind::Php {
            self.phpactor = Some(launch);
            self.servers.insert(kind, Server::Standby);
            self.readiness_changed(cx);
        } else {
            self.run(kind, launch, cx);
        }
    }

    /// Intelephense の状態に合わせて、Phpactor の役を決める。Intelephense を使えない・
    /// 使わないなら主として起動し、使えるなら補助として要るまで控えさせる。
    fn assign_phpactor(&mut self, cx: &mut Context<Self>) {
        let kind = ServerKind::Php;
        let standby = match self.servers.get(&kind) {
            Some(Server::Standby) => true,
            Some(Server::Running(_)) => false,
            _ => return,
        };
        match self.servers.get(&ServerKind::Intelephense) {
            Some(Server::Offered(_) | Server::Unavailable) | None => {
                if standby || !self.phpactor_is_primary {
                    self.disconnect(kind, cx);
                    self.run_phpactor(true, cx);
                }
            }
            Some(Server::Running(_)) if !standby && self.phpactor_is_primary => {
                self.phpactor_is_primary = false;
                self.disconnect(kind, cx);
                // 落とすと、プロセスを止める。
                self.servers.insert(kind, Server::Standby);
                self.readiness_changed(cx);
            }
            // 起動やダウンロードの結果を待つ。
            Some(_) => {}
        }
    }

    fn run_phpactor(&mut self, primary: bool, cx: &mut Context<Self>) {
        let Some(launch) = self.phpactor.clone() else {
            return;
        };
        self.phpactor_is_primary = primary;
        self.servers.insert(ServerKind::Php, Server::Starting);
        self.accept_definitions(&[ServerKind::Php], cx);
        let launch = if primary {
            launch
        } else {
            servers::without_phpactor_diagnostics(launch)
        };
        self.run(ServerKind::Php, launch, cx);
    }

    /// `kind` に、ほかのサーバーが見つけられない定義だけを尋ねるか。
    fn is_backup(&self, kind: ServerKind) -> bool {
        kind == ServerKind::Php && !self.phpactor_is_primary
    }

    /// `launch` でサーバーを起動し、初期化してから、待っていたファイルを見せる。
    fn run(&mut self, kind: ServerKind, launch: servers::Launch, cx: &mut Context<Self>) {
        let servers::Launch {
            program,
            args,
            env,
            settings,
            initialization_options,
        } = launch;
        let root = self.root_for(kind).to_path_buf();
        let (incoming, mut messages) = async_mpsc::unbounded();
        let server = match LanguageServer::spawn(
            &program,
            &args,
            &env,
            settings,
            &root,
            &self.search_path,
            incoming,
        ) {
            Ok(server) => Rc::new(server),
            Err(error) => {
                self.unavailable(kind, Some(error.to_string()), cx);
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let initialized = server
                .request::<Initialize>(&initialize_params(kind, &root, initialization_options))
                .await;
            let result = match initialized {
                Ok(result) => result,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        this.unavailable(kind, Some(error.to_string()), cx);
                    })
                    .ok();
                    return;
                }
            };
            server.notify::<Initialized>(&lsp_types::InitializedParams {});
            let receive = cx.spawn({
                let this = this.clone();
                async move |cx| {
                    while let Some(message) = messages.next().await {
                        let alive = this
                            .update(cx, |this, cx| this.handle_message(kind, message, cx))
                            .is_ok();
                        if !alive {
                            break;
                        }
                    }
                }
            });
            this.update(cx, |this, cx| {
                this.servers.insert(
                    kind,
                    Server::Running(running(kind, server, &result, receive)),
                );
                this.report_rust_files(kind, cx);
                this.await_indexing(kind, cx);
                for ix in 0..this.documents.len() {
                    this.open_on_server(ix, kind, cx);
                }
                this.readiness_changed(cx);
                // Phpactor の起動中に、Intelephense が使えるようになっていることもある。
                if PHP_SERVERS.contains(&kind) {
                    this.assign_phpactor(cx);
                }
                if kind == ServerKind::Laravel && std::mem::take(&mut this.announce_laravel) {
                    cx.emit(
                        Notice::info(
                            "ルート・設定・ビューなどの補完・診断・定義へ移動を使えます。",
                        )
                        .title("Laravel LSP を有効にしました"),
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// rust-analyzer に、渡された変更を順に知らせ続ける。サーバーを外すと終わる。
    fn report_rust_files(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if kind != ServerKind::RustAnalyzer {
            return;
        }
        let root = self.root.clone();
        let Some(Server::Running(running)) = self.servers.get_mut(&kind) else {
            return;
        };
        let (sender, mut received) = async_mpsc::unbounded::<FileChanges>();
        running.rust_changes = Some(sender);
        let server = Rc::downgrade(&running.server);
        cx.spawn(async move |_, cx| {
            let mut files = cx
                .background_spawn(async move { RustFiles::scan(root) })
                .await;
            while let Some(batch) = received.next().await {
                let changes;
                (files, changes) = cx
                    .background_spawn(async move {
                        let changes = files.update(&batch);
                        (files, changes)
                    })
                    .await;
                let Some(server) = server.upgrade() else {
                    break;
                };
                if !changes.is_empty() {
                    server
                        .notify::<DidChangeWatchedFiles>(&DidChangeWatchedFilesParams { changes });
                }
            }
        })
        .detach();
    }

    /// プロジェクトのファイルが変わった。自分で見張らないサーバー（rust-analyzer・Intelephense・
    /// Laravel LSP）に知らせる。ほかのサーバーは、自分で見張るか、開いているファイルだけで足りる。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        if let Some(Server::Running(running)) = self.servers.get(&ServerKind::RustAnalyzer)
            && let Some(sender) = &running.rust_changes
        {
            sender.unbounded_send(changes.clone()).ok();
        }
        for kind in [ServerKind::Intelephense, ServerKind::Laravel] {
            let Some(Server::Running(running)) = self.servers.get(&kind) else {
                continue;
            };
            if changes.needs_rescan() {
                // どこが変わったか分からないので、起動し直して集め直させる。ビルドなどで続く間は
                // 待つ。
                let settled = cx.background_executor().timer(RESTART_DELAY);
                let restart = cx.spawn(async move |this, cx| {
                    settled.await;
                    this.update(cx, |this, cx| this.restart(kind, cx)).ok();
                });
                self.restarts.insert(kind, restart);
                continue;
            }
            let root = self.root_for(kind);
            let changes: Vec<FileEvent> = changes
                .paths()
                .iter()
                .filter_map(|path| match kind {
                    ServerKind::Intelephense => intelephense::file_event(path, root),
                    // Laravel LSP はパスしか見ないので、作成・削除を調べて分けることはしない。
                    _ => laravel::is_relevant(path, root)
                        .then(|| uri::from_path(path))
                        .flatten()
                        .map(|uri| FileEvent::new(uri, FileChangeType::CHANGED)),
                })
                .collect();
            if !changes.is_empty() {
                running
                    .server
                    .notify::<DidChangeWatchedFiles>(&DidChangeWatchedFilesParams { changes });
            }
        }
    }

    fn restart(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if !matches!(self.servers.get(&kind), Some(Server::Running(_))) {
            return;
        }
        let Some(file) = self
            .documents
            .iter()
            .find(|document| document.views.iter().any(|view| view.kind == kind))
            .map(|document| document.path.clone())
        else {
            // 見せているファイルがなければ、次に開いたときに起動する。
            self.servers.remove(&kind);
            self.readiness_changed(cx);
            return;
        };
        self.disconnect(kind, cx);
        self.start(vec![kind], file, cx);
    }

    /// `kind` のサーバーの診断と補完などを、エディタから外す。ほかのサーバーの機能は残す。
    fn disconnect(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        for ix in 0..self.documents.len() {
            let Some(view) = self.documents[ix].view_mut(kind) else {
                continue;
            };
            view.diagnostics.clear();
            if view.provider.take().is_some() {
                self.documents[ix].show_diagnostics(cx);
            }
            self.connect_editor(ix, cx);
        }
    }

    fn unavailable(&mut self, kind: ServerKind, message: Option<String>, cx: &mut Context<Self>) {
        self.servers.insert(kind, Server::Unavailable);
        self.disconnect(kind, cx);
        self.readiness_changed(cx);
        if let Some(message) = message {
            cx.emit(Notice::warning(message).title(format!("{} を使えません", kind.name())));
        }
        if kind == ServerKind::Intelephense {
            self.assign_phpactor(cx);
        }
    }

    /// `ix` のファイルを開いたことを `kind` のサーバーに知らせ、エディタに補完などの受け口を
    /// 付ける。そのサーバーに見せるファイルでなければ、何もしない。
    fn open_on_server(&mut self, ix: usize, kind: ServerKind, cx: &mut Context<Self>) {
        let Some(Server::Running(running)) = self.servers.get(&kind) else {
            return;
        };
        let document = &mut self.documents[ix];
        let text = document.editor.read(cx).text().clone();
        let uri = document.uri.clone();
        let language_id = servers::language_id(&document.path).to_owned();
        let Some(view) = document.view_mut(kind) else {
            return;
        };
        view.version = 1;
        view.synced = text.clone();
        running
            .server
            .notify::<DidOpenTextDocument>(&DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: uri.clone(),
                    language_id,
                    version: view.version,
                    text: text.to_string(),
                },
            });
        view.provider = Some(Rc::new(DocumentProvider::new(
            running.server.clone(),
            uri,
            running.encoding,
            running.trigger_characters.clone(),
            kind.defines_names_only(),
        )));
        self.connect_editor(ix, cx);
        self.pull_diagnostics(kind, cx);
    }

    /// `ix` のファイルのエディタの補完などの受け口を、いま見せているサーバーにつなぎ直す。
    fn connect_editor(&self, ix: usize, cx: &mut Context<Self>) {
        let document = &self.documents[ix];
        let primary = || {
            document
                .views
                .iter()
                .filter(|view| !self.is_backup(view.kind))
        };
        let providers: Vec<_> = primary().filter_map(|view| view.provider.clone()).collect();
        let preparing = primary().any(|view| {
            self.servers
                .get(&view.kind)
                .is_some_and(Server::is_preparing)
        });
        if providers.is_empty() && !preparing {
            document.editor.update(cx, |editor, cx| {
                clear_language_features(editor);
                cx.notify();
            });
            return;
        }
        let answers = !providers.is_empty();
        let provider = Rc::new(CombinedProvider::new(providers));
        let definitions = DefinitionSource {
            servers: cx.weak_entity(),
            editor: document.editor.downgrade(),
            servers_dir: self.servers_dir.clone(),
        };
        let open_location = {
            let this = cx.entity().downgrade();
            let own_uri = document.uri.clone();
            let editor = document.editor.downgrade();
            // 補助のサーバーが答えた定義の位置も直せるよう、すべてのサーバーから探す。
            let provider = CombinedProvider::new(
                document
                    .views
                    .iter()
                    .filter_map(|view| view.provider.clone())
                    .collect(),
            );
            Rc::new(
                move |params: &lsp_types::ShowDocumentParams, window: &mut Window, cx: &mut App| {
                    if params.uri == own_uri {
                        let Some(target) = params.selection else {
                            return false;
                        };
                        // いまはエディタの更新の中なので、終わってから動かす。部品に任せると、
                        // 移動する前の位置が分からない。
                        let editor = editor.clone();
                        let this = this.clone();
                        window.defer(cx, move |_, cx| {
                            let Some(editor) = editor.upgrade() else {
                                return;
                            };
                            let from = editor.update(cx, |state, cx| {
                                let from = state.cursor_position();
                                let start = state.text().position_to_offset(&target.start);
                                let end = state.text().position_to_offset(&target.end);
                                state.set_selected_range(start..end, cx);
                                center_cursor(state, cx);
                                from
                            });
                            this.update(cx, |_, cx| {
                                cx.emit(LanguageServersEvent::MovedWithin { editor, from });
                            })
                            .ok();
                        });
                        return true;
                    }
                    let Some(path) = uri::to_path(&params.uri) else {
                        return false;
                    };
                    let position = params.selection.map_or_default(|range| range.start);
                    let encoding = provider.encoding_of(params);
                    this.update(cx, |_, cx| {
                        cx.emit(LanguageServersEvent::OpenLocation {
                            path,
                            position,
                            encoding,
                        });
                    })
                    .is_ok()
                },
            )
        };
        document.editor.update(cx, |editor, cx| {
            let lsp = editor.lsp_mut();
            // 準備ができるまで待つのは定義だけなので、ほかの受け口は、答えるサーバーがあれば付ける。
            lsp.completion_provider = answers.then(|| provider.clone() as _);
            lsp.hover_provider = answers.then_some(provider as _);
            lsp.definition_provider = Some(Rc::new(definitions));
            lsp.show_document = Some(open_location);
            cx.notify();
        });
    }

    fn sync_edits(
        &mut self,
        editor: &Entity<EditorState>,
        event: &InputEditsEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self
            .documents
            .iter_mut()
            .find(|document| document.editor == *editor)
        else {
            return;
        };
        let Some((_, latest)) = event.edits().last() else {
            return;
        };
        let text = editor.read(cx).text().clone();
        let mut changed = Vec::new();
        for view in &mut document.views {
            if view.provider.is_none() {
                view.synced = latest.clone();
                continue;
            }
            let Some(Server::Running(running)) = self.servers.get(&view.kind) else {
                continue;
            };
            let content_changes = view.changes(event, &text, running);
            view.synced = text.clone();
            view.version += 1;
            running
                .server
                .notify::<DidChangeTextDocument>(&DidChangeTextDocumentParams {
                    text_document: VersionedTextDocumentIdentifier {
                        uri: document.uri.clone(),
                        version: view.version,
                    },
                    content_changes,
                });
            changed.push(view.kind);
        }
        for kind in changed {
            self.pull_diagnostics(kind, cx);
        }
    }

    fn handle_message(&mut self, kind: ServerKind, message: ServerMessage, cx: &mut Context<Self>) {
        match message {
            ServerMessage::Notification { method, params } => match method.as_str() {
                PublishDiagnostics::METHOD => {
                    if let Ok(params) = serde_json::from_value::<PublishDiagnosticsParams>(params) {
                        self.set_diagnostics(kind, &params.uri, &params.diagnostics, cx);
                    }
                }
                Progress::METHOD => {
                    if let Ok(params) = serde_json::from_value::<ProgressParams>(params) {
                        self.track_indexing(kind, params, cx);
                    }
                }
                SERVER_STATUS => self.track_loading(kind, &params, cx),
                client::DIAGNOSTIC_REFRESH => self.pull_diagnostics(kind, cx),
                ShowMessage::METHOD | client::SHOW_MESSAGE_REQUEST => {
                    show_message(kind, params, cx);
                }
                _ => {}
            },
            ServerMessage::Exited { stderr } => {
                let detail = stderr.lines().rev().find(|line| !line.trim().is_empty());
                self.unavailable(
                    kind,
                    Some(format!(
                        "言語サーバーが終了しました{}",
                        detail.map_or_default(|line| format!("：{line}"))
                    )),
                    cx,
                );
            }
        }
    }

    /// 索引を作り始めるまでの間も、準備中として扱う。知らせてこないサーバー（設定で索引を
    /// 切った Phpactor など）を待ち続けないよう、時間で打ち切る。
    fn await_indexing(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        // 主の Phpactor は、索引を待たずに分かるところから答えさせる。
        let waits = kind == ServerKind::Intelephense || self.is_backup(kind);
        if !waits && !matches!(kind, ServerKind::Php | ServerKind::RustAnalyzer) {
            return;
        }
        let Some(Server::Running(running)) = self.servers.get_mut(&kind) else {
            return;
        };
        running.loading = waits;
        running.unreported = true;
        let waited = Rc::downgrade(&running.server);
        let grace = cx.background_executor().timer(INDEXING_GRACE);
        running.grace = Some(cx.spawn(async move |this, cx| {
            grace.await;
            this.update(cx, |this, cx| {
                // 待っている間に起動し直したサーバーには触れない。
                if let Some(Server::Running(running)) = this.servers.get_mut(&kind)
                    && running.unreported
                    && waited.ptr_eq(&Rc::downgrade(&running.server))
                {
                    running.unreported = false;
                    // rust-analyzer では、読み込んでいる間を表す。
                    if waits {
                        running.loading = false;
                    }
                    this.readiness_changed(cx);
                }
            })
            .ok();
        }));
    }

    /// PHP のサーバーの索引の作成を追う。終わったら、開いているファイルを調べ直させる
    /// （Phpactor は、編集されるまで調べ直さない）。
    fn track_indexing(&mut self, kind: ServerKind, params: ProgressParams, cx: &mut Context<Self>) {
        let Some(Server::Running(running)) = self.servers.get_mut(&kind) else {
            return;
        };
        let ProgressParamsValue::WorkDone(progress) = params.value;
        match progress {
            WorkDoneProgress::Begin(begin) if kind.is_indexing_title(&begin.title) => {
                running.indexing = Some(params.token);
                running.loading = false;
                running.unreported = false;
                self.readiness_changed(cx);
            }
            WorkDoneProgress::End(_) if running.indexing.as_ref() == Some(&params.token) => {
                running.indexing = None;
                self.resend_documents(kind, cx);
                self.readiness_changed(cx);
            }
            _ => {}
        }
    }

    /// rust-analyzer がプロジェクトを読み込んでいるかを覚える。
    fn track_loading(&mut self, kind: ServerKind, status: &Value, cx: &mut Context<Self>) {
        let (Some(Server::Running(running)), Some(quiescent)) =
            (self.servers.get_mut(&kind), status["quiescent"].as_bool())
        else {
            return;
        };
        if running.loading == quiescent || running.unreported {
            running.loading = !quiescent;
            running.unreported = false;
            self.readiness_changed(cx);
        }
    }

    /// 準備をしている最中のサーバーの名前。ダウンロードしているものは [`Self::downloads`] に
    /// あるので含めない。変わるたびに `notify` する。
    pub fn preparing(&self) -> Vec<&'static str> {
        let mut names: Vec<_> = self
            .servers
            .iter()
            .filter(|(_, server)| server.is_preparing() && !matches!(server, Server::Downloading))
            .map(|(kind, _)| kind.name())
            .collect();
        names.sort_unstable();
        names
    }

    /// サーバーの準備の状態が変わった。待っている問い合わせに、尋ね直させる。
    fn readiness_changed(&mut self, cx: &mut Context<Self>) {
        self.waiting.clear();
        cx.notify();
    }

    /// `kind` のサーバーが、これから索引を作り始めるものとして待たせる。
    fn expect_indexing(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if let Some(Server::Running(running)) = self.servers.get_mut(&kind) {
            running.unreported = true;
            running.grace = None;
            self.readiness_changed(cx);
        }
    }

    fn is_unreported(&self, kind: ServerKind) -> bool {
        matches!(self.servers.get(&kind), Some(Server::Running(running)) if running.unreported)
    }

    /// サーバーの準備の状態が変わると終わる。
    fn wait_for_readiness(&mut self) -> oneshot::Receiver<()> {
        let (sender, receiver) = oneshot::channel();
        self.waiting.retain(|waiting| !waiting.is_canceled());
        self.waiting.push(sender);
        receiver
    }

    /// 準備を始めた `kinds` のサーバーに見せるファイルで、定義へ移動を受け付けて待たせる。
    fn accept_definitions(&mut self, kinds: &[ServerKind], cx: &mut Context<Self>) {
        for (ix, document) in self.documents.iter().enumerate() {
            if document.views.iter().any(|view| kinds.contains(&view.kind)) {
                self.connect_editor(ix, cx);
            }
        }
        self.readiness_changed(cx);
    }

    /// `editor` のファイルの `offset` の定義を、いま使えるサーバーに尋ねる。見せていない
    /// ファイルなら `None`。
    fn ask_definition(
        &mut self,
        editor: EntityId,
        text: &Rope,
        offset: usize,
    ) -> Option<definitions::Asked> {
        self.ask_definition_of(editor, text, offset, |this, kind| !this.is_backup(kind))
    }

    /// ほかのサーバーが見つけられなかった定義を、補助の Phpactor に尋ねる。控えていれば
    /// 起動する。尋ねても仕方がなければ `None`。
    fn ask_backup_definition(
        &mut self,
        editor: EntityId,
        text: &Rope,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> Option<definitions::Asked> {
        let kind = ServerKind::Php;
        let shown = self
            .documents
            .iter()
            .find(|document| document.editor.entity_id() == editor)?
            .views
            .iter()
            .any(|view| view.kind == kind);
        // コメントや空白のために、起動して索引を作らせない。
        if !shown || !self.is_backup(kind) || !providers::has_name(text, offset) {
            return None;
        }
        match self.servers.get(&kind)? {
            Server::Standby => self.run_phpactor(false, cx),
            Server::Starting | Server::Running(_) => {}
            Server::Downloading | Server::Offered(_) | Server::Unavailable => return None,
        }
        self.ask_definition_of(editor, text, offset, |_, asked| asked == kind)
    }

    fn ask_definition_of(
        &mut self,
        editor: EntityId,
        text: &Rope,
        offset: usize,
        asks: impl Fn(&Self, ServerKind) -> bool,
    ) -> Option<definitions::Asked> {
        let views: Vec<_> = self
            .documents
            .iter()
            .find(|document| document.editor.entity_id() == editor)?
            .views
            .iter()
            .filter(|view| asks(self, view.kind))
            .collect();
        let preparing = views.iter().any(|view| {
            self.servers
                .get(&view.kind)
                .is_some_and(Server::is_preparing)
        });
        let providers: Vec<_> = views
            .iter()
            .filter_map(|view| view.provider.clone())
            .collect();
        let changed = preparing.then(|| self.wait_for_readiness());
        Some(definitions::Asked::new(
            providers.into_iter(),
            text,
            offset,
            changed,
        ))
    }

    /// 開いているファイルの全体を `kind` のサーバーに送り直し、診断を調べ直させる。
    fn resend_documents(&mut self, kind: ServerKind, cx: &App) {
        let Some(Server::Running(running)) = self.servers.get(&kind) else {
            return;
        };
        for document in &mut self.documents {
            let text = document.editor.read(cx).text().clone();
            let uri = document.uri.clone();
            let Some(view) = document
                .view_mut(kind)
                .filter(|view| view.provider.is_some())
            else {
                continue;
            };
            view.version += 1;
            running
                .server
                .notify::<DidChangeTextDocument>(&DidChangeTextDocumentParams {
                    text_document: VersionedTextDocumentIdentifier {
                        uri,
                        version: view.version,
                    },
                    content_changes: vec![TextDocumentContentChangeEvent {
                        range: None,
                        range_length: None,
                        text: text.to_string(),
                    }],
                });
            view.synced = text;
        }
    }

    /// `kind` のサーバーが答えた、`uri` のファイルの診断（位置はサーバーの単位）を出す。
    fn set_diagnostics(
        &mut self,
        kind: ServerKind,
        uri: &Uri,
        diagnostics: &[Diagnostic],
        cx: &mut Context<Self>,
    ) {
        if self.is_backup(kind) {
            return;
        }
        let Some(Server::Running(running)) = self.servers.get(&kind) else {
            return;
        };
        for document in self
            .documents
            .iter_mut()
            .filter(|document| document.uri == *uri)
        {
            let text = document.editor.read(cx).text().clone();
            let Some(view) = document.view_mut(kind) else {
                continue;
            };
            view.diagnostics = diagnostics
                .iter()
                // 索引ができるまでは、実在するものも見つからないと答える。
                .filter(|diagnostic| {
                    running.indexing.is_none()
                        || diagnostic.code != Some(NumberOrString::String(UNRESOLVED_NAME.into()))
                })
                .cloned()
                .map(|mut diagnostic| {
                    diagnostic.range = lsp_types::Range::new(
                        position::to_editor(&text, diagnostic.range.start, running.encoding),
                        position::to_editor(&text, diagnostic.range.end, running.encoding),
                    );
                    diagnostic
                })
                .collect();
            document.show_diagnostics(cx);
        }
    }

    /// 診断を問い合わせるサーバー（pull）に、開いているファイルの診断を尋ねる。
    /// 編集が続く間は尋ねず、止まってから尋ねる。ほかのファイルの変更で診断が変わることが
    /// あるので、そのサーバーに見せているファイルをすべて尋ね直す。
    fn pull_diagnostics(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if self.is_backup(kind) {
            return;
        }
        let Some(Server::Running(running)) = self.servers.get(&kind) else {
            return;
        };
        if !running.pull_diagnostics {
            return;
        }
        let server = running.server.clone();
        let delay = cx.background_executor().timer(PULL_DELAY);
        let task = cx.spawn(async move |this, cx| {
            delay.await;
            let Ok(documents) = this.update(cx, |this, _| {
                this.documents
                    .iter()
                    .filter(|document| document.opened().any(|opened| opened == kind))
                    .map(|document| document.uri.clone())
                    .collect::<Vec<_>>()
            }) else {
                return;
            };
            for uri in documents {
                let report = server
                    .request::<DocumentDiagnosticRequest>(&DocumentDiagnosticParams {
                        text_document: TextDocumentIdentifier { uri: uri.clone() },
                        identifier: None,
                        previous_result_id: None,
                        work_done_progress_params: WorkDoneProgressParams::default(),
                        partial_result_params: PartialResultParams::default(),
                    })
                    .await;
                if let Ok(DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(
                    report,
                ))) = report
                {
                    let items = report.full_document_diagnostic_report.items;
                    this.update(cx, |this, cx| this.set_diagnostics(kind, &uri, &items, cx))
                        .ok();
                }
            }
        });
        self.pulls.insert(kind, task);
    }
}

fn running(
    kind: ServerKind,
    server: Rc<LanguageServer>,
    result: &InitializeResult,
    receive: Task<()>,
) -> Running {
    let capabilities = &result.capabilities;
    let change = match &capabilities.text_document_sync {
        Some(TextDocumentSyncCapability::Kind(kind)) => Some(*kind),
        Some(TextDocumentSyncCapability::Options(options)) => options.change,
        None => None,
    };
    let full_sync = change == Some(TextDocumentSyncKind::FULL);
    Running {
        server,
        encoding: Encoding::from_server(
            capabilities.position_encoding.as_ref(),
            kind.unstated_encoding(),
        ),
        full_sync,
        pull_diagnostics: capabilities.diagnostic_provider.is_some(),
        trigger_characters: capabilities
            .completion_provider
            .as_ref()
            .and_then(|completion| completion.trigger_characters.clone())
            .unwrap_or_default(),
        indexing: None,
        loading: false,
        unreported: false,
        grace: None,
        will_rename: capabilities
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.file_operations.as_ref())
            .is_some_and(|operations| operations.will_rename.is_some()),
        rust_changes: None,
        _messages: receive,
    }
}

/// サーバーが利用者に見せるよう求めた文を知らせる。Intelephense の規約は、知らせを隠すことを
/// 禁じている。
fn show_message(kind: ServerKind, params: Value, cx: &mut Context<LanguageServers>) {
    // 選択肢の付いたもの（`ShowMessageRequestParams`）も、ほかの項目は同じ。
    let Ok(params) = serde_json::from_value::<ShowMessageParams>(params) else {
        return;
    };
    let notice = match params.typ {
        MessageType::ERROR => Notice::error(params.message),
        MessageType::WARNING => Notice::warning(params.message),
        _ => Notice::info(params.message),
    };
    cx.emit(notice.title(kind.name()));
}

/// Node.js・PHP（2 つ目の値）が見つからず使えないサーバーの知らせ。一緒に使うサーバーは
/// 同じ理由で使えないので、1 つにまとめる。
fn runtime_notice(missing: &[(ServerKind, &str)]) -> Option<Notice> {
    let lacks = |kind| missing.iter().any(|(missing, _)| *missing == kind);
    match (lacks(ServerKind::Intelephense), lacks(ServerKind::Php)) {
        (true, true) => Some(
            Notice::warning(
                "Node.js と PHP が見つかりません（PATH を探しました）。Node.js を入れると \
                 Intelephense を、PHP を入れると Phpactor を使えます。",
            )
            .title("PHP の言語サーバーを使えません"),
        ),
        (true, false) => Some(
            Notice::info(
                "Node.js を入れると、型をより詳しく追える Intelephense を使えます\
                 （無料。PATH に Node.js が見つかりませんでした）。",
            )
            .title("PHP には Phpactor を使います"),
        ),
        // Phpactor は補助なので、それだけがなくても知らせない。
        _ => missing
            .iter()
            .find(|(kind, _)| *kind != ServerKind::Php)
            .map(|(kind, runtime)| {
                let name = kind.name();
                Notice::warning(format!(
                    "{runtime} が見つかりません（PATH を探しました）。{name} を使うには {runtime} を入れてください"
                ))
                .title(format!("{name} を使えません"))
            }),
    }
}

fn clear_language_features(editor: &mut EditorState) {
    let lsp = editor.lsp_mut();
    lsp.completion_provider = None;
    lsp.hover_provider = None;
    lsp.definition_provider = None;
    lsp.show_document = None;
    if let Some(set) = editor.diagnostics_mut() {
        set.clear();
    }
}

#[allow(deprecated)]
fn initialize_params(
    kind: ServerKind,
    root: &Path,
    initialization_options: Value,
) -> InitializeParams {
    let root_uri = uri::from_path(root);
    let name = root
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    InitializeParams {
        process_id: Some(std::process::id()),
        root_uri: root_uri.clone(),
        initialization_options: Some(initialization_options).filter(|options| !options.is_null()),
        workspace_folders: root_uri.map(|uri| vec![WorkspaceFolder { uri, name }]),
        client_info: Some(ClientInfo {
            name: "taso-code".into(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
        }),
        capabilities: ClientCapabilities {
            general: Some(GeneralClientCapabilities {
                // エディタは列を文字で数えるので、UTF-32 を選んでくれれば変換が要らない。
                position_encodings: Some(vec![
                    PositionEncodingKind::UTF32,
                    PositionEncodingKind::UTF16,
                ]),
                ..Default::default()
            }),
            // 設定を尋ねられたら答える（vtsls は、これがないと設定を尋ねない）。
            workspace: Some(lsp_types::WorkspaceClientCapabilities {
                configuration: Some(true),
                workspace_edit: Some(WorkspaceEditClientCapabilities {
                    document_changes: Some(true),
                    resource_operations: Some(vec![ResourceOperationKind::Rename]),
                    ..Default::default()
                }),
                file_operations: Some(WorkspaceFileOperationsClientCapabilities {
                    will_rename: Some(true),
                    ..Default::default()
                }),
                // 引き受けると、rust-analyzer は自分で見張らない（`rust_files`）。
                did_change_watched_files: (kind == ServerKind::RustAnalyzer).then_some(
                    DidChangeWatchedFilesClientCapabilities {
                        dynamic_registration: Some(true),
                        relative_pattern_support: Some(true),
                    },
                ),
                ..Default::default()
            }),
            // PHP のサーバーの索引の終わりを知るため（`track_indexing`）。
            window: Some(WindowClientCapabilities {
                work_done_progress: Some(true),
                ..Default::default()
            }),
            text_document: Some(TextDocumentClientCapabilities {
                synchronization: Some(TextDocumentSyncClientCapabilities {
                    did_save: Some(true),
                    ..Default::default()
                }),
                completion: Some(CompletionClientCapabilities {
                    // スニペット（`$1` など）は展開できないので、受け取らない。
                    completion_item: Some(CompletionItemCapability {
                        snippet_support: Some(false),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                hover: Some(HoverClientCapabilities {
                    content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
                    ..Default::default()
                }),
                definition: Some(GotoCapability {
                    link_support: Some(true),
                    ..Default::default()
                }),
                publish_diagnostics: Some(PublishDiagnosticsClientCapabilities::default()),
                ..Default::default()
            }),
            experimental: Some(json!({"serverStatusNotification": true})),
            ..Default::default()
        },
        ..Default::default()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::io::{BufReader, Write as _};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use gpui_kit::component::input::EditorState;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, Task, TestAppContext, WindowBounds,
        WindowOptions, point, px, size,
    };
    use lsp_types::Position;
    use serde_json::{Value, json};

    use super::{LanguageServers, transport};
    use crate::editor_tabs::EditorTabs;

    const FAKE_ENV: &str = "TASO_FAKE_LSP";
    const LOG_ENV: &str = "TASO_FAKE_LSP_LOG";
    const CONFIG_ENV: &str = "TASO_FAKE_LSP_CONFIG";

    /// 偽のサーバーがログに残すメソッド。
    const RECORDED: [&str; 15] = [
        "initialize",
        "textDocument/didOpen",
        "textDocument/didChange",
        "textDocument/didSave",
        "textDocument/didClose",
        "textDocument/completion",
        "textDocument/hover",
        "textDocument/definition",
        "textDocument/diagnostic",
        "textDocument/rename",
        "workspace/willRenameFiles",
        "workspace/executeCommand",
        "phpactor/indexer/reindex",
        "workspace/didChangeWatchedFiles",
        "$/cancelRequest",
    ];

    /// 偽のサーバーの、設定（`results` など）がないときの答え。
    fn default_answer(method: &str, message: &Value) -> Option<Value> {
        Some(match method {
            "initialize" => json!({"capabilities": {
                "positionEncoding": "utf-16",
                "textDocumentSync": 2,
                "hoverProvider": true,
                "diagnosticProvider": {
                    "interFileDependencies": false,
                    "workspaceDiagnostics": false
                }
            }}),
            "textDocument/diagnostic" => json!({
                "kind": "full",
                "items": [{
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 3}
                    },
                    "severity": 1,
                    "message": "fake error"
                }]
            }),
            "shutdown" | "phpactor/indexer/reindex" => Value::Null,
            "textDocument/definition" if message["params"]["position"]["line"] == json!(0) => {
                json!({
                    "uri": message["params"]["textDocument"]["uri"],
                    "range": {
                        "start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 3}
                    }
                })
            }
            _ => return None,
        })
    }

    /// 偽のサーバーが受け取ったメッセージを、ログに 1 行足す。
    fn record(log: &Path, message: &Value) {
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(log) {
            writeln!(file, "{message}").unwrap();
        }
    }

    /// `holdAnswer` のファイルがある間は、`method` の答えを待たせる。
    fn wait_while_held(config: &Value, method: Option<&str>) {
        if let Some(file) = method.and_then(|method| config["holdAnswer"][method].as_str()) {
            while Path::new(file).exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// 偽の言語サーバー。通常のテストとしては何もしない。
    ///
    /// 環境変数 `TASO_FAKE_LSP` があるときだけ、標準入出力で最小限の LSP を話す
    /// （`node_modules` に置いた `sh` のスクリプトが、このテストを子プロセスとして起動する）。
    /// 定義は、1 行目なら同じファイルの先頭と答え、ほかの行なら答えない。
    /// 受け取った `initialize`・ファイルの知らせ・補完などの要求・取りやめは、1 行 1 件で
    /// `TASO_FAKE_LSP_LOG` のファイルに足す。
    ///
    /// `TASO_FAKE_LSP_CONFIG`（JSON）があれば、ふるまいを変える。
    /// - `capabilities`: `initialize` で答える能力
    /// - `results`: 要求のメソッドごとの答え
    /// - `publish`: `didOpen` を受けたら送る診断
    /// - `send`: メソッドごとの、送るメッセージの一覧の並び。そのメソッドを n 回目に受けたら
    ///   n 番目の一覧を順に送る。`publishDiagnostics` の `uri` には、受けたメッセージの
    ///   ファイルを入れる
    /// - `answers`: メソッドごとの答えの並び。n 回目には n 番目を答え、尽きたら `results` などに従う。
    ///   `{"error": …}` なら、エラーとして答える
    /// - `exitOn`: このメソッドを受けたら終了する
    /// - `holdAnswer`: メソッドごとのファイル。ある間は答えを待たせる
    ///
    /// どのスクリプトも、[`hold`] のファイルがある間は起動を待つ。
    #[test]
    fn fake_language_server() {
        if std::env::var_os(FAKE_ENV).is_none() {
            return;
        }
        let log_path = std::env::var_os(LOG_ENV).map(PathBuf::from);
        let config: Value = std::env::var(CONFIG_ENV)
            .ok()
            .and_then(|config| serde_json::from_str(&config).ok())
            .unwrap_or_default();
        let mut stdin = BufReader::new(std::io::stdin().lock());
        let mut stdout = std::io::stdout().lock();
        let mut received = std::collections::HashMap::<String, usize>::new();
        while let Ok(Some(body)) = transport::read_message(&mut stdin) {
            let Ok(message) = serde_json::from_slice::<Value>(&body) else {
                continue;
            };
            let method = message.get("method").and_then(Value::as_str);
            // こちらから送った要求への答えは、`$response` として記録する。
            if method.is_none()
                && let Some(path) = &log_path
            {
                let response = json!({
                    "method": "$response",
                    "id": message["id"],
                    "result": message["result"]
                });
                record(path, &response);
            }
            if method.is_some_and(|method| RECORDED.contains(&method))
                && let Some(path) = &log_path
            {
                record(path, &message);
            }
            if method.is_some() && method == config["exitOn"].as_str() {
                eprintln!("fake server crashed");
                std::process::exit(1);
            }
            if method == Some("textDocument/didOpen") && config["publish"].is_array() {
                let notification = json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": {
                        "uri": message["params"]["textDocument"]["uri"],
                        "diagnostics": config["publish"]
                    }
                });
                transport::write_message(&mut stdout, notification.to_string().as_bytes()).unwrap();
            }
            let mut in_turn = None;
            if let Some(method) = method {
                let count = received.entry(method.to_owned()).or_default();
                in_turn = config["answers"][method].get(*count).cloned();
                for send in config["send"][method][*count]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    let mut notification = send.clone();
                    notification["jsonrpc"] = "2.0".into();
                    if notification["method"] == "textDocument/publishDiagnostics" {
                        notification["params"]["uri"] =
                            message["params"]["textDocument"]["uri"].clone();
                    }
                    transport::write_message(&mut stdout, notification.to_string().as_bytes())
                        .unwrap();
                }
                *count += 1;
            }
            let configured = method.and_then(|method| match method {
                "initialize" => config
                    .get("capabilities")
                    .map(|capabilities| json!({"capabilities": capabilities})),
                _ => config["results"].get(method).cloned(),
            });
            let Some(result) = in_turn
                .or(configured)
                .or_else(|| default_answer(method?, &message))
            else {
                continue;
            };
            wait_while_held(&config, method);
            // 要求（`id` のあるもの）にだけ答える。
            if let Some(id) = message.get("id") {
                let reply = match result.get("error") {
                    Some(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
                    None => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                };
                transport::write_message(&mut stdout, reply.to_string().as_bytes()).unwrap();
            }
        }
    }

    /// 置いておくと、`log` のサーバーの起動を止めるファイル。
    pub(crate) fn hold(log: &Path) -> PathBuf {
        log.with_extension("hold")
    }

    /// 偽の `php` で動く Phpactor。`PATH` に Node.js がないので、主のサーバーになる。
    /// このモジュールの外（E2E）で使う。
    pub(crate) struct FakePhpactor(super::multi_server_tests::Fixture);

    impl FakePhpactor {
        /// ふるまいは `config`（[`fake_language_server`]）で変える。
        pub(crate) fn new(config: &Value) -> Self {
            let fixture = super::multi_server_tests::Fixture::empty();
            fixture.add_php(config);
            fixture.install_phpactor();
            Self(fixture)
        }

        pub(crate) fn log(&self) -> &Path {
            &self.0.phpactor_log
        }

        /// 利用者の `PATH` やダウンロードしたサーバーの代わりに、これを使わせる。サーバーを
        /// 起動する前に呼ぶ。
        pub(crate) fn serve(&self, servers: &mut LanguageServers) {
            servers.search_path = vec![self.0.bin.clone()];
            servers.servers_dir = Some(self.0.servers_dir.clone());
        }
    }

    pub(crate) struct Project {
        /// 消えないよう持っておく。
        _dir: tempfile::TempDir,
        pub(crate) root: PathBuf,
        pub(crate) file: PathBuf,
        pub(crate) log: PathBuf,
        /// 偽のサーバーを起動するスクリプト。
        tsc: PathBuf,
    }

    impl Project {
        /// 偽のサーバーのふるまいを `config`（[`fake_language_server`]）で変える。起動する前に呼ぶ。
        pub(crate) fn configure(&self, config: &Value) {
            let script = fs::read_to_string(&self.tsc).unwrap();
            let configured = script.replacen(
                "\nexec ",
                &format!("\nexport {CONFIG_ENV}='{config}'\nexec "),
                1,
            );
            fs::write(&self.tsc, configured).unwrap();
        }
    }

    /// `node_modules` に TypeScript `version` と、その `tsc` として偽のサーバーを置いたプロジェクト。
    pub(crate) fn project(version: &str) -> Project {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let log = root.join("lsp.log");
        let node_modules = root.join("node_modules");
        fs::create_dir_all(node_modules.join("typescript")).unwrap();
        fs::write(
            node_modules.join("typescript/package.json"),
            format!(r#"{{"name":"typescript","version":"{version}"}}"#),
        )
        .unwrap();
        let platform = match std::env::consts::OS {
            "macos" => "darwin",
            _ => "linux",
        };
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            _ => "x64",
        };
        let tsc = node_modules
            .join(format!("@typescript/typescript-{platform}-{arch}"))
            .join("lib/tsc");
        fs::create_dir_all(tsc.parent().unwrap()).unwrap();
        // テストの実行ファイル自身を、偽のサーバーとして起動する（`-q` で、ハーネスの
        // 「test … 」の行が標準出力のメッセージに混ざらないようにする）。
        fs::write(
            &tsc,
            format!(
                "#!/bin/sh\nwhile [ -e '{}' ]; do sleep 0.02; done\n\
                 export {FAKE_ENV}=1\nexport {LOG_ENV}='{}'\n\
                 exec '{}' --exact lsp::tests::fake_language_server --nocapture -q\n",
                hold(&log).display(),
                log.display(),
                std::env::current_exe().unwrap().display()
            ),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&tsc, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let file = root.join("src/main.ts");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "let a = 1;\n").unwrap();
        Project {
            _dir: dir,
            root,
            file,
            log,
            tsc,
        }
    }

    pub(super) async fn open_window(cx: &mut TestAppContext) -> AnyWindowHandle {
        open_tabs_window(cx).await.0
    }

    /// ウィンドウと、その中に描いている `EditorTabs`。
    pub(super) async fn open_tabs_window(
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<EditorTabs>) {
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(600.), px(400.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(EditorTabs::new),
            )
        })
        .await
        .expect("open test window")
    }

    pub(super) fn new_editor(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        text: &str,
    ) -> Entity<EditorState> {
        let text = text.to_owned();
        cx.update_window(handle, |_, window, cx| {
            cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("typescript")
                    .default_value(text)
            })
        })
        .unwrap()
    }

    /// 条件が成り立つまで、子プロセスとのやり取りを進めながら待つ。
    #[track_caller]
    pub(super) fn wait_until(
        cx: &mut TestAppContext,
        mut done: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        crate::test_wait::wait_until(cx, |cx| {
            // 診断の問い合わせの待ち時間（`PULL_DELAY`）を進める。
            cx.executor().advance_clock(Duration::from_millis(100));
            done(cx)
        });
    }

    /// 偽のサーバーが記録したメッセージのうち、`method` のもの。
    pub(crate) fn logged(log: &Path, method: &str) -> Vec<Value> {
        fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|message| message["method"] == method)
            .collect()
    }

    pub(super) fn diagnostic_count(cx: &mut TestAppContext, editor: &Entity<EditorState>) -> usize {
        cx.update(|cx| {
            editor
                .read(cx)
                .diagnostics()
                .map_or(0, |set| set.iter().count())
        })
    }

    #[gpui_kit::test]
    async fn opening_a_typescript_file_starts_the_server_and_shows_its_diagnostics(
        cx: &mut TestAppContext,
    ) {
        let project = project("7.1.2");
        let handle = open_window(cx).await;
        let editor = new_editor(cx, handle, "let a = 1;\n");
        let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(project.root.clone(), None)));

        cx.update(|cx| {
            servers.update(cx, |servers, cx| {
                servers.open_document(project.file.clone(), editor.clone(), cx);
            });
        });
        wait_until(cx, |cx| {
            logged(&project.log, "textDocument/didOpen").len() == 1
                && diagnostic_count(cx, &editor) > 0
        });

        let opened = logged(&project.log, "textDocument/didOpen");
        assert_eq!(opened.len(), 1);
        let item = &opened[0]["params"]["textDocument"];
        assert_eq!(item["text"], "let a = 1;\n");
        assert_eq!(item["languageId"], "typescript");
        assert_eq!(item["version"], 1);
        assert!(item["uri"].as_str().unwrap().ends_with("/src/main.ts"));
        // 問い合わせた診断（エラー 1 件）がエディタに出る。
        assert_eq!(diagnostic_count(cx, &editor), 1);
    }

    #[gpui_kit::test]
    async fn typing_sends_an_incremental_change(cx: &mut TestAppContext) {
        let project = project("7.1.2");
        let handle = open_window(cx).await;
        let editor = new_editor(cx, handle, "let a = 1;\n");
        let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(project.root.clone(), None)));
        cx.update(|cx| {
            servers.update(cx, |servers, cx| {
                servers.open_document(project.file.clone(), editor.clone(), cx);
            });
        });
        wait_until(cx, |_| {
            !logged(&project.log, "textDocument/didOpen").is_empty()
        });

        // カーソルは先頭にあるので、そこに挿入する。
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| editor.insert("// ", window, cx));
        })
        .unwrap();
        wait_until(cx, |_| {
            !logged(&project.log, "textDocument/didChange").is_empty()
        });

        let changes = logged(&project.log, "textDocument/didChange");
        assert_eq!(changes.len(), 1);
        let params = &changes[0]["params"];
        assert_eq!(params["textDocument"]["version"], 2);
        assert_eq!(
            params["contentChanges"],
            json!([{
                "range": {
                    "start": {"line": 0, "character": 0},
                    "end": {"line": 0, "character": 0}
                },
                "text": "// "
            }])
        );
    }

    /// 偽のサーバーに `text` を見せたエディタ。
    async fn served_editor(
        cx: &mut TestAppContext,
        project: &Project,
        text: &str,
    ) -> (
        AnyWindowHandle,
        Entity<EditorState>,
        Entity<LanguageServers>,
    ) {
        let handle = open_window(cx).await;
        let editor = new_editor(cx, handle, text);
        let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(project.root.clone(), None)));
        cx.update(|cx| {
            servers.update(cx, |servers, cx| {
                servers.open_document(project.file.clone(), editor.clone(), cx);
            });
        });
        wait_until(cx, |_| {
            !logged(&project.log, "textDocument/didOpen").is_empty()
        });
        (handle, editor, servers)
    }

    fn definitions(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        editor: &Entity<EditorState>,
        offset: usize,
    ) -> Task<anyhow::Result<Vec<lsp_types::LocationLink>>> {
        cx.update_window(handle, |_, window, cx| {
            let editor = editor.read(cx);
            let text = editor.text().clone();
            let provider = editor.lsp().definition_provider.clone().unwrap();
            provider.definitions(&text, offset, window, cx)
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn one_definition_request_is_shared_within_a_word_until_an_edit(cx: &mut TestAppContext) {
        let project = project("7.1.2");
        let (handle, editor, _servers) = served_editor(cx, &project, "let abc = 1;\n").await;
        cx.executor().allow_parking();

        // マウスが単語の中を動くと、前の問い合わせの結果を待たずに次を尋ねる。
        drop(definitions(cx, handle, &editor, 4));
        let links = definitions(cx, handle, &editor, 5).await.unwrap();
        assert_eq!(links.len(), 1);
        // 届いた後も使い回す。
        assert_eq!(definitions(cx, handle, &editor, 6).await.unwrap(), links);
        assert_eq!(logged(&project.log, "textDocument/definition").len(), 1);
        assert_eq!(logged(&project.log, "$/cancelRequest").len(), 0);

        // 別の単語は尋ね直す。
        definitions(cx, handle, &editor, 1).await.unwrap();
        assert_eq!(logged(&project.log, "textDocument/definition").len(), 2);

        // 編集の後は、同じ範囲の単語でも尋ね直す。
        cx.update_window(handle, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(0, 12), window, cx);
                editor.insert(" ", window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        definitions(cx, handle, &editor, 1).await.unwrap();
        assert_eq!(logged(&project.log, "textDocument/definition").len(), 3);
    }

    #[gpui_kit::test]
    async fn a_definition_request_nobody_waits_for_is_cancelled(cx: &mut TestAppContext) {
        let project = project("7.1.2");
        let (handle, editor, _servers) = served_editor(cx, &project, "let a;\nabc;\n").await;
        cx.executor().allow_parking();

        // 2 行目の定義には、偽のサーバーは答えない。
        drop(definitions(cx, handle, &editor, 8));
        definitions(cx, handle, &editor, 1).await.unwrap();
        wait_until(cx, |_| !logged(&project.log, "$/cancelRequest").is_empty());

        let asked = logged(&project.log, "textDocument/definition");
        let cancelled = logged(&project.log, "$/cancelRequest");
        assert_eq!(cancelled.len(), 1);
        assert_eq!(cancelled[0]["params"]["id"], asked[0]["id"]);
    }

    #[gpui_kit::test]
    async fn closing_a_document_sends_did_close(cx: &mut TestAppContext) {
        let project = project("7.1.2");
        let handle = open_window(cx).await;
        let editor = new_editor(cx, handle, "let a = 1;\n");
        let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(project.root.clone(), None)));
        cx.update(|cx| {
            servers.update(cx, |servers, cx| {
                servers.open_document(project.file.clone(), editor.clone(), cx);
            });
        });
        wait_until(cx, |_| {
            !logged(&project.log, "textDocument/didOpen").is_empty()
        });

        cx.update(|cx| servers.update(cx, |servers, _| servers.close_document(&editor)));
        wait_until(cx, |_| {
            !logged(&project.log, "textDocument/didClose").is_empty()
        });

        let closed = logged(&project.log, "textDocument/didClose");
        assert_eq!(closed.len(), 1);
        assert!(
            closed[0]["params"]["textDocument"]["uri"]
                .as_str()
                .unwrap()
                .ends_with("/src/main.ts")
        );
    }

    #[gpui_kit::test]
    async fn without_typescript_7_no_server_starts_and_nothing_is_reported(
        cx: &mut TestAppContext,
    ) {
        // TypeScript 6 までは対象外。
        let project = project("6.0.2");
        let handle = open_window(cx).await;
        let editor = new_editor(cx, handle, "let a = 1;\n");
        let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(project.root.clone(), None)));
        let notices = crate::notifications::record_notices(&servers, cx);

        cx.update(|cx| {
            servers.update(cx, |servers, cx| {
                servers.open_document(project.file.clone(), editor.clone(), cx);
            });
        });
        // 探すのはバックグラウンドで行うので、見つからないと分かるまで待つ。
        wait_until(cx, |cx| {
            cx.update(|cx| {
                matches!(
                    servers.read(cx).servers.get(&super::ServerKind::TypeScript),
                    Some(super::Server::Unavailable)
                )
            })
        });

        assert!(notices.borrow().is_empty());
        assert!(!project.log.exists());
        assert_eq!(diagnostic_count(cx, &editor), 0);
    }
}

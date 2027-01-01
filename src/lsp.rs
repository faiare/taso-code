//! 言語サーバー（LSP）。
//!
//! プロジェクトを信頼したときだけ使う。サーバーは言語ごとに、その言語のファイルを
//! 初めて開いたときに起動し、プロジェクトのウィンドウを閉じると止める。

mod call_hierarchy;
pub mod calls;
mod cargo_checks;
mod clangd;
#[cfg(test)]
mod clangd_tests;
mod client;
mod code_actions;
#[cfg(test)]
mod code_actions_tests;
mod combined;
pub mod completion_items;
mod content_mappers;
#[cfg(test)]
mod content_mappers_tests;
mod dart;
mod definitions;
#[cfg(test)]
mod definitions_tests;
pub mod developer_tools;
mod document_symbols;
#[cfg(test)]
mod document_symbols_tests;
pub mod download;
mod embedded_classes;
mod embedded_graphql;
mod external_schemas;
mod file_requests;
mod formatting;
#[cfg(test)]
mod html_class_tests;
mod index_dirs;
mod inlay_hints;
mod laravel;
mod laravel_app;
mod moved_imports;
#[cfg(test)]
mod multi_server_tests;
#[cfg(test)]
mod new_servers_tests;
mod occurrences;
mod php_files;
mod position;
mod problems;
#[cfg(test)]
mod problems_tests;
mod providers;
#[cfg(test)]
mod real_servers_tests;
mod rebuild;
#[cfg(test)]
mod rebuild_tests;
mod refactoring;
#[cfg(test)]
mod refactoring_tests;
mod references;
#[cfg(test)]
mod references_tests;
#[cfg(test)]
mod refresh_tests;
pub mod ruby;
mod semantic_tokens;
pub mod servers;
mod snippet;
mod swift;
mod symbols;
mod typescript_switch;
#[cfg(test)]
mod typescript_switch_tests;
pub mod uri;
mod vue;
#[cfg(test)]
mod vue_tests;
mod watch_registrations;
mod watched_files;
mod workspace_edit;
mod xcode;
#[cfg(test)]
mod xcode_tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::{mpsc as async_mpsc, oneshot};
use gpui_kit::component::input::{EditorState, InputEditsEvent, Rope, RopeExt as _};
use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, Entity, EntityId, EventEmitter, Subscription, Task,
    WeakEntity, Window,
};
use lsp_types::notification::{
    DidChangeConfiguration, DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument,
    DidOpenTextDocument, DidSaveTextDocument, Initialized, Notification as _, Progress,
    PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    DocumentDiagnosticRequest, InlayHintRefreshRequest, RegisterCapability, Request,
    SemanticTokensRefresh, UnregisterCapability,
};
use lsp_types::{
    ClientCapabilities, ClientInfo, CompletionClientCapabilities, CompletionItemCapability,
    CompletionItemCapabilityResolveSupport, Diagnostic, DidChangeConfigurationParams,
    DidChangeTextDocumentParams, DidChangeWatchedFilesClientCapabilities,
    DidChangeWatchedFilesParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, DocumentDiagnosticParams, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, DynamicRegistrationClientCapabilities, FileChangeType,
    FileEvent, GeneralClientCapabilities, GotoCapability, HoverClientCapabilities,
    InitializeParams, InitializeResult, InlayHintClientCapabilities,
    InlayHintWorkspaceClientCapabilities, MarkupKind, MessageType, OneOf, PartialResultParams,
    Position, PositionEncodingKind, ProgressParams, ProgressParamsValue, ProgressToken,
    PublishDiagnosticsClientCapabilities, PublishDiagnosticsParams, RenameClientCapabilities,
    ResourceOperationKind, SemanticTokensWorkspaceClientCapabilities, ShowMessageParams,
    SignatureHelpClientCapabilities, TextDocumentClientCapabilities,
    TextDocumentContentChangeEvent, TextDocumentIdentifier, TextDocumentItem,
    TextDocumentSyncCapability, TextDocumentSyncClientCapabilities, TextDocumentSyncKind, Uri,
    VersionedTextDocumentIdentifier, WindowClientCapabilities, WorkDoneProgress,
    WorkDoneProgressParams, WorkspaceEditClientCapabilities,
    WorkspaceFileOperationsClientCapabilities, WorkspaceFolder,
};

use serde_json::{Value, json};

use crate::debugger::{Debugger, ValueHover};
use crate::dependencies::{DependencyVersions, VersionCompletions, WarningsChanged};
use crate::editor_scroll::center_cursor;
use crate::file_watcher::FileChanges;
use crate::languages::comments::language_at;
use crate::localization::{self, tr, tr_format};
use crate::notifications::Notice;
use crate::settings::Settings;
use crate::shutdown;
use crate::{document, file_types};
pub use call_hierarchy::{Call, CallDirection, Callable};
use cargo_checks::CargoChecks;
use client::{LanguageServer, ServerMessage, StopOnDrop};
pub use code_actions::OfferedAction;
use code_actions::{ActionSource, ActionSupport, Offers};
use combined::CombinedProvider;
use content_mappers::MapperSetup;
use definitions::DefinitionSource;
pub use definitions::{Goto, Place};
pub use download::{Package, Progress as DownloadProgress, Source as DownloadSource, Text};
use file_requests::FileFeatures;
pub use index_dirs::{IndexDir, Unremoved, find as find_indexes, remove as remove_indexes};
use laravel_app::AppData;
pub use occurrences::Occurrence;
pub use position::{Encoding, to_editor as to_editor_position};
pub use problems::{DiagnosticsChanged, Problem};
use problems::{EDITOR_ENCODING, Unopened};
use providers::{CompletionSupport, DocumentProvider};
pub use refactoring::Symbol;
pub use references::Reference;
pub use semantic_tokens::NameToken;
use servers::Located;
pub use servers::ServerKind;
pub use symbols::SymbolLocation;
use typescript_switch::{Decision, TypeScriptSwitch};
use watched_files::WatchedFiles;
pub use workspace_edit::{Move, ProjectEdit};
use xcode::XcodeSetup;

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
    /// 本文に重ねて出すもの（インレイヒントなど）を、サーバーが尋ね直すよう求めた。
    AnswersOutdated,
    /// メニューで選ばれたコードアクションを適用する。
    ApplyAction(Rc<OfferedAction>),
}

/// ダウンロードを尋ねるときに見せること。一緒に使うものは、1 度にまとめて尋ねる。
#[derive(Clone)]
pub struct DownloadOffer {
    pub items: Vec<DownloadItem>,
    pub destination: PathBuf,
}

#[derive(Clone)]
pub struct DownloadItem {
    pub package: Package,
    pub name: Text,
    pub source: DownloadSource,
    pub version: &'static str,
    pub megabytes: u32,
    pub purpose: Text,
}

/// ダウンロードしているサーバー。
pub struct Download {
    pub name: &'static str,
    pub progress: DownloadProgress,
}

/// 1 つのプロジェクトの言語サーバーと、それに見せているファイル。
pub struct LanguageServers {
    root: PathBuf,
    /// 設定で足したディレクトリを除いた、プログラムを探すディレクトリ。
    base_search_path: Vec<PathBuf>,
    /// ダウンロードしたサーバーを置くディレクトリ。`None` ならダウンロードを使わない。
    servers_dir: Option<PathBuf>,
    /// Laravel LSP に見せるアプリのディレクトリ。最初に見つけたものにし、ほかのアプリの
    /// ファイルは見せない（1 つのサーバーは 1 つのアプリしか扱えない）。
    laravel_app: Option<PathBuf>,
    laravel_data: AppData,
    /// ruby-lsp を動かすディレクトリ。最初に開いた Ruby のファイルで決める。
    ruby_project: Option<PathBuf>,
    /// Laravel LSP が次に起動したら、使えるようになったことを知らせる。初めてダウンロードした
    /// 直後だけ立てる（プロジェクトを開くたびや、更新・起動し直したときには知らせない）。
    announce_laravel: bool,
    /// 変更が落ち着いたら起動し直すサーバー。
    restarts: HashMap<ServerKind, Task<()>>,
    typescript: TypeScriptSwitch,
    servers: HashMap<ServerKind, Server>,
    /// 起動したサーバー。初期化している間も持つ。除くと止まる。
    processes: HashMap<ServerKind, StopOnDrop>,
    /// ダウンロードしている最中のもの。始めた順に並べる。
    downloads: Vec<(Package, DownloadProgress)>,
    documents: Vec<Document>,
    unopened: Unopened,
    cargo_checks: CargoChecks,
    /// 診断の問い合わせ。次の問い合わせを決めたら、前のものは捨てる。
    pulls: HashMap<ServerKind, Task<()>>,
    /// 準備が進むのを待っている、定義の問い合わせ。捨てると知らせになる。
    waiting: Vec<oneshot::Sender<()>>,
    offers: Offers,
    /// 依存の版。その警告と補完を、サーバーのものと一緒に出す。
    dependencies: Option<(Entity<DependencyVersions>, Subscription)>,
    debugger: Option<WeakEntity<Debugger>>,
    /// 利用者の取り込んだ、GraphQL のスキーマ。
    external_schemas: Vec<PathBuf>,
    xcode: XcodeSetup,
    mappers: MapperSetup,
    /// `pause` で止めている数。0 でなければ、サーバーを起動しない。
    pauses: usize,
    /// `pause` のたびに増やす。前の世代で始めた起動は、続きをしない。
    generation: usize,
}

/// 編集が止まってから、診断を問い合わせるまでの時間。
const PULL_DELAY: Duration = Duration::from_millis(300);

/// rust-analyzer が、プロジェクトを読み込み終えたか（`quiescent`）などを知らせる拡張。
const SERVER_STATUS: &str = "experimental/serverStatus";

/// 起動した rust-analyzer が、プロジェクトを読み込み始めたと知らせてくるのを待つ時間。
const LOADING_GRACE: Duration = Duration::from_secs(3);

/// 大量の変更が落ち着いてから、サーバーを起動し直すまでの時間。
const RESTART_DELAY: Duration = Duration::from_secs(1);

enum Server {
    /// ダウンロードしている（許可を受けたか、前に入れたものの更新）。終わったら起動する。
    Downloading,
    /// 探している・起動して初期化している。
    Starting,
    /// `Package` をダウンロードしてよいかを尋ねている。断られたら、プロジェクトを開き直す
    /// までこのまま。
    Offered(Package),
    Running(Running),
    /// 見つからない・起動できない・終了した。プロジェクトを開き直すまで起動し直さない。
    Unavailable,
}

#[allow(clippy::struct_excessive_bools)]
struct Running {
    server: Rc<LanguageServer>,
    encoding: Encoding,
    full_sync: bool,
    /// 診断を、サーバーが送ってくるのではなく、こちらから問い合わせる（`textDocument/diagnostic`）。
    pull_diagnostics: bool,
    trigger_characters: Vec<String>,
    completion_support: CompletionSupport,
    /// PHP のサーバーがプロジェクトの索引を作っている間の、進み具合の知らせの印。
    indexing: Option<ProgressToken>,
    /// rust-analyzer がプロジェクトを読み込んでいる（`SERVER_STATUS`）。
    loading: bool,
    /// 起動した直後の rust-analyzer で、読み込みを始めると知らせてくるかもしれない。参照の
    /// 書き換えは、揃っていない答えを使わないよう、これが下りるまで待つ。
    unreported: bool,
    /// ファイルを移す前に、参照の書き換えを尋ねられる（`workspace/willRenameFiles`）。
    will_rename: bool,
    /// 名前を変えられるかを、新しい名前を決める前に尋ねられる（`textDocument/prepareRename`）。
    prepares_rename: bool,
    /// ファイルを整形できる（`textDocument/formatting`）。
    formats: bool,
    /// ファイルの一部だけを整形できる（`textDocument/rangeFormatting`）。
    formats_ranges: bool,
    /// シンボルを名前で探せる（`workspace/symbol`）。
    finds_symbols: bool,
    /// 使用箇所を探せる（`textDocument/references`）。
    finds_references: bool,
    /// 開いているファイルについて尋ねられること。
    file_features: FileFeatures,
    actions: ActionSupport,
    /// ファイルの変更の渡し先（`report_files`）。`ServerKind::registers_watchers` のものだけ。
    watching: Option<async_mpsc::UnboundedSender<Watching>>,
    _messages: Task<()>,
}

/// ファイルの見張りについて、サーバーに知らせる処理（`report_files`）に順に渡すこと。
enum Watching {
    Changed(FileChanges),
    /// サーバーが見張りを頼んできた（`client/registerCapability`）。
    Registered(Value),
    Unregistered(Value),
    /// ここまでを知らせ終えたら、捨てて知らせる。
    Told(oneshot::Sender<()>),
}

struct Document {
    uri: Uri,
    path: PathBuf,
    editor: Entity<EditorState>,
    /// このファイルを見せるサーバー。答えを並べるときは、この順にする。
    views: Vec<ServerView>,
    /// 依存の脆弱性の警告。位置はエディタの単位。
    warnings: Vec<Rc<Diagnostic>>,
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
    /// サーバーが送ってきた診断。位置はエディタの単位。
    published: Vec<Rc<Diagnostic>>,
    /// 尋ねた答えの診断。位置はエディタの単位。rust-analyzer は、`cargo check` の結果を送ってきて、
    /// 独自の解析は答えで返すので、分けて持つ。
    pulled: Vec<Rc<Diagnostic>>,
}

/// 診断がどう届いたか。
#[derive(Clone, Copy)]
enum Origin {
    Published,
    Pulled,
}

impl Server {
    /// 使えるようになるのを待てば、いまはない答えが得られるかもしれない。
    fn is_preparing(&self) -> bool {
        match self {
            Self::Downloading | Self::Starting => true,
            Self::Running(running) => running.loading || running.indexing.is_some(),
            Self::Offered(_) | Self::Unavailable => false,
        }
    }
}

impl Running {
    /// 揃った答えを返せる。
    fn is_ready(&self) -> bool {
        !self.loading && !self.unreported && self.indexing.is_none()
    }
}

impl ServerView {
    fn new(kind: ServerKind, synced: Rope) -> Self {
        Self {
            kind,
            version: 0,
            synced,
            provider: None,
            published: Vec::new(),
            pulled: Vec::new(),
        }
    }
}

impl Document {
    /// `kind` のサーバーに見せるファイルか。起動を待っているものも含む。
    fn is_shown_to(&self, kind: ServerKind) -> bool {
        self.views.iter().any(|view| view.kind == kind)
    }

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

    /// サーバーごと、届き方ごとの診断。
    fn diagnostics(&self) -> impl Iterator<Item = (Encoding, &[Rc<Diagnostic>])> {
        self.views
            .iter()
            .flat_map(|view| [&view.pulled, &view.published])
            .map(|diagnostics| (EDITOR_ENCODING, diagnostics.as_slice()))
    }

    /// すべての診断を、まとめてエディタに出す。
    fn show_diagnostics(&self, cx: &mut App) {
        // エディタは、位置の順に並んでいるものとして探す。
        let diagnostics =
            problems::with_warnings(problems::merged(self.diagnostics()), &self.warnings)
                .into_iter()
                .map(|problem| (*problem.diagnostic).clone());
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

impl EventEmitter<LanguageServersEvent> for LanguageServers {}
impl EventEmitter<Notice> for LanguageServers {}

impl LanguageServers {
    pub fn new(root: PathBuf, servers_dir: Option<PathBuf>) -> Self {
        let base_search_path = servers::search_path(
            std::env::var_os("PATH").as_deref(),
            crate::app_data::home_dir().as_deref(),
        );
        Self {
            root,
            base_search_path,
            servers_dir,
            laravel_app: None,
            laravel_data: AppData::default(),
            ruby_project: None,
            announce_laravel: false,
            restarts: HashMap::new(),
            typescript: TypeScriptSwitch::default(),
            servers: HashMap::new(),
            processes: HashMap::new(),
            downloads: Vec::new(),
            documents: Vec::new(),
            unopened: Unopened::default(),
            cargo_checks: CargoChecks::default(),
            pulls: HashMap::new(),
            waiting: Vec::new(),
            offers: Offers::default(),
            dependencies: None,
            debugger: None,
            external_schemas: Vec::new(),
            xcode: XcodeSetup::default(),
            mappers: MapperSetup::default(),
            pauses: 0,
            generation: 0,
        }
    }

    /// プロジェクトの使うプログラムを探すディレクトリ。設定で足したものを先に探す。
    ///
    /// 設定はいつでも変わるので、覚えずに使うたびに求める。
    pub fn search_path(&self, cx: &App) -> Vec<PathBuf> {
        let mut dirs = Settings::tool_directories(cx);
        for dir in &self.base_search_path {
            if !dirs.contains(dir) {
                dirs.push(dir.clone());
            }
        }
        dirs
    }

    /// 止まっている間の変数の値を、`debugger` から出す。ファイルを見せる前に呼ぶ。
    pub fn set_debugger(&mut self, debugger: WeakEntity<Debugger>) {
        self.debugger = Some(debugger);
    }

    /// 依存を書くファイルの警告と補完を、`dependencies` から出す。ファイルを見せる前に呼ぶ。
    pub fn set_dependencies(
        &mut self,
        dependencies: Entity<DependencyVersions>,
        cx: &mut Context<Self>,
    ) {
        let changes = cx.subscribe(
            &dependencies,
            |this, dependencies, WarningsChanged(path), cx| {
                let warnings = dependencies.read(cx).warnings(path);
                for document in this.documents.iter_mut().filter(|it| it.path == *path) {
                    document.warnings.clone_from(&warnings);
                    document.show_diagnostics(cx);
                    cx.emit(DiagnosticsChanged(path.clone()));
                }
            },
        );
        self.dependencies = Some((dependencies, changes));
    }

    /// エディタで開いたファイルを、その言語のサーバーに見せる。サーバーがなければ何もしない。
    pub fn open_document(
        &mut self,
        path: PathBuf,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        // 大きいファイルでは、編集のたびに数秒と、1 GB 近いメモリを使うサーバーがある。
        if editor.read(cx).text().len() > document::LIGHT_BYTES {
            return;
        }
        let mut kinds = self.kinds_for(&path, cx);
        kinds.extend(self.embedded_kinds(&path, &editor, cx));
        self.offer_xcode_setup(&path, &editor, cx);
        if kinds.contains(&ServerKind::TypeScript) {
            self.check_mapper_setup(&path, cx);
        }
        self.show_to(&kinds, path, editor, cx);
        if kinds.contains(&ServerKind::Laravel) {
            self.retry_laravel_app(cx);
        }
    }

    /// `document` のカーソルの位置の名前を尋ねるサーバー。ほかの言語に埋め込んだ GraphQL の中では
    /// gql-taso-lsp だけ、外ではそれ以外。Vue の `<style>` の中では Vue のサーバーだけ（vtsls は
    /// CSS を扱わない）。
    fn kinds_at_cursor(&self, document: &Document, cx: &App) -> Vec<ServerKind> {
        let mut kinds: Vec<_> = document.views.iter().map(|view| view.kind).collect();
        let language = file_types::language_of(Some(&self.root), &document.path, cx);
        let state = document.editor.read(cx);
        if document.is_shown_to(ServerKind::GraphQl) && embedded_graphql::is_host(language) {
            let is_inside = embedded_graphql::touches(&state.text().to_string(), state.cursor());
            kinds.retain(|kind| (*kind == ServerKind::GraphQl) == is_inside);
        }
        if kinds.contains(&ServerKind::Vue)
            && language_at(language, &state.text().to_string(), state.cursor()) == "css"
        {
            kinds.retain(|kind| *kind == ServerKind::Vue);
        }
        kinds
    }

    /// `path` の中身によって見せるサーバーのうち、いまの中身で要るもの（GraphQL を埋め込んだ
    /// TypeScript や、クラス名を書いた JSX など）。
    fn embedded_kinds(
        &self,
        path: &Path,
        editor: &Entity<EditorState>,
        cx: &App,
    ) -> Vec<ServerKind> {
        let mut kinds = self.embeddable_kinds(path, cx);
        if !kinds.is_empty() {
            let text = editor.read(cx).text().to_string();
            kinds.retain(|kind| match kind {
                ServerKind::GraphQl => embedded_graphql::is_in(&text),
                _ => embedded_classes::is_in(&text),
            });
        }
        kinds
    }

    /// `path` の言語で、中身によって見せるサーバー。
    fn embeddable_kinds(&self, path: &Path, cx: &App) -> Vec<ServerKind> {
        let language = file_types::language_of(Some(&self.root), path, cx);
        [
            (ServerKind::GraphQl, embedded_graphql::is_host(language)),
            (ServerKind::HtmlClass, embedded_classes::is_host(language)),
        ]
        .into_iter()
        .filter(|(kind, is_host)| *is_host && Self::is_allowed(*kind, cx))
        .map(|(kind, _)| kind)
        .collect()
    }

    /// テストで使うサーバーを絞っていれば、`kind` がその中にあるか。
    #[cfg(test)]
    fn is_allowed(kind: ServerKind, cx: &App) -> bool {
        cx.try_global::<tests::OnlyServers>()
            .is_none_or(|only| only.0.contains(&kind))
    }

    #[cfg(not(test))]
    fn is_allowed(_: ServerKind, _: &App) -> bool {
        true
    }

    /// `path` を見せるサーバー。
    fn kinds_for(&mut self, path: &Path, cx: &App) -> Vec<ServerKind> {
        let language = file_types::language_of(Some(&self.root), path, cx);
        let kind = servers::language_server(language, path, &self.root)
            .filter(|kind| kind.accepts(path, &self.root))
            .map(|kind| match kind {
                ServerKind::TypeScript => servers::typescript_kind(path, &self.root),
                _ => kind,
            })
            .filter(|kind| Self::is_allowed(*kind, cx));
        let mut kinds = Vec::from_iter(kind);
        match kind {
            // 型のことは vtsls が先に答える。Vue のサーバーは、そこに尋ねながら答える。
            Some(ServerKind::Vue) => kinds.insert(0, ServerKind::VueTypeScript),
            Some(ServerKind::Php) => {
                if let Some(app) = laravel::app_dir(path, &self.root)
                    && *self.laravel_app.get_or_insert_with(|| app.clone()) == app
                {
                    kinds.push(ServerKind::Laravel);
                }
            }
            Some(ServerKind::Ruby) => {
                self.ruby_project
                    .get_or_insert_with(|| ruby::project_dir(path, &self.root));
            }
            _ => {}
        }
        if matches!(
            language,
            "html" | "css" | "vue" | "astro" | "svelte" | "blade"
        ) && Self::is_allowed(ServerKind::HtmlClass, cx)
        {
            kinds.push(ServerKind::HtmlClass);
        }
        kinds
    }

    /// `kind` のサーバーに見せるディレクトリ。
    fn root_for(&self, kind: ServerKind) -> &Path {
        let chosen = match kind {
            ServerKind::Laravel => &self.laravel_app,
            ServerKind::Ruby => &self.ruby_project,
            _ => &None,
        };
        chosen.as_ref().unwrap_or(&self.root)
    }

    /// `path` を、`kinds` のサーバーに見せる。起動していなければ起動する。
    fn show_to(
        &mut self,
        kinds: &[ServerKind],
        path: PathBuf,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        // いまは見せるサーバーがなくても、中身を書き足すと要るもの（`saved`）は覚えておく。
        if kinds.is_empty() && self.embeddable_kinds(&path, cx).is_empty() {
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
        let warnings = match &self.dependencies {
            Some((dependencies, _)) => dependencies.read(cx).warnings(&path),
            None => Vec::new(),
        };
        self.documents.push(Document {
            uri,
            path,
            editor,
            views: kinds
                .iter()
                .map(|kind| ServerView::new(*kind, synced.clone()))
                .collect(),
            warnings,
            _edits: edits,
        });
        self.request_servers(self.documents.len() - 1, kinds, cx);
    }

    /// `ix` のファイルを、`kinds` のサーバーに見せる。`views` には、先に足しておく。
    fn request_servers(&mut self, ix: usize, kinds: &[ServerKind], cx: &mut Context<Self>) {
        let mut missing = Vec::new();
        for kind in kinds {
            match self.servers.get(kind) {
                None => missing.push(*kind),
                Some(Server::Running(_)) => self.open_on_server(ix, *kind, cx),
                Some(Server::Downloading | Server::Starting) => self.connect_editor(ix, cx),
                Some(Server::Offered(_) | Server::Unavailable) => {
                    // サーバーがなくても、依存の版は出せる。
                    if self.versions_in(ix, cx).is_some() {
                        self.connect_editor(ix, cx);
                    }
                }
            }
        }
        if !missing.is_empty() {
            self.start(missing, self.documents[ix].path.clone(), cx);
        }
    }

    /// 保存したことを知らせる。GraphQL やクラス名を書き足していたら、そのサーバーにも見せる。
    pub fn saved(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        let Some(ix) = self
            .documents
            .iter()
            .position(|document| document.editor == *editor)
        else {
            return;
        };
        let document = &self.documents[ix];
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
        let mut added = self.embedded_kinds(&document.path, editor, cx);
        added.retain(|kind| !document.is_shown_to(*kind));
        if !added.is_empty() {
            let synced = editor.read(cx).text().clone();
            self.documents[ix].views.extend(
                added
                    .iter()
                    .map(|kind| ServerView::new(*kind, synced.clone())),
            );
            self.request_servers(ix, &added, cx);
        }
    }

    /// エディタで閉じたファイルを、サーバーから外す。
    pub fn close_document(&mut self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        self.xcode.forget(editor);
        let Some(ix) = self
            .documents
            .iter()
            .position(|document| document.editor == *editor)
        else {
            return;
        };
        let document = self.documents.remove(ix);
        // rust-analyzer は、閉じた後も成り立つもの（`cargo check` の診断）を送り直してくる。
        if !document.warnings.is_empty() || document.diagnostics().any(|(_, list)| !list.is_empty())
        {
            cx.emit(DiagnosticsChanged(document.path.clone()));
        }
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

    /// 開いているファイルのパスか種類が変わった。新しい種類のサーバーに見せ直す。
    pub fn rename_document(
        &mut self,
        path: PathBuf,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        self.close_document(editor, cx);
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
        self.xcode = XcodeSetup::default();
        self.mappers = MapperSetup::default();
        self.unopened.clear();
        self.servers.clear();
        self.processes.clear();
        self.readiness_changed(cx);
    }

    /// `kinds` のサーバーを探して起動する。プロジェクトや `PATH` になく、ダウンロードした
    /// ものもなければ、ダウンロードしてよいかをまとめて尋ねる。前にダウンロードしたものの版が
    /// 違うだけなら、尋ねずに入れ替える。
    fn start(&mut self, kinds: Vec<ServerKind>, file: PathBuf, cx: &mut Context<Self>) {
        for kind in &kinds {
            self.servers.insert(*kind, Server::Starting);
        }
        self.accept_definitions(&kinds, cx);
        // 止めている間は、準備中のままにする。`resume` が起動する。
        if self.pauses > 0 {
            return;
        }
        let generation = self.generation;
        let kinds: Vec<_> = kinds
            .into_iter()
            .map(|kind| (kind, self.root_for(kind).to_path_buf()))
            .collect();
        let search_path = self.search_path(cx);
        let servers_dir = self.servers_dir.clone();
        cx.spawn(async move |this, cx| {
            let (decided, located) = cx
                .background_spawn(async move {
                    // 探すより先に調べる。間に入れ替わっても、後の変更の知らせで違いに気づく。
                    let decided: Vec<_> = kinds
                        .iter()
                        .filter(|(kind, _)| typescript_switch::KINDS.contains(kind))
                        .map(|(kind, root)| (*kind, Decision::new(file.clone(), root)))
                        .collect();
                    let located = kinds
                        .into_iter()
                        .map(|(kind, root)| {
                            let located = servers::locate(
                                kind,
                                &file,
                                &root,
                                &search_path,
                                servers_dir.as_deref(),
                            );
                            (kind, located)
                        })
                        .collect::<Vec<_>>();
                    (decided, located)
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.typescript.decided.extend(decided);
                let kinds: Vec<_> = located.iter().map(|(kind, _)| *kind).collect();
                let mut downloads = Vec::new();
                let mut updates: HashMap<Package, Vec<ServerKind>> = HashMap::new();
                for (kind, located) in located {
                    match located {
                        Located::Ready(launch) => this.run(kind, launch, cx),
                        Located::Download(package) => downloads.push((kind, package)),
                        Located::Update(package) => updates.entry(package).or_default().push(kind),
                        Located::NeedsRuntime(runtime) => {
                            this.unavailable(kind, None, cx);
                            if is_reported_with(kind, &kinds) {
                                cx.emit(runtime_notice(kind.name(), runtime));
                            }
                        }
                        Located::NotInstalled => {
                            this.unavailable(kind, None, cx);
                            cx.emit(not_installed_notice(kind));
                        }
                        Located::Unavailable => this.unavailable(kind, None, cx),
                    }
                }
                for (package, kinds) in updates {
                    this.install(package, kinds, false, cx);
                }
                this.offer_downloads(downloads, cx);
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
                });
            }
        }
        if let Some(destination) = self.servers_dir.clone()
            && !items.is_empty()
        {
            cx.emit(LanguageServersEvent::OfferDownload(DownloadOffer {
                items,
                destination,
            }));
        }
    }

    /// ダウンロードしている最中のもの。変わるたびに `notify` する。
    pub fn downloads(&self) -> Vec<Download> {
        self.downloads
            .iter()
            .filter_map(|(package, progress)| {
                Some(Download {
                    name: (download::artifact(*package)?.name)(),
                    progress: *progress,
                })
            })
            .collect()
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
            .position(|(downloading, _)| *downloading == package);
        match (ix, progress) {
            (Some(ix), Some(progress)) => self.downloads[ix].1 = progress,
            (Some(ix), None) => {
                self.downloads.remove(ix);
            }
            (None, Some(progress)) => self.downloads.push((package, progress)),
            (None, None) => return,
        }
        cx.notify();
    }

    /// 尋ねた `package` をダウンロードして、それを待っているサーバーを起動する。
    pub fn download(&mut self, package: Package, cx: &mut Context<Self>) {
        let kinds: Vec<ServerKind> = self
            .servers
            .iter()
            .filter(|(_, server)| matches!(server, Server::Offered(offered) if *offered == package))
            .map(|(kind, _)| *kind)
            .collect();
        if !kinds.is_empty() {
            self.install(package, kinds, true, cx);
        }
    }

    /// `package` をダウンロードして、`kinds` のサーバーを起動する。`first` は、更新でなく
    /// 初めて入れるとき。
    fn install(
        &mut self,
        package: Package,
        kinds: Vec<ServerKind>,
        first: bool,
        cx: &mut Context<Self>,
    ) {
        let (Some(servers_dir), Some(artifact)) =
            (self.servers_dir.clone(), download::artifact(package))
        else {
            return;
        };
        for kind in &kinds {
            self.servers.insert(*kind, Server::Downloading);
        }
        self.accept_definitions(&kinds, cx);
        let search_path = self.search_path(cx);
        let root = self.root.clone();
        self.set_download_progress(package, Some(artifact.first_step()), cx);
        let (report, mut progress) = async_mpsc::unbounded();
        cx.spawn(async move |this, cx| {
            let installing = kinds.clone();
            let installed = cx.background_spawn(async move {
                let dir = download::install(artifact, &servers_dir, &search_path, &|progress| {
                    report.unbounded_send(progress).ok();
                })?;
                let runtime = servers::find_runtime(package, &search_path).map_err(|label| {
                    anyhow::anyhow!(tr_format!(
                        "{label} が見つかりません",
                        "{label} was not found",
                        "{label}을(를) 찾을 수 없습니다"
                    ))
                })?;
                let launches = installing.into_iter().map(|kind| {
                    let launch =
                        servers::installed_launch(kind, package, &dir, runtime.as_deref(), &root);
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
                        this.announce_laravel |= first && package == Package::LaravelLsp;
                        for (kind, launch) in launches {
                            this.servers.insert(kind, Server::Starting);
                            this.readiness_changed(cx);
                            if this.pauses == 0 {
                                this.run(kind, launch, cx);
                            }
                        }
                    }
                    Err(error) => {
                        for kind in &kinds {
                            let message = is_reported_with(*kind, &kinds).then(|| {
                                tr_format!(
                                    "ダウンロードできません: {error:#}",
                                    "Download failed: {error:#}",
                                    "다운로드할 수 없습니다: {error:#}"
                                )
                            });
                            this.unavailable(*kind, message, cx);
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// `launch` でサーバーを起動し、初期化してから、待っていたファイルを見せる。
    fn run(&mut self, kind: ServerKind, launch: servers::Launch, cx: &mut Context<Self>) {
        let servers::Launch {
            program,
            args,
            settings,
            initialization_options,
        } = launch;
        let settings = if kind == ServerKind::GraphQl {
            external_schemas::settings(&self.external_schemas)
        } else {
            settings
        };
        let root = self.root_for(kind).to_path_buf();
        let mut search_path = self.search_path(cx);
        let can_format = kind.can_format(&search_path);
        if kind == ServerKind::Ruby {
            search_path = ruby::search_path(&search_path, crate::app_data::home_dir().as_deref());
        }
        let (incoming, mut messages) = async_mpsc::unbounded();
        let server = match LanguageServer::spawn(
            &program,
            &args,
            settings,
            &root,
            &search_path,
            incoming,
            shutdown::of(cx),
        ) {
            Ok(server) => Rc::new(server),
            Err(error) => {
                self.unavailable(kind, Some(error.to_string()), cx);
                return;
            }
        };
        self.processes.insert(kind, StopOnDrop(Rc::clone(&server)));
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let initialized = server
                .request::<Initialize>(&initialize_params(kind, &root, initialization_options))
                .await;
            let result = match initialized {
                Ok(result) => result,
                Err(error) => {
                    Self::start_failed(&this, kind, generation, &error, messages, cx).await;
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
                if this.generation != generation {
                    return;
                }
                let mut running = running(kind, server, &result, receive);
                running.formats &= can_format;
                running.formats_ranges &= can_format && kind.formats_ranges();
                this.servers.insert(kind, Server::Running(running));
                this.report_files(kind, cx);
                this.await_loading(kind, cx);
                if kind == ServerKind::Laravel {
                    this.check_laravel_app(cx);
                }
                for ix in 0..this.documents.len() {
                    this.open_on_server(ix, kind, cx);
                }
                this.readiness_changed(cx);
                if kind == ServerKind::Laravel && std::mem::take(&mut this.announce_laravel) {
                    cx.emit(
                        Notice::info(tr!(
                            "ルート・設定・ビューなどの補完・診断・定義へ移動を使えます。",
                            "Completion, diagnostics, and go to definition now work for \
                                 routes, config, views, and more.",
                            "라우트, 설정, 뷰 등의 자동 완성, 진단, 정의로 이동을 \
                                 사용할 수 있습니다."
                        ))
                        .title(tr!(
                            "Laravel LSP を有効にしました",
                            "Laravel LSP is ready",
                            "Laravel LSP를 사용할 수 있습니다"
                        )),
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// 初期化の答えが `error` だったサーバーを外し、理由を知らせる。
    async fn start_failed(
        this: &WeakEntity<Self>,
        kind: ServerKind,
        generation: usize,
        error: &anyhow::Error,
        mut messages: async_mpsc::UnboundedReceiver<ServerMessage>,
        cx: &mut AsyncApp,
    ) {
        let mut message = error.to_string();
        if error.is::<client::Exited>() {
            // 残った子プロセスが標準エラーをつかんでいると、理由が届かない。
            this.update(cx, |this, _| {
                if this.generation == generation {
                    this.processes.remove(&kind);
                }
            })
            .ok();
            while let Some(received) = messages.next().await {
                if let ServerMessage::Exited { stderr } = received {
                    message = exit_message(&stderr);
                }
            }
        }
        this.update(cx, |this, cx| {
            if this.generation == generation {
                this.unavailable(kind, Some(message), cx);
            }
        })
        .ok();
    }

    /// 見張りを登録するサーバーに、渡された変更を順に知らせ続ける。サーバーを外すと終わる。
    fn report_files(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if !kind.registers_watchers() {
            return;
        }
        let root = self.root.clone();
        let Some(Server::Running(running)) = self.servers.get_mut(&kind) else {
            return;
        };
        let (sender, mut received) = async_mpsc::unbounded();
        running.watching = Some(sender);
        let server = Rc::downgrade(&running.server);
        cx.spawn(async move |_, cx| {
            let mut files = cx
                .background_spawn(async move { WatchedFiles::new(kind, root) })
                .await;
            while let Some(watching) = received.next().await {
                let changes;
                (files, changes) = cx
                    .background_spawn(async move {
                        let changes = apply_watching(&mut files, watching);
                        (files, changes)
                    })
                    .await;
                let Some(server) = server.upgrade() else {
                    break;
                };
                match changes {
                    Told::Changes(changes) if !changes.is_empty() => {
                        server.notify::<DidChangeWatchedFiles>(&DidChangeWatchedFilesParams {
                            changes,
                        });
                    }
                    Told::Changes(_) => {}
                    Told::All(told) => drop(told),
                }
            }
        })
        .detach();
    }

    /// `kind` のサーバーの `report_files` に渡す。
    fn pass_watching(&self, kind: ServerKind, watching: Watching) {
        if let Some(Server::Running(running)) = self.servers.get(&kind)
            && let Some(sender) = &running.watching
        {
            sender.unbounded_send(watching).ok();
        }
    }

    /// これまでに渡した変更を `kind` のサーバーに知らせ終えると、閉じる。渡していなければ `None`。
    fn changes_told(&self, kind: ServerKind) -> Option<oneshot::Receiver<()>> {
        if !kind.registers_watchers() {
            return None;
        }
        let (sender, told) = oneshot::channel();
        self.pass_watching(kind, Watching::Told(sender));
        Some(told)
    }

    /// プロジェクトのファイルが変わった。見張りを引き受けたサーバー
    /// （`ServerKind::registers_watchers`）と Laravel LSP に知らせる。ほかのサーバーは、自分で
    /// 見張るか、開いているファイルだけで足りる。TypeScript が入れ替わったら、サーバーも起動し直す。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        for path in self.unopened.forget_missing(changes) {
            cx.emit(DiagnosticsChanged(path));
        }
        self.check_typescript(changes, cx);
        self.recheck_mapper_setup(changes, cx);
        for kind in self.servers.keys() {
            if *kind != ServerKind::Php {
                self.pass_watching(*kind, Watching::Changed(changes.clone()));
            }
        }
        if changes.needs_rescan() {
            // どこが変わったか分からないので、PHP のサーバーは起動し直して集め直させる。
            // ビルドなどで続く間は待つ。
            for kind in [ServerKind::Php, ServerKind::Laravel] {
                if !matches!(self.servers.get(&kind), Some(Server::Running(_))) {
                    continue;
                }
                let settled = cx.background_executor().timer(RESTART_DELAY);
                let restart = cx.spawn(async move |this, cx| {
                    settled.await;
                    this.update(cx, |this, cx| this.restart(kind, cx)).ok();
                });
                self.restarts.insert(kind, restart);
            }
            return;
        }
        self.pass_watching(ServerKind::Php, Watching::Changed(changes.clone()));
        if self.tell_laravel(changes) {
            self.retry_laravel_app(cx);
        }
    }

    /// 関係のある変更を Laravel LSP に知らせる。知らせたら `true`。
    fn tell_laravel(&self, changes: &FileChanges) -> bool {
        let Some(Server::Running(running)) = self.servers.get(&ServerKind::Laravel) else {
            return false;
        };
        let root = self.root_for(ServerKind::Laravel);
        // Laravel LSP はパスしか見ないので、作成・削除を調べて分けることはしない。
        let changes: Vec<FileEvent> = changes
            .paths()
            .iter()
            .filter(|path| laravel::is_relevant(path, root))
            .filter_map(|path| uri::from_path(path))
            .map(|uri| FileEvent::new(uri, FileChangeType::CHANGED))
            .collect();
        if changes.is_empty() {
            return false;
        }
        running
            .server
            .notify::<DidChangeWatchedFiles>(&DidChangeWatchedFilesParams { changes });
        true
    }

    /// アプリ自身が変えたファイルを、見張り（[`Self::files_changed`]）より先に php-taso-lsp に
    /// 知らせる。見張りはまとめて遅れて届くので、待つと、続けて移したときに古い索引から参照を
    /// 探す。後で同じ知らせが重なっても、中身が同じなら何も変わらない。
    pub fn files_operated<'a>(&self, paths: impl IntoIterator<Item = &'a PathBuf>) {
        let changes = FileChanges::of(paths.into_iter().cloned());
        self.pass_watching(ServerKind::Php, Watching::Changed(changes));
    }

    fn restart(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if !matches!(self.servers.get(&kind), Some(Server::Running(_))) {
            return;
        }
        let file = self.file_shown_to(kind);
        self.relaunch(kind, file, cx);
    }

    /// `kind` のサーバーを止め、`file` に合うものを起動する。
    fn relaunch(&mut self, kind: ServerKind, file: Option<PathBuf>, cx: &mut Context<Self>) {
        self.processes.remove(&kind);
        let Some(file) = file else {
            // 見せているファイルがなければ、次に開いたときに起動する。
            self.servers.remove(&kind);
            self.disconnect(kind, cx);
            self.readiness_changed(cx);
            return;
        };
        self.disconnect(kind, cx);
        self.start(vec![kind], file, cx);
    }

    /// `kind` のサーバーに見せるファイルの 1 つ。
    fn file_shown_to(&self, kind: ServerKind) -> Option<PathBuf> {
        self.documents
            .iter()
            .find(|document| document.views.iter().any(|view| view.kind == kind))
            .map(|document| document.path.clone())
    }

    /// `kind` のサーバーの診断と補完などを、エディタから外す。ほかのサーバーの機能は残す。
    fn disconnect(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if kind == ServerKind::RustAnalyzer {
            self.cargo_checks.clear();
        }
        for path in self.unopened.forget_server(kind) {
            cx.emit(DiagnosticsChanged(path));
        }
        for ix in 0..self.documents.len() {
            let Some(view) = self.documents[ix].view_mut(kind) else {
                continue;
            };
            let had_diagnostics = !(view.published.is_empty() && view.pulled.is_empty());
            view.published.clear();
            view.pulled.clear();
            if view.provider.take().is_some() {
                self.documents[ix].show_diagnostics(cx);
            }
            if had_diagnostics {
                cx.emit(DiagnosticsChanged(self.documents[ix].path.clone()));
            }
            self.connect_editor(ix, cx);
        }
    }

    fn unavailable(&mut self, kind: ServerKind, message: Option<String>, cx: &mut Context<Self>) {
        self.servers.insert(kind, Server::Unavailable);
        self.processes.remove(&kind);
        self.disconnect(kind, cx);
        self.readiness_changed(cx);
        if let Some(message) = message {
            let name = kind.name();
            cx.emit(Notice::warning(message).title(tr_format!(
                "{name} を使えません",
                "{name} is unavailable",
                "{name}을(를) 사용할 수 없습니다"
            )));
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
        let language = file_types::language_of(Some(&self.root), &document.path, cx);
        let language_id = servers::language_id(&document.path, language).to_owned();
        let path = document.path.clone();
        let Some(view) = document.view_mut(kind) else {
            return;
        };
        view.version = 1;
        view.synced = text.clone();
        if kind == ServerKind::RustAnalyzer {
            self.cargo_checks.opened(&path, &text.to_string());
        }
        if kind == ServerKind::Clangd
            && let Some(settings) = clangd::compile_settings(&path, language)
        {
            running
                .server
                .notify::<DidChangeConfiguration>(&DidChangeConfigurationParams { settings });
        }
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
            // 埋め込んだ GraphQL やクラス名の候補に、TypeScript の関数の `()` などを足さない。
            match kind {
                ServerKind::GraphQl => "graphql",
                ServerKind::HtmlClass => "css",
                _ => language,
            },
            running.completion_support,
            kind.completes_numbers(),
        )));
        // 開く前に届いていた診断。変わらない限り、サーバーは送り直してこない。
        if let Some((encoding, diagnostics)) = self.unopened.take(&document.path, kind)
            && let Some(view) = document.view_mut(kind)
        {
            view.published = in_editor(
                &text,
                diagnostics.iter().map(|diagnostic| (**diagnostic).clone()),
                encoding,
            );
            document.show_diagnostics(cx);
            cx.emit(DiagnosticsChanged(document.path.clone()));
        }
        self.connect_editor(ix, cx);
        self.pull_diagnostics(kind, cx);
    }

    /// `ix` のファイルが依存を書くものなら、版の補完。
    fn versions_in(&self, ix: usize, cx: &mut Context<Self>) -> Option<VersionCompletions> {
        let (dependencies, _) = self.dependencies.as_ref()?;
        let path = &self.documents[ix].path;
        dependencies.update(cx, |_, cx| DependencyVersions::completions(path, cx))
    }

    /// 止まっている間の、`path` のファイルの変数の値。
    fn values_in(&self, path: &Path) -> Option<ValueHover> {
        let debugger = self.debugger.clone()?;
        Some(ValueHover::new(debugger, path.to_path_buf()))
    }

    /// `ix` のファイルのエディタの補完などの受け口を、いま見せているサーバーにつなぎ直す。
    fn connect_editor(&self, ix: usize, cx: &mut Context<Self>) {
        let document = &self.documents[ix];
        let providers: Vec<_> = document
            .views
            .iter()
            .filter_map(|view| view.provider.clone())
            .collect();
        let preparing = document.views.iter().any(|view| {
            self.servers
                .get(&view.kind)
                .is_some_and(Server::is_preparing)
        });
        let versions = self.versions_in(ix, cx);
        let values = self.values_in(&document.path);
        if providers.is_empty() && !preparing {
            let completions = versions.map(|versions| {
                Rc::new(CombinedProvider::new(Vec::new(), Some(versions), None)) as _
            });
            document.editor.update(cx, |editor, cx| {
                clear_language_features(editor);
                let lsp = editor.lsp_mut();
                lsp.completion_provider = completions;
                lsp.hover_provider = values.map(|values| Rc::new(values) as _);
                cx.notify();
            });
            if !document.warnings.is_empty() {
                document.show_diagnostics(cx);
            }
            return;
        }
        let answers = !providers.is_empty();
        let has_values = values.is_some();
        let completes = answers || versions.is_some();
        let provider = Rc::new(CombinedProvider::new(providers, versions, values));
        let actions = ActionSource {
            servers: cx.weak_entity(),
        };
        let definitions = DefinitionSource {
            servers: cx.weak_entity(),
            editor: document.editor.downgrade(),
        };
        let open_location = {
            let this = cx.entity().downgrade();
            let own_uri = document.uri.clone();
            let editor = document.editor.downgrade();
            let provider = provider.clone();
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
                            this.update(cx, |_, cx| Self::move_within(editor, target, cx))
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
                        Self::open_location(path, position, encoding, cx);
                    })
                    .is_ok()
                },
            )
        };
        document.editor.update(cx, |editor, cx| {
            let lsp = editor.lsp_mut();
            lsp.set_completion_highlighter(Rc::new(completion_items::highlight));
            // 補完とホバーの受け口は、答えるサーバーがあれば付ける。定義は準備ができるまで待ち、
            // コードアクションは準備していることを知らせるので、先に付ける。
            lsp.completion_provider = completes.then(|| provider.clone() as _);
            lsp.hover_provider = (answers || has_values).then_some(provider as _);
            lsp.definition_provider = Some(Rc::new(definitions));
            lsp.code_action_providers = vec![Rc::new(actions)];
            lsp.show_document = Some(open_location);
            cx.notify();
        });
    }

    /// `editor` のファイルの中の `target`（エディタの単位）を選んで中央に寄せ、移動する前の位置を
    /// 知らせる。
    fn move_within(editor: Entity<EditorState>, target: lsp_types::Range, cx: &mut Context<Self>) {
        let from = editor.update(cx, |state, cx| {
            let from = state.cursor_position();
            let start = state.text().position_to_offset(&target.start);
            let end = state.text().position_to_offset(&target.end);
            state.set_selected_range(start..end, cx);
            center_cursor(state, cx);
            from
        });
        cx.emit(LanguageServersEvent::MovedWithin { editor, from });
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
                        self.receive_diagnostics(kind, params, cx);
                    }
                }
                Progress::METHOD => {
                    if let Ok(params) = serde_json::from_value::<ProgressParams>(params) {
                        self.track_cargo_check(kind, &params, cx);
                        self.track_indexing(kind, params, cx);
                    }
                }
                vue::TSSERVER_REQUEST if kind == ServerKind::Vue => {
                    self.relay_to_tsserver(params, cx);
                }
                SERVER_STATUS => self.track_loading(kind, &params, cx),
                client::DIAGNOSTIC_REFRESH => self.pull_diagnostics(kind, cx),
                InlayHintRefreshRequest::METHOD | SemanticTokensRefresh::METHOD => {
                    cx.emit(LanguageServersEvent::AnswersOutdated);
                }
                ShowMessage::METHOD | client::SHOW_MESSAGE_REQUEST => {
                    show_message(kind, params, cx);
                }
                RegisterCapability::METHOD => {
                    self.pass_watching(kind, Watching::Registered(params));
                }
                UnregisterCapability::METHOD => {
                    self.pass_watching(kind, Watching::Unregistered(params));
                }
                _ => {}
            },
            ServerMessage::Exited { stderr } => {
                self.unavailable(kind, Some(exit_message(&stderr)), cx);
            }
        }
    }

    /// 起動した rust-analyzer が、読み込みを始めたと知らせてくるのを待つ。知らせてこなくても待ち
    /// 続けないよう、時間で打ち切る。
    ///
    /// php-taso-lsp は、索引ができるまで答えを待たせるので、待たなくてよい。
    fn await_loading(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
        if kind != ServerKind::RustAnalyzer {
            return;
        }
        let Some(Server::Running(running)) = self.servers.get_mut(&kind) else {
            return;
        };
        running.unreported = true;
        let waited = Rc::downgrade(&running.server);
        let grace = cx.background_executor().timer(LOADING_GRACE);
        cx.spawn(async move |this, cx| {
            grace.await;
            this.update(cx, |this, cx| {
                // 待っている間に起動し直したサーバーには触れない。
                if let Some(Server::Running(running)) = this.servers.get_mut(&kind)
                    && running.unreported
                    && waited.ptr_eq(&Rc::downgrade(&running.server))
                {
                    running.unreported = false;
                    this.readiness_changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// rust-analyzer の `cargo check` が始まったら、調べるファイルの中身を覚える。
    fn track_cargo_check(
        &mut self,
        kind: ServerKind,
        params: &ProgressParams,
        cx: &mut Context<Self>,
    ) {
        let ProgressParamsValue::WorkDone(WorkDoneProgress::Begin(_)) = &params.value else {
            return;
        };
        if kind != ServerKind::RustAnalyzer || !cargo_checks::is_progress(&params.token) {
            return;
        }
        let begun = self.cargo_checks.begin();
        let paths = begun.paths();
        // エディタの本文は、保存した後にもう編集されているかもしれないので、ディスクから読む。
        let read = cx.background_spawn(async move { cargo_checks::read(&paths) });
        cx.spawn(async move |_, _| begun.fill(read.await)).detach();
    }

    /// PHP のサーバーの索引の作成を追う。
    fn track_indexing(&mut self, kind: ServerKind, params: ProgressParams, cx: &mut Context<Self>) {
        let Some(Server::Running(running)) = self.servers.get_mut(&kind) else {
            return;
        };
        let ProgressParamsValue::WorkDone(progress) = params.value;
        match progress {
            WorkDoneProgress::Begin(begin) if kind.is_indexing_title(&begin.title) => {
                running.indexing = Some(params.token);
                self.readiness_changed(cx);
            }
            WorkDoneProgress::End(_) if running.indexing.as_ref() == Some(&params.token) => {
                running.indexing = None;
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

    /// `editor` のファイルの `offset` の名前の `goto` の候補を、いま使えるサーバーに尋ねる。
    /// 見せていないファイルなら `None`。
    fn ask_places(
        &mut self,
        editor: EntityId,
        goto: Goto,
        text: &Rope,
        offset: usize,
        cx: &App,
    ) -> Option<definitions::Asked> {
        let document = self
            .documents
            .iter()
            .find(|document| document.editor.entity_id() == editor)?;
        let mut views: Vec<_> = document.views.iter().collect();
        // 定義は、カーソルでなくマウスの位置でも尋ねるので、すべてのサーバーに任せる。
        if goto != Goto::Definition {
            let kinds = self.kinds_at_cursor(document, cx);
            views.retain(|view| kinds.contains(&view.kind));
        }
        let preparing = views.iter().any(|view| {
            self.servers
                .get(&view.kind)
                .is_some_and(Server::is_preparing)
        });
        let providers: Vec<_> = views
            .iter()
            .filter_map(|view| {
                let supports = match (goto, self.servers.get(&view.kind)) {
                    (Goto::Definition, _) => true,
                    (Goto::Implementation, Some(Server::Running(running))) => {
                        running.file_features.implementations
                    }
                    (Goto::TypeDefinition, Some(Server::Running(running))) => {
                        running.file_features.type_definitions
                    }
                    _ => false,
                };
                Some((view.provider.clone()?, supports))
            })
            .collect();
        let changed = preparing.then(|| self.wait_for_readiness());
        Some(definitions::Asked::new(
            goto, providers, text, offset, changed,
        ))
    }

    /// `kind` のサーバーが送ってきた診断を出す。開いていないファイルのものは覚えておく。
    fn receive_diagnostics(
        &mut self,
        kind: ServerKind,
        params: PublishDiagnosticsParams,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = uri::to_path(&params.uri) else {
            return;
        };
        if kind == ServerKind::RustAnalyzer {
            self.cargo_checks.received(&path);
        }
        let params = match kind {
            ServerKind::Laravel => self.laravel_data.trusted(&path, params),
            _ => params,
        };
        if !self.set_diagnostics(kind, Origin::Published, &path, &params.diagnostics, cx)
            && let Some(Server::Running(running)) = self.servers.get(&kind)
        {
            let encoding = running.encoding;
            self.set_unopened(kind, path, encoding, params.diagnostics, cx);
        }
    }

    /// `kind` のサーバーに見せている `path` の診断（位置はサーバーの単位）を出す。
    /// 見せていないファイルなら `false`。
    fn set_diagnostics(
        &mut self,
        kind: ServerKind,
        origin: Origin,
        path: &Path,
        diagnostics: &[Diagnostic],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Server::Running(running)) = self.servers.get(&kind) else {
            return false;
        };
        let mut shown = false;
        for document in self
            .documents
            .iter_mut()
            .filter(|document| document.path == path)
        {
            let text = document.editor.read(cx).text().clone();
            let Some(view) = document.view_mut(kind) else {
                continue;
            };
            shown = true;
            let diagnostics = in_editor(&text, diagnostics.iter().cloned(), running.encoding);
            let shown_before = match origin {
                Origin::Published => &mut view.published,
                Origin::Pulled => &mut view.pulled,
            };
            let changed = *shown_before != diagnostics;
            *shown_before = diagnostics;
            document.show_diagnostics(cx);
            if changed {
                cx.emit(DiagnosticsChanged(document.path.clone()));
            }
        }
        shown
    }

    /// 診断を問い合わせるサーバー（pull）に、開いているファイルの診断を尋ねる。
    /// 編集が続く間は尋ねず、止まってから尋ねる。ほかのファイルの変更で診断が変わることが
    /// あるので、そのサーバーに見せているファイルをすべて尋ね直す。
    fn pull_diagnostics(&mut self, kind: ServerKind, cx: &mut Context<Self>) {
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
                    this.update(cx, |this, cx| {
                        if let Some(path) = uri::to_path(&uri) {
                            this.set_diagnostics(kind, Origin::Pulled, &path, &items, cx);
                        }
                    })
                    .ok();
                }
            }
        });
        self.pulls.insert(kind, task);
    }
}

/// `encoding` で数えた診断の位置を、`text` を開いているエディタの単位に直す。
fn in_editor(
    text: &Rope,
    diagnostics: impl Iterator<Item = Diagnostic>,
    encoding: Encoding,
) -> Vec<Rc<Diagnostic>> {
    diagnostics
        .map(|mut diagnostic| {
            diagnostic.range = lsp_types::Range::new(
                position::to_editor(text, diagnostic.range.start, encoding),
                position::to_editor(text, diagnostic.range.end, encoding),
            );
            Rc::new(diagnostic)
        })
        .collect()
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
        completion_support: CompletionSupport::declared(capabilities),
        indexing: None,
        loading: false,
        unreported: false,
        will_rename: capabilities
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.file_operations.as_ref())
            .is_some_and(|operations| operations.will_rename.is_some()),
        prepares_rename: matches!(
            &capabilities.rename_provider,
            Some(OneOf::Right(options)) if options.prepare_provider == Some(true)
        ),
        formats: capabilities
            .document_formatting_provider
            .as_ref()
            .is_some_and(|provider| !matches!(provider, OneOf::Left(false))),
        formats_ranges: capabilities
            .document_range_formatting_provider
            .as_ref()
            .is_some_and(|provider| !matches!(provider, OneOf::Left(false))),
        finds_symbols: kind.finds_symbols()
            && capabilities
                .workspace_symbol_provider
                .as_ref()
                .is_some_and(|provider| !matches!(provider, OneOf::Left(false))),
        finds_references: capabilities
            .references_provider
            .as_ref()
            .is_some_and(|provider| !matches!(provider, OneOf::Left(false))),
        file_features: FileFeatures::declared(capabilities),
        actions: ActionSupport::declared(capabilities),
        watching: None,
        _messages: receive,
    }
}

/// `report_files` が、渡されたことを済ませて次にすること。
enum Told {
    Changes(Vec<FileEvent>),
    /// 先に渡されたものは、すべて知らせた。
    All(oneshot::Sender<()>),
}

/// `watching` を `files` に反映する。ディスクを読むので、バックグラウンドで呼ぶ。
fn apply_watching(files: &mut WatchedFiles, watching: Watching) -> Told {
    match watching {
        Watching::Changed(changes) => return Told::Changes(files.update(&changes)),
        Watching::Registered(params) => {
            if let Ok(params) = serde_json::from_value(params) {
                files.register(params);
            }
        }
        Watching::Unregistered(params) => {
            if let Ok(params) = serde_json::from_value(params) {
                files.unregister(params);
            }
        }
        Watching::Told(told) => return Told::All(told),
    }
    Told::Changes(Vec::new())
}

/// サーバーが利用者に見せるよう求めた文を知らせる。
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

/// `stderr` を残してサーバーが終わったという知らせの文。
fn exit_message(stderr: &str) -> String {
    match stderr.lines().rev().find(|line| !line.trim().is_empty()) {
        Some(line) => tr_format!(
            "言語サーバーが終了しました：{line}",
            "The language server exited: {line}",
            "언어 서버가 종료되었습니다: {line}"
        ),
        None => client::Exited.to_string(),
    }
}

/// 一緒に使えなくなった `kinds` のうち、`kind` を知らせるか。Vue の vtsls は Vue のサーバーと同じ
/// パッケージなので、重ねて知らせない。
fn is_reported_with(kind: ServerKind, kinds: &[ServerKind]) -> bool {
    kind != ServerKind::VueTypeScript || !kinds.contains(&ServerKind::Vue)
}

/// 利用者が入れる `kind` のサーバーが見つからないという知らせ。
fn not_installed_notice(kind: ServerKind) -> Notice {
    match kind {
        ServerKind::Clangd => clangd::missing_notice(),
        ServerKind::SourceKit => swift::missing_notice(),
        ServerKind::Dart => dart::missing_notice(),
        ServerKind::Ruby => ruby::missing_notice(),
        _ => {
            let name = kind.name();
            Notice::warning(tr!(
                "Go の診断や補完などを使うには、gopls を入れてください\
                 （go install golang.org/x/tools/gopls@latest）。ほかの場所に入れてあれば、\
                 「設定…」の「ツールの場所」に足せます",
                "Install gopls to get problems, completion, and more for Go \
                 (go install golang.org/x/tools/gopls@latest). If it is installed elsewhere, add its \
                 directory under “Tool locations” in Settings.",
                "Go의 문제 진단과 자동 완성 등을 사용하려면 gopls를 설치하세요\
                 (go install golang.org/x/tools/gopls@latest). 다른 위치에 설치했다면 설정의 \
                 ‘도구 위치’에서 추가할 수 있습니다."
            ))
            .title(tr_format!(
                "{name} が見つかりません",
                "{name} was not found",
                "{name}을(를) 찾을 수 없습니다"
            ))
        }
    }
}

/// 動かすのに要るもの（`runtime`）が見つからず、`kind` のサーバーを使えないという知らせ。
/// `name` を使うのに要る `runtime` が見つからないことの知らせ。
fn runtime_notice(name: &str, runtime: &str) -> Notice {
    Notice::warning(tr_format!(
        "{runtime} が見つかりません（PATH を探しました）。{name} を使うには {runtime} を入れてください。\
         ほかの場所に入れてあれば、「設定…」の「ツールの場所」に足せます",
        "{runtime} was not found in PATH. Install {runtime} to use {name}. \
         If it is installed elsewhere, add its directory under “Tool locations” in Settings.",
        "PATH에서 {runtime}을(를) 찾을 수 없습니다. {name}을(를) 사용하려면 \
         {runtime}을(를) 설치하세요. 다른 위치에 설치했다면 설정의 ‘도구 위치’에서 추가할 수 있습니다."
    ))
    .title(tr_format!(
        "{name} を使えません",
        "{name} is unavailable",
        "{name}을(를) 사용할 수 없습니다"
    ))
}

fn clear_language_features(editor: &mut EditorState) {
    let lsp = editor.lsp_mut();
    lsp.completion_provider = None;
    lsp.hover_provider = None;
    lsp.definition_provider = None;
    lsp.code_action_providers.clear();
    lsp.show_document = None;
    if let Some(set) = editor.diagnostics_mut() {
        set.clear();
    }
}

/// `initialize`。`lsp-types` の型にない項目も渡すので、パラメータは JSON で持つ。
enum Initialize {}

impl Request for Initialize {
    type Params = Value;
    type Result = InitializeResult;
    const METHOD: &'static str = "initialize";
}

fn initialize_params(kind: ServerKind, root: &Path, initialization_options: Value) -> Value {
    let mut params = json!(typed_initialize_params(kind, root, initialization_options));
    // 索引が変わったら、診断を尋ね直すよう頼んでもらう。`lsp-types` 0.97 は、この項目の名前を
    // 仕様の `diagnostics` でなく `diagnostic` としている。
    if kind.refreshes_diagnostics() {
        params["capabilities"]["workspace"]["diagnostics"] = json!({"refreshSupport": true});
    }
    params
}

fn workspace_capabilities(kind: ServerKind) -> lsp_types::WorkspaceClientCapabilities {
    lsp_types::WorkspaceClientCapabilities {
        // 書かずに `workspace_folders` を渡すと、terraform-ls が利用者への警告を出す。
        workspace_folders: (kind == ServerKind::Terraform).then_some(true),
        configuration: Some(true),
        apply_edit: Some(true),
        execute_command: Some(DynamicRegistrationClientCapabilities::default()),
        workspace_edit: Some(WorkspaceEditClientCapabilities {
            document_changes: Some(true),
            resource_operations: Some(vec![ResourceOperationKind::Rename]),
            ..Default::default()
        }),
        file_operations: Some(WorkspaceFileOperationsClientCapabilities {
            will_rename: Some(true),
            ..Default::default()
        }),
        semantic_tokens: Some(SemanticTokensWorkspaceClientCapabilities {
            refresh_support: Some(true),
        }),
        inlay_hint: Some(InlayHintWorkspaceClientCapabilities {
            refresh_support: Some(true),
        }),
        // 引き受けると、rust-analyzer は自分で見張らない（`watched_files`）。
        did_change_watched_files: kind.registers_watchers().then_some(
            DidChangeWatchedFilesClientCapabilities {
                dynamic_registration: Some(true),
                relative_pattern_support: Some(true),
            },
        ),
        ..Default::default()
    }
}

#[allow(deprecated)]
fn typed_initialize_params(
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
        // 診断などの文の言語。起動した後に伝える方法は、LSP にない。
        locale: Some(localization::current().code().into()),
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
            workspace: Some(workspace_capabilities(kind)),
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
                    completion_item: Some(CompletionItemCapability {
                        // 入力する場所（`$1` など）を巡れないので、平文に直す（`snippet`）。
                        snippet_support: Some(kind.wants_snippets()),
                        // `use` や `import` の追加は、選ばれそうな候補だけ後から尋ねる。`detail` を
                        // 足すと、php-taso-lsp が一覧の説明を省く。
                        resolve_support: Some(CompletionItemCapabilityResolveSupport {
                            properties: vec!["additionalTextEdits".into()],
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                signature_help: Some(SignatureHelpClientCapabilities::default()),
                hover: Some(HoverClientCapabilities {
                    content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
                    ..Default::default()
                }),
                definition: Some(GotoCapability {
                    link_support: Some(true),
                    ..Default::default()
                }),
                implementation: Some(GotoCapability {
                    link_support: Some(true),
                    ..Default::default()
                }),
                type_definition: Some(GotoCapability {
                    link_support: Some(true),
                    ..Default::default()
                }),
                document_highlight: Some(DynamicRegistrationClientCapabilities::default()),
                inlay_hint: Some(InlayHintClientCapabilities::default()),
                semantic_tokens: Some(semantic_tokens::client_capabilities()),
                call_hierarchy: Some(DynamicRegistrationClientCapabilities::default()),
                document_symbol: Some(document_symbols::client_capabilities()),
                publish_diagnostics: Some(PublishDiagnosticsClientCapabilities {
                    // コードアクションを尋ねるときに、そのまま返す。
                    data_support: Some(true),
                    ..Default::default()
                }),
                code_action: Some(code_actions::client_capabilities()),
                rename: Some(RenameClientCapabilities {
                    prepare_support: Some(true),
                    ..Default::default()
                }),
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

    use super::{LanguageServers, ServerKind};
    use crate::document::LIGHT_BYTES;
    use crate::editor_tabs::EditorTabs;
    use crate::message_transport;

    /// アプリ全体を通すテストで使う言語サーバー。ほかの言語のファイルでは、ダウンロードを尋ねず、
    /// 利用者の `PATH` のサーバーも起動しない。
    pub(crate) struct OnlyServers(pub &'static [ServerKind]);

    impl gpui_kit::Global for OnlyServers {}

    const FAKE_ENV: &str = "TASO_FAKE_LSP";
    const LOG_ENV: &str = "TASO_FAKE_LSP_LOG";
    const CONFIG_ENV: &str = "TASO_FAKE_LSP_CONFIG";

    /// 偽のサーバーがログに残すメソッド。
    const RECORDED: [&str; 38] = [
        "initialize",
        "textDocument/didOpen",
        "textDocument/didChange",
        "textDocument/didSave",
        "textDocument/didClose",
        "textDocument/completion",
        "completionItem/resolve",
        "textDocument/signatureHelp",
        "textDocument/hover",
        "textDocument/definition",
        "textDocument/implementation",
        "textDocument/typeDefinition",
        "textDocument/diagnostic",
        "textDocument/documentHighlight",
        "textDocument/inlayHint",
        "textDocument/prepareCallHierarchy",
        "callHierarchy/incomingCalls",
        "callHierarchy/outgoingCalls",
        "textDocument/semanticTokens/full",
        "textDocument/semanticTokens/range",
        "textDocument/documentSymbol",
        "textDocument/references",
        "textDocument/prepareRename",
        "textDocument/rename",
        "textDocument/formatting",
        "textDocument/rangeFormatting",
        "textDocument/codeAction",
        "codeAction/resolve",
        "workspace/willRenameFiles",
        "workspace/executeCommand",
        "workspace/didChangeWatchedFiles",
        "workspace/didChangeConfiguration",
        "workspace/symbol",
        "laravel/data",
        "tsserver/response",
        "$/cancelRequest",
        "shutdown",
        "exit",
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
            "shutdown" => Value::Null,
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
            // 起動し直すときは、止まる途中のサーバーも同じログに書く。分けて書くと行が混ざる。
            file.write_all(format!("{message}\n").as_bytes()).unwrap();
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
    ///   n 番目の一覧を順に送る。`publishDiagnostics` に `uri` がなければ、受けたメッセージの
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
        while let Ok(Some(body)) = message_transport::read_message(&mut stdin) {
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
            if method == Some("exit") {
                std::process::exit(0);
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
                message_transport::write_message(&mut stdout, notification.to_string().as_bytes())
                    .unwrap();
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
                    if notification["method"] == "textDocument/publishDiagnostics"
                        && notification["params"]["uri"].is_null()
                    {
                        notification["params"]["uri"] =
                            message["params"]["textDocument"]["uri"].clone();
                    }
                    message_transport::write_message(
                        &mut stdout,
                        notification.to_string().as_bytes(),
                    )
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
                message_transport::write_message(&mut stdout, reply.to_string().as_bytes())
                    .unwrap();
            }
        }
    }

    /// 置いておくと、`log` のサーバーの起動を止めるファイル。
    pub(crate) fn hold(log: &Path) -> PathBuf {
        log.with_extension("hold")
    }

    /// インストール先に偽の php-taso-lsp を置いたもの。このモジュールの外（E2E）で使う。
    pub(crate) struct FakePhpServer(super::multi_server_tests::Fixture);

    impl FakePhpServer {
        /// ふるまいは `config`（[`fake_language_server`]）で変える。
        pub(crate) fn new(config: &Value) -> Self {
            let fixture = super::multi_server_tests::Fixture::empty();
            fixture.install_php_server(config);
            Self(fixture)
        }

        pub(crate) fn log(&self) -> &Path {
            &self.0.php_log
        }

        /// 利用者の `PATH` やダウンロードしたサーバーの代わりに、これを使わせる。サーバーを
        /// 起動する前に呼ぶ。
        pub(crate) fn serve(&self, servers: &mut LanguageServers) {
            servers.base_search_path = vec![self.0.bin.clone()];
            servers.servers_dir = Some(self.0.servers_dir.clone());
        }
    }

    /// インストール先に偽の gql-taso-lsp を置いたもの。このモジュールの外（E2E）で使う。
    pub(crate) struct FakeGraphQlServer {
        fixture: super::multi_server_tests::Fixture,
        log: PathBuf,
    }

    impl FakeGraphQlServer {
        /// ふるまいは `config`（[`fake_language_server`]）で変える。
        pub(crate) fn new(config: &Value) -> Self {
            let fixture = super::multi_server_tests::Fixture::empty();
            let log = fixture.root.join("gql-taso-lsp.log");
            let program =
                fixture.installed_file(super::Package::GqlTasoLsp, "gql-taso-lsp", "gql-taso-lsp");
            super::multi_server_tests::script(&program, &log, config);
            Self { fixture, log }
        }

        pub(crate) fn log(&self) -> &Path {
            &self.log
        }

        /// [`FakePhpServer::serve`] と同じ。
        pub(crate) fn serve(&self, servers: &mut LanguageServers) {
            servers.base_search_path = vec![self.fixture.bin.clone()];
            servers.servers_dir = Some(self.fixture.servers_dir.clone());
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
    async fn a_large_file_is_not_shown_to_the_server(cx: &mut TestAppContext) {
        let project = project("7.1.2");
        let handle = open_window(cx).await;
        let line = "let a = 1;\n";
        let large = new_editor(cx, handle, &line.repeat(LIGHT_BYTES / line.len() + 1));
        let small = new_editor(cx, handle, line);
        let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(project.root.clone(), None)));

        cx.update(|cx| {
            servers.update(cx, |servers, cx| {
                servers.open_document(project.root.join("large.ts"), large.clone(), cx);
                servers.open_document(project.file.clone(), small.clone(), cx);
            });
        });
        wait_until(cx, |cx| diagnostic_count(cx, &small) > 0);

        let opened = logged(&project.log, "textDocument/didOpen");
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0]["params"]["textDocument"]["text"], line);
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

        cx.update(|cx| servers.update(cx, |servers, cx| servers.close_document(&editor, cx)));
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

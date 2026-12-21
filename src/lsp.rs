//! 言語サーバー（LSP）。
//!
//! プロジェクトを信頼したときだけ使う。サーバーは言語ごとに、その言語のファイルを
//! 初めて開いたときに起動し、プロジェクトのウィンドウを閉じると止める。

mod client;
mod position;
mod providers;
mod servers;
mod transport;
mod uri;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc as async_mpsc;
use gpui_kit::component::input::{EditorState, InputEditsEvent, Rope};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, SharedString, Subscription, Task, Window,
};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument,
    Initialized, PublishDiagnostics,
};
use lsp_types::request::{DocumentDiagnosticRequest, Initialize};
use lsp_types::{
    ClientCapabilities, ClientInfo, CompletionClientCapabilities, CompletionItemCapability,
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, DocumentDiagnosticParams, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, GeneralClientCapabilities, GotoCapability,
    HoverClientCapabilities, InitializeParams, InitializeResult, MarkupKind, PartialResultParams,
    Position, PositionEncodingKind, PublishDiagnosticsClientCapabilities, PublishDiagnosticsParams,
    TextDocumentClientCapabilities, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentSyncCapability, TextDocumentSyncClientCapabilities,
    TextDocumentSyncKind, Uri, VersionedTextDocumentIdentifier, WorkDoneProgressParams,
    WorkspaceFolder,
};

use crate::document;
use client::{LanguageServer, ServerMessage};
pub use position::{Encoding, to_editor as to_editor_position};
use providers::DocumentProvider;
use servers::ServerKind;

/// 言語サーバーからウィンドウに頼むこと。
pub enum LanguageServersEvent {
    /// ほかのファイルの位置を開く（定義へ移動）。位置はサーバーの単位で数えている。
    OpenLocation {
        path: PathBuf,
        position: Position,
        encoding: Encoding,
    },
    /// 利用者に知らせる。
    Notice {
        title: SharedString,
        message: SharedString,
    },
}

/// 1 つのプロジェクトの言語サーバーと、それに見せているファイル。
pub struct LanguageServers {
    root: PathBuf,
    search_path: Vec<PathBuf>,
    servers: HashMap<ServerKind, Server>,
    documents: Vec<Document>,
    /// 診断の問い合わせ。次の問い合わせを決めたら、前のものは捨てる。
    pulls: HashMap<ServerKind, Task<()>>,
}

/// 編集が止まってから、診断を問い合わせるまでの時間。
const PULL_DELAY: Duration = Duration::from_millis(300);

enum Server {
    Starting,
    Running(Running),
    /// 見つからない・起動できない・終了した。プロジェクトを開き直すまで起動し直さない。
    Unavailable,
}

struct Running {
    server: Rc<LanguageServer>,
    encoding: Encoding,
    full_sync: bool,
    /// 診断を、サーバーが送ってくるのではなく、こちらから問い合わせる（`textDocument/diagnostic`）。
    pull_diagnostics: bool,
    trigger_characters: Vec<String>,
    _messages: Task<()>,
}

struct Document {
    uri: Uri,
    path: PathBuf,
    kind: ServerKind,
    editor: Entity<EditorState>,
    version: i32,
    /// サーバーに送ったテキスト。次の編集の範囲は、これの上で数える。
    synced: Rope,
    /// `didOpen` を送ったか。サーバーの起動を待っている間は送っていない。
    opened: bool,
    _edits: Subscription,
}

impl EventEmitter<LanguageServersEvent> for LanguageServers {}

impl LanguageServers {
    pub fn new(root: PathBuf) -> Self {
        let search_path = servers::search_path(
            std::env::var_os("PATH").as_deref(),
            crate::app_data::home_dir().as_deref(),
        );
        Self {
            root,
            search_path,
            servers: HashMap::new(),
            documents: Vec::new(),
            pulls: HashMap::new(),
        }
    }

    /// エディタで開いたファイルを、その言語のサーバーに見せる。サーバーがなければ何もしない。
    pub fn open_document(
        &mut self,
        path: PathBuf,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = ServerKind::for_language(document::language_for(&path)) else {
            return;
        };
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
            path: path.clone(),
            kind,
            editor,
            version: 0,
            synced,
            opened: false,
            _edits: edits,
        });
        let ix = self.documents.len() - 1;
        match self.servers.get(&kind) {
            None => self.start(kind, path, cx),
            Some(Server::Running(_)) => self.open_on_server(ix, cx),
            Some(Server::Starting | Server::Unavailable) => {}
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
        if let Some(Server::Running(running)) = self.servers.get(&document.kind)
            && document.opened
        {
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
        if let Some(Server::Running(running)) = self.servers.get(&document.kind)
            && document.opened
        {
            running
                .server
                .notify::<DidCloseTextDocument>(&DidCloseTextDocumentParams {
                    text_document: TextDocumentIdentifier { uri: document.uri },
                });
        }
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
    }

    fn start(&mut self, kind: ServerKind, file: PathBuf, cx: &mut Context<Self>) {
        self.servers.insert(kind, Server::Starting);
        let root = self.root.clone();
        let search_path = self.search_path.clone();
        cx.spawn(async move |this, cx| {
            let launch = cx
                .background_spawn({
                    let root = root.clone();
                    async move { servers::locate(kind, &file, &root, &search_path) }
                })
                .await;
            let Some(launch) = launch else {
                this.update(cx, |this, cx| this.unavailable(kind, None, cx))
                    .ok();
                return;
            };
            let (incoming, mut messages) = async_mpsc::unbounded();
            let server = match LanguageServer::spawn(&launch.program, &launch.args, &root, incoming)
            {
                Ok(server) => Rc::new(server),
                Err(error) => {
                    this.update(cx, |this, cx| {
                        this.unavailable(kind, Some(error.to_string()), cx);
                    })
                    .ok();
                    return;
                }
            };
            let initialized = server
                .request::<Initialize>(&initialize_params(&root))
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
                this.servers
                    .insert(kind, Server::Running(running(server, &result, receive)));
                for ix in 0..this.documents.len() {
                    if this.documents[ix].kind == kind {
                        this.open_on_server(ix, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn unavailable(&mut self, kind: ServerKind, error: Option<String>, cx: &mut Context<Self>) {
        self.servers.insert(kind, Server::Unavailable);
        for document in self
            .documents
            .iter()
            .filter(|document| document.kind == kind)
        {
            document.editor.update(cx, |editor, cx| {
                clear_language_features(editor);
                cx.notify();
            });
        }
        let message = match (kind, error) {
            (_, Some(error)) => error,
            // TypeScript 7 のないプロジェクトでは、何も知らせない。
            (ServerKind::TypeScript, None) => return,
            (ServerKind::RustAnalyzer, None) => {
                "rust-analyzer が見つかりません（PATH・~/.cargo/bin を探しました）".to_owned()
            }
        };
        cx.emit(LanguageServersEvent::Notice {
            title: format!("{} を使えません", kind.name()).into(),
            message: message.into(),
        });
    }

    /// `ix` のファイルを開いたことをサーバーに知らせ、エディタに補完などの受け口を付ける。
    fn open_on_server(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Server::Running(running)) = self.servers.get(&self.documents[ix].kind) else {
            return;
        };
        let document = &mut self.documents[ix];
        let text = document.editor.read(cx).text().clone();
        document.version = 1;
        document.synced = text.clone();
        document.opened = true;
        running
            .server
            .notify::<DidOpenTextDocument>(&DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: document.uri.clone(),
                    language_id: servers::language_id(&document.path).to_owned(),
                    version: document.version,
                    text: text.to_string(),
                },
            });
        let provider = Rc::new(DocumentProvider {
            server: running.server.clone(),
            uri: document.uri.clone(),
            encoding: running.encoding,
            trigger_characters: running.trigger_characters.clone(),
        });
        let open_location = {
            let this = cx.entity().downgrade();
            let own_uri = document.uri.clone();
            let encoding = running.encoding;
            Rc::new(
                move |params: &lsp_types::ShowDocumentParams, _: &mut Window, cx: &mut App| {
                    if params.uri == own_uri {
                        return false;
                    }
                    let Some(path) = uri::to_path(&params.uri) else {
                        return false;
                    };
                    let position = params.selection.map_or_default(|range| range.start);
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
            lsp.completion_provider = Some(provider.clone());
            lsp.hover_provider = Some(provider.clone());
            lsp.definition_provider = Some(provider);
            lsp.show_document = Some(open_location);
            cx.notify();
        });
        let kind = self.documents[ix].kind;
        self.pull_diagnostics(kind, cx);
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
        if !document.opened {
            document.synced = latest.clone();
            return;
        }
        let Some(Server::Running(running)) = self.servers.get(&document.kind) else {
            return;
        };
        let mut changes = Vec::new();
        let in_sync = event
            .edits()
            .iter()
            .all(|(edit, _)| edit.old_end_byte <= document.synced.len());
        if running.full_sync || !in_sync {
            changes.push(TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: editor.read(cx).text().to_string(),
            });
        } else {
            for (edit, after) in event.edits() {
                let start = position::to_lsp(&document.synced, edit.start_byte, running.encoding);
                let end = position::to_lsp(&document.synced, edit.old_end_byte, running.encoding);
                changes.push(TextDocumentContentChangeEvent {
                    range: Some(lsp_types::Range::new(start, end)),
                    range_length: None,
                    text: after.slice(edit.start_byte..edit.new_end_byte).to_string(),
                });
                document.synced = after.clone();
            }
        }
        document.synced = editor.read(cx).text().clone();
        document.version += 1;
        running
            .server
            .notify::<DidChangeTextDocument>(&DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: document.uri.clone(),
                    version: document.version,
                },
                content_changes: changes,
            });
        let kind = document.kind;
        self.pull_diagnostics(kind, cx);
    }

    fn handle_message(&mut self, kind: ServerKind, message: ServerMessage, cx: &mut Context<Self>) {
        match message {
            ServerMessage::Notification { method, params } => {
                if method == <PublishDiagnostics as lsp_types::notification::Notification>::METHOD
                    && let Ok(params) = serde_json::from_value::<PublishDiagnosticsParams>(params)
                {
                    self.publish_diagnostics(kind, &params, cx);
                } else if method == client::DIAGNOSTIC_REFRESH {
                    self.pull_diagnostics(kind, cx);
                }
            }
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

    fn publish_diagnostics(
        &mut self,
        kind: ServerKind,
        params: &PublishDiagnosticsParams,
        cx: &mut Context<Self>,
    ) {
        let Some(Server::Running(running)) = self.servers.get(&kind) else {
            return;
        };
        let encoding = running.encoding;
        for document in self
            .documents
            .iter()
            .filter(|document| document.uri == params.uri)
        {
            show_diagnostics(&document.editor, &params.diagnostics, encoding, cx);
        }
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
        let encoding = running.encoding;
        let delay = cx.background_executor().timer(PULL_DELAY);
        let task = cx.spawn(async move |this, cx| {
            delay.await;
            let Ok(documents) = this.update(cx, |this, _| {
                this.documents
                    .iter()
                    .filter(|document| document.kind == kind && document.opened)
                    .map(|document| (document.uri.clone(), document.editor.clone()))
                    .collect::<Vec<_>>()
            }) else {
                return;
            };
            for (uri, editor) in documents {
                let report = server
                    .request::<DocumentDiagnosticRequest>(&DocumentDiagnosticParams {
                        text_document: TextDocumentIdentifier { uri },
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
                    cx.update(|cx| {
                        show_diagnostics(
                            &editor,
                            &report.full_document_diagnostic_report.items,
                            encoding,
                            cx,
                        );
                    });
                }
            }
        });
        self.pulls.insert(kind, task);
    }
}

fn running(server: Rc<LanguageServer>, result: &InitializeResult, receive: Task<()>) -> Running {
    let capabilities = &result.capabilities;
    let change = match &capabilities.text_document_sync {
        Some(TextDocumentSyncCapability::Kind(kind)) => Some(*kind),
        Some(TextDocumentSyncCapability::Options(options)) => options.change,
        None => None,
    };
    let full_sync = change == Some(TextDocumentSyncKind::FULL);
    Running {
        server,
        encoding: Encoding::from_server(capabilities.position_encoding.as_ref()),
        full_sync,
        pull_diagnostics: capabilities.diagnostic_provider.is_some(),
        trigger_characters: capabilities
            .completion_provider
            .as_ref()
            .and_then(|completion| completion.trigger_characters.clone())
            .unwrap_or_default(),
        _messages: receive,
    }
}

/// `diagnostics`（位置はサーバーの単位）をエディタに出す。
fn show_diagnostics(
    editor: &Entity<EditorState>,
    diagnostics: &[lsp_types::Diagnostic],
    encoding: Encoding,
    cx: &mut App,
) {
    editor.update(cx, |editor, cx| {
        let text = editor.text().clone();
        let diagnostics: Vec<lsp_types::Diagnostic> = diagnostics
            .iter()
            .cloned()
            .map(|mut diagnostic| {
                diagnostic.range = lsp_types::Range::new(
                    position::to_editor(&text, diagnostic.range.start, encoding),
                    position::to_editor(&text, diagnostic.range.end, encoding),
                );
                diagnostic
            })
            .collect();
        if let Some(set) = editor.diagnostics_mut() {
            set.reset(&text);
            set.extend(diagnostics);
        }
        cx.notify();
    });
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
fn initialize_params(root: &Path) -> InitializeParams {
    let root_uri = uri::from_path(root);
    let name = root
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    InitializeParams {
        process_id: Some(std::process::id()),
        root_uri: root_uri.clone(),
        workspace_folders: root_uri.map(|uri| vec![WorkspaceFolder { uri, name }]),
        client_info: Some(ClientInfo {
            name: "kanata-ide".into(),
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
            ..Default::default()
        },
        ..Default::default()
    }
}

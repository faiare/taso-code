//! 開いているファイルについての要求を、それを見せているすべてのサーバーに尋ねる。
//!
//! 要求を足すときは、サーバーが答えられるかを [`FileFeatures`] に足し、[`ask_file`] で尋ねて、
//! 答えをその要求のモジュール（`document_symbols` など）でまとめる。

use anyhow::{Context as _, Result};
use futures::future::join_all;
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::{AsyncApp, Entity, WeakEntity};
use lsp_types::request::Request;
use lsp_types::{
    CallHierarchyServerCapability, ImplementationProviderCapability, OneOf, ServerCapabilities,
    TextDocumentIdentifier, TypeDefinitionProviderCapability,
};

use super::client::ContentModified;
use super::position::Encoding;
use super::refactoring::ask;
use super::{Document, LanguageServers, Running, Server, ServerKind, semantic_tokens};
use crate::localization::tr;

/// 開いているファイルについて、サーバーに尋ねられること。
#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "サーバーが 1 つずつ宣言し、組み合わせに制約がない"
)]
pub(super) struct FileFeatures {
    /// シンボルの一覧（`textDocument/documentSymbol`）。
    pub(super) symbols: bool,
    /// 実装へ移動（`textDocument/implementation`）。
    pub(super) implementations: bool,
    /// 型定義へ移動（`textDocument/typeDefinition`）。
    pub(super) type_definitions: bool,
    /// カーソルの位置と同じシンボル（`textDocument/documentHighlight`）。
    pub(super) occurrences: bool,
    /// インレイヒント（`textDocument/inlayHint`）。
    pub(super) inlay_hints: bool,
    /// 呼び出し階層（`textDocument/prepareCallHierarchy`）。
    pub(super) call_hierarchy: bool,
    /// 名前の種類（`textDocument/semanticTokens`）。答えられなければ `None`。
    pub(super) semantic_tokens: Option<semantic_tokens::Declared>,
}

impl FileFeatures {
    pub(super) fn declared(capabilities: &ServerCapabilities) -> Self {
        Self {
            symbols: capabilities
                .document_symbol_provider
                .as_ref()
                .is_some_and(|provider| !matches!(provider, OneOf::Left(false))),
            implementations: !matches!(
                capabilities.implementation_provider,
                None | Some(ImplementationProviderCapability::Simple(false))
            ),
            occurrences: capabilities
                .document_highlight_provider
                .as_ref()
                .is_some_and(|provider| !matches!(provider, OneOf::Left(false))),
            inlay_hints: capabilities
                .inlay_hint_provider
                .as_ref()
                .is_some_and(|provider| !matches!(provider, OneOf::Left(false))),
            semantic_tokens: semantic_tokens::Declared::from_server(
                capabilities.semantic_tokens_provider.as_ref(),
            ),
            call_hierarchy: !matches!(
                capabilities.call_hierarchy_provider,
                None | Some(CallHierarchyServerCapability::Simple(false))
            ),
            type_definitions: !matches!(
                capabilities.type_definition_provider,
                None | Some(TypeDefinitionProviderCapability::Simple(false))
            ),
        }
    }
}

/// 1 つのサーバーの答え。
pub(super) struct Answer<T> {
    /// 尋ねたときの本文。答えの位置は、これの上で数える。
    pub(super) text: Rope,
    pub(super) encoding: Encoding,
    pub(super) kind: ServerKind,
    /// 答えたサーバーの宣言。
    pub(super) features: FileFeatures,
    pub(super) result: T,
}

/// 尋ねるサーバーの選び方。
#[derive(Clone, Copy)]
pub(super) struct Asking {
    /// この要求に答えられるか。答えられないサーバーには尋ねない。
    pub(super) supports: fn(&FileFeatures) -> bool,
    /// もう尋ねてよいか。プロジェクトの中身が要るなら [`Running::is_ready`]。
    pub(super) is_ready: fn(&Running) -> bool,
}

/// `editor` のファイルについて、見せているサーバーに尋ねる。答えは、サーバーの順に並べる。
///
/// 準備中のサーバーは待つ。ただし、すぐに答えられるサーバーがあれば、そちらだけに尋ねる。
/// 1 つでも答えれば、ほかのサーバーの失敗は問わない。対応するサーバーがなければ空を返す。
pub(super) async fn ask_file<R: Request>(
    servers: &WeakEntity<LanguageServers>,
    editor: &Entity<EditorState>,
    asking: Asking,
    params: impl Fn(TextDocumentIdentifier, &Rope, Encoding) -> R::Params,
    cx: &AsyncApp,
) -> Result<Vec<Answer<R::Result>>> {
    let kinds = servers.update(&mut cx.clone(), |servers, _| {
        servers.kinds_to_ask(editor, asking)
    })??;
    let answers = join_all(
        kinds
            .into_iter()
            .map(|kind| ask_server::<R>(servers, kind, editor, asking, &params, cx.clone())),
    )
    .await;
    let mut found = Vec::new();
    let mut failure = None;
    for answer in answers {
        match answer {
            Ok(answer) => found.extend(answer),
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    match failure {
        Some(error) if found.is_empty() => Err(error),
        _ => Ok(found),
    }
}

/// `kind` のサーバーに尋ねる。対応していなければ `None`。
async fn ask_server<R: Request>(
    servers: &WeakEntity<LanguageServers>,
    kind: ServerKind,
    editor: &Entity<EditorState>,
    asking: Asking,
    params: &impl Fn(TextDocumentIdentifier, &Rope, Encoding) -> R::Params,
    mut cx: AsyncApp,
) -> Result<Option<Answer<R::Result>>> {
    let mut is_ready = asking.is_ready;
    let mut is_retried = false;
    loop {
        let path = servers.update(&mut cx, |servers, _| {
            servers
                .document_of(editor)
                .map(|document| document.path.clone())
        })??;
        let connection =
            LanguageServers::connect_when(servers, kind, &path, is_ready, &mut cx).await?;
        if !(asking.supports)(&connection.file_features) {
            return Ok(None);
        }
        // 待っている間に編集されたり、名前が変わったりしている。
        let (uri, text) = servers.update(&mut cx, |servers, cx| {
            let uri = servers.document_of(editor)?.uri.clone();
            anyhow::Ok((uri, editor.read(cx).text().clone()))
        })??;
        let encoding = connection.encoding;
        let params = params(TextDocumentIdentifier { uri }, &text, encoding);
        match ask::<R>(&connection.server, &params, &cx).await {
            // rust-analyzer は、プロジェクトを読み込むまで、どの要求も断る。
            Err(error) if error.is::<ContentModified>() && !is_retried => {
                is_ready = Running::is_ready;
                is_retried = true;
            }
            answer => {
                return Ok(Some(Answer {
                    text,
                    encoding,
                    kind,
                    features: connection.file_features,
                    result: answer?,
                }));
            }
        }
    }
}

impl LanguageServers {
    fn document_of(&self, editor: &Entity<EditorState>) -> Result<&Document> {
        self.documents
            .iter()
            .find(|document| document.editor == *editor)
            .context(tr!(
                "ファイルが閉じられました",
                "The file was closed",
                "파일이 닫혔습니다"
            ))
    }

    /// `editor` のファイルを見せているサーバーのうち、尋ねるもの。
    fn kinds_to_ask(
        &self,
        editor: &Entity<EditorState>,
        asking: Asking,
    ) -> Result<Vec<ServerKind>> {
        let views = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)
            .map(|document| document.views.as_slice())
            .filter(|views| !views.is_empty())
            .context(tr!(
                "このファイルに対応する言語サーバーがありません",
                "No language server supports this file",
                "이 파일을 지원하는 언어 서버가 없습니다"
            ))?;
        let answers_now = |kind: &ServerKind| {
            matches!(
                self.servers.get(kind),
                Some(Server::Running(running))
                    if (asking.is_ready)(running) && (asking.supports)(&running.file_features)
            )
        };
        let mut kinds: Vec<_> = views.iter().map(|view| view.kind).collect();
        if kinds.iter().any(answers_now) {
            kinds.retain(answers_now);
        }
        Ok(kinds)
    }
}

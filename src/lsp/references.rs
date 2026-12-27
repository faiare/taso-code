//! 使用箇所を言語サーバーに尋ねる。

use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow, bail};
use futures::future::join_all;
use gpui_kit::component::input::EditorState;
use gpui_kit::{App, AsyncApp, Context, Entity, Task, WeakEntity};
use lsp_types::request::{GotoDefinition, References};
use lsp_types::{
    GotoDefinitionParams, GotoDefinitionResponse, Location, PartialResultParams, Position,
    ReferenceContext, ReferenceParams, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams,
};

use super::refactoring::ask;
use super::{Encoding, LanguageServers, ServerKind, Symbol, uri};
use crate::localization::tr;

/// サーバーの答えた、使用箇所か宣言の 1 件。
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    pub path: PathBuf,
    /// 始まりの位置。列は `encoding` で数える。
    pub position: Position,
    pub encoding: Encoding,
    pub is_declaration: bool,
}

impl LanguageServers {
    /// `editor` のカーソルの位置にある、使用箇所を尋ねる名前。サーバーに見せていないファイルなら
    /// 理由を返し、名前がなければ `None`。
    pub fn symbol_to_find(&self, editor: &Entity<EditorState>, cx: &App) -> Result<Option<Symbol>> {
        let kind = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)
            .and_then(|document| self.kinds_at_cursor(document, cx).first().copied())
            .context(tr!(
                "このファイルに対応する言語サーバーがありません",
                "No language server supports this file",
                "이 파일을 지원하는 언어 서버가 없습니다"
            ))?;
        Ok(Symbol::at_cursor(kind, editor, cx))
    }

    /// `symbol` の使用箇所と宣言を、そのファイルを見ているすべてのサーバーに尋ねる（埋め込んだ
    /// GraphQL では gql-taso-lsp だけ、その外ではそれ以外）。準備中のサーバーは、終わるまで待つ。
    /// 同じ場所を複数のサーバーが答えることがある。
    pub fn find_references(symbol: Symbol, cx: &mut Context<Self>) -> Task<Result<Vec<Reference>>> {
        cx.spawn(async move |this, cx| {
            let kinds: Vec<ServerKind> = this.update(cx, |this, _| {
                this.documents
                    .iter()
                    .find(|document| document.editor == symbol.editor)
                    .map(|document| {
                        let kinds = document.views.iter().map(|view| view.kind);
                        let asks_graphql = symbol.kind == ServerKind::GraphQl;
                        kinds
                            .filter(|kind| (*kind == ServerKind::GraphQl) == asks_graphql)
                            .collect()
                    })
                    .context(tr!(
                        "ファイルが閉じられました",
                        "The file was closed",
                        "파일이 닫혔습니다"
                    ))
            })??;
            let answers = join_all(kinds.into_iter().map(|kind| {
                let (this, symbol, mut cx) = (this.clone(), symbol.clone(), cx.clone());
                async move { ask_server(&this, kind, &symbol, &mut cx).await }
            }))
            .await;

            let mut found = Vec::new();
            let mut failure = None;
            let mut answered = false;
            for answer in answers {
                match answer {
                    Ok(Some(references)) => {
                        answered = true;
                        found.extend(references);
                    }
                    Ok(None) => {}
                    Err(error) => failure = failure.or(Some(error)),
                }
            }
            // 1 つでも答えれば、ほかのサーバーの失敗は問わない（ダウンロードを断ったなど）。
            match failure {
                _ if answered => Ok(found),
                Some(error) => Err(error),
                None => bail!(tr!(
                    "このファイルの言語サーバーは、使用箇所の検索に対応していません",
                    "The language server for this file can't find usages",
                    "이 파일의 언어 서버는 사용 위치 찾기를 지원하지 않습니다"
                )),
            }
        })
    }
}

/// `kind` のサーバーに尋ねる。使用箇所の検索に対応していなければ `None`。
async fn ask_server(
    servers: &WeakEntity<LanguageServers>,
    kind: ServerKind,
    symbol: &Symbol,
    cx: &mut AsyncApp,
) -> Result<Option<Vec<Reference>>> {
    let path = servers
        .update(cx, |servers, _| {
            servers
                .documents
                .iter()
                .find(|document| document.editor == symbol.editor)
                .map(|document| document.path.clone())
        })?
        .context(tr!(
            "ファイルが閉じられました",
            "The file was closed",
            "파일이 닫혔습니다"
        ))?;
    let connection = LanguageServers::connect(servers, kind, &path, cx).await?;
    if !connection.finds_references {
        return Ok(None);
    }
    let encoding = connection.encoding;
    let target = TextDocumentPositionParams {
        text_document: TextDocumentIdentifier {
            uri: uri::from_path(&path).context(tr!(
                "パスを URI にできません",
                "The path can't be converted to a URI",
                "경로를 URI로 변환할 수 없습니다"
            ))?,
        },
        position: cx
            .update(|cx| symbol.position(encoding, cx))
            .ok_or_else(|| {
                anyhow!(tr!(
                    "待っている間にファイルが編集されました。もう一度行ってください",
                    "The file was edited in the meantime. Try again",
                    "기다리는 동안 파일이 편집되었습니다. 다시 시도하세요"
                ))
            })?,
    };
    let references = ReferenceParams {
        text_document_position: target.clone(),
        context: ReferenceContext {
            include_declaration: true,
        },
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    let definition = GotoDefinitionParams {
        text_document_position_params: target,
        work_done_progress_params: WorkDoneProgressParams::default(),
        partial_result_params: PartialResultParams::default(),
    };
    // 使用箇所の答えは、どれが宣言かを区別しない。`include_declaration` を下ろした答えと比べても、
    // vtsls と CSS のサーバーは同じものを返すので、定義の答えと照らし合わせる。
    let (references, definition) = futures::join!(
        ask::<References>(&connection.server, &references, cx),
        ask::<GotoDefinition>(&connection.server, &definition, cx),
    );
    // 宣言が分からなくても、使用箇所は出せる。
    let declarations = definition.ok().flatten().map_or_else(Vec::new, starts);
    Ok(Some(
        references?
            .unwrap_or_default()
            .into_iter()
            .filter_map(|Location { uri, range }| {
                Some(Reference {
                    path: uri::to_path(&uri)?,
                    position: range.start,
                    encoding,
                    is_declaration: declarations.contains(&(uri, range.start)),
                })
            })
            .collect(),
    ))
}

/// 定義の答えの、それぞれの始まり。
fn starts(definition: GotoDefinitionResponse) -> Vec<(Uri, Position)> {
    let start = |location: Location| (location.uri, location.range.start);
    match definition {
        GotoDefinitionResponse::Scalar(location) => vec![start(location)],
        GotoDefinitionResponse::Array(locations) => locations.into_iter().map(start).collect(),
        GotoDefinitionResponse::Link(links) => links
            .into_iter()
            .map(|link| (link.target_uri, link.target_selection_range.start))
            .collect(),
    }
}

//! 開いているファイルのシンボルを、言語サーバーに尋ねる。

use anyhow::{Result, bail};
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::{AppContext as _, Context, Entity, Task};
use lsp_types::request::DocumentSymbolRequest;
use lsp_types::{
    DocumentSymbol, DocumentSymbolClientCapabilities, DocumentSymbolParams, DocumentSymbolResponse,
    PartialResultParams, Range, SymbolKind, SymbolKindCapability, WorkDoneProgressParams,
};
use serde_json::json;

use super::LanguageServers;
use super::file_requests::{Asking, ask_file};
use super::position::{Encoding, from_lsp_all};
use crate::file_symbols::{FileSymbol, FileSymbols, merge, nest, one_line};
use crate::localization::tr;

/// 仕様にある、シンボルの種類の番号の終わり。
const LAST_KIND: u32 = 26;

/// `initialize` で伝える、扱える形。
pub(super) fn client_capabilities() -> DocumentSymbolClientCapabilities {
    // 書かないと、clangd は構造体や列挙の値を、古い種類に置き換える。
    let kinds: Vec<SymbolKind> = (1..=LAST_KIND)
        .filter_map(|kind| serde_json::from_value(json!(kind)).ok())
        .collect();
    DocumentSymbolClientCapabilities {
        symbol_kind: Some(SymbolKindCapability {
            value_set: Some(kinds),
        }),
        hierarchical_document_symbol_support: Some(true),
        ..Default::default()
    }
}

impl LanguageServers {
    /// `editor` のファイルのシンボル。得られなければ、答えは理由のエラーになる。
    pub fn symbols_in(
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Task<Result<FileSymbols>> {
        cx.spawn(async move |this, cx| {
            let asking = Asking {
                supports: |features| features.symbols,
                // ファイルの中だけで決まるので、プロジェクトの読み込みを待たない。
                is_ready: |_| true,
            };
            let answers = ask_file::<DocumentSymbolRequest>(
                &this,
                &editor,
                asking,
                |text_document, _, _| DocumentSymbolParams {
                    text_document,
                    work_done_progress_params: WorkDoneProgressParams::default(),
                    partial_result_params: PartialResultParams::default(),
                },
                cx,
            )
            .await?;
            let Some(first) = answers.first() else {
                bail!(tr!(
                    "このファイルの言語サーバーは、シンボルの一覧に対応していません",
                    "The language server for this file can't list symbols",
                    "이 파일의 언어 서버는 기호 목록을 지원하지 않습니다"
                ));
            };
            let text = first.text.clone();
            let symbols = cx
                .background_spawn(async move {
                    let answers = answers.into_iter().map(|answer| {
                        answer.result.map_or_else(Vec::new, |response| {
                            symbols(response, &answer.text, answer.encoding)
                        })
                    });
                    merge(answers.collect())
                })
                .await;
            Ok(FileSymbols { text, symbols })
        })
    }
}

/// 位置を直す前のシンボル。
struct Found {
    name: String,
    detail: Option<String>,
    kind: SymbolKind,
    range: Range,
    selection: Range,
    depth: usize,
}

/// `response` を、`text` の位置の並びにする。
fn symbols(response: DocumentSymbolResponse, text: &Rope, encoding: Encoding) -> Vec<FileSymbol> {
    match response {
        DocumentSymbolResponse::Nested(roots) => in_text(flatten(roots), text, encoding),
        // 入れ子を書かない古い形。`containerName` は名前だけで、同じ名前を見分けられないので使わない。
        DocumentSymbolResponse::Flat(symbols) => {
            let found = symbols.into_iter().map(|symbol| Found {
                name: symbol.name,
                detail: None,
                kind: symbol.kind,
                range: symbol.location.range,
                selection: symbol.location.range,
                depth: 0,
            });
            nest(in_text(found.collect(), text, encoding))
        }
    }
}

/// 入れ子を、親が先の並びにする。同じ親の子は、書かれた順にする。
fn flatten(roots: Vec<DocumentSymbol>) -> Vec<Found> {
    let mut found = Vec::new();
    let mut waiting = Vec::new();
    let push = |mut symbols: Vec<DocumentSymbol>, depth: usize, waiting: &mut Vec<_>| {
        symbols.sort_by_key(|symbol| symbol.range.start);
        waiting.extend(symbols.into_iter().rev().map(|symbol| (symbol, depth)));
    };
    push(roots, 0, &mut waiting);
    while let Some((symbol, depth)) = waiting.pop() {
        push(symbol.children.unwrap_or_default(), depth + 1, &mut waiting);
        found.push(Found {
            name: symbol.name,
            detail: symbol.detail,
            kind: symbol.kind,
            range: symbol.range,
            selection: symbol.selection_range,
            depth,
        });
    }
    found
}

fn in_text(found: Vec<Found>, text: &Rope, encoding: Encoding) -> Vec<FileSymbol> {
    let positions: Vec<_> = found
        .iter()
        .flat_map(|symbol| [symbol.range.start, symbol.range.end, symbol.selection.start])
        .collect();
    let offsets = from_lsp_all(text, &positions, encoding);
    found
        .into_iter()
        .zip(offsets.as_chunks::<3>().0)
        .map(|(symbol, [start, end, target])| FileSymbol {
            name: one_line(&symbol.name),
            detail: one_line(&symbol.detail.unwrap_or_default()),
            kind: symbol.kind,
            range: *start..*end.max(start),
            target: *target,
            depth: symbol.depth,
        })
        .collect()
}

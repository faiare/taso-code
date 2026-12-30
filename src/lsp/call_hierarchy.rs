//! 関数を呼び出している所と、関数の中で呼び出しているものを尋ねる。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, bail};
use gpui_kit::component::input::{EditorState, RopeExt as _};
use gpui_kit::{Context, Entity, Task};
use lsp_types::request::{
    CallHierarchyIncomingCalls, CallHierarchyOutgoingCalls, CallHierarchyPrepare,
};
use lsp_types::{
    CallHierarchyIncomingCallsParams, CallHierarchyItem, CallHierarchyOutgoingCallsParams,
    CallHierarchyPrepareParams, PartialResultParams, Position, TextDocumentPositionParams,
    WorkDoneProgressParams,
};

use super::file_requests::{Asking, ask_file};
use super::position::to_lsp;
use super::refactoring::ask;
use super::{Encoding, LanguageServers, Running, ServerKind, uri};
use crate::localization::tr;

/// たどる向き。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallDirection {
    /// 呼び出している所。
    Incoming,
    /// 中で呼び出しているもの。
    Outgoing,
}

/// 呼び出し階層の、1 つの関数。
#[derive(Clone, Debug)]
pub struct Callable {
    pub path: Arc<Path>,
    /// 答えたサーバーと、その数え方。続きは同じサーバーに尋ねる。
    kind: ServerKind,
    pub encoding: Encoding,
    /// 尋ね始めたファイル。サーバーを選ぶのに使う。
    origin: Arc<Path>,
    /// 受け取ったまま返す（`data` に、サーバーの覚えが入っている）。
    item: CallHierarchyItem,
}

impl Callable {
    /// 開けないもの（`file:` でない URI）なら `None`。
    fn new(
        item: CallHierarchyItem,
        kind: ServerKind,
        encoding: Encoding,
        origin: &Arc<Path>,
    ) -> Option<Self> {
        Some(Self {
            path: uri::to_path(&item.uri)?.into(),
            kind,
            encoding,
            origin: origin.clone(),
            item,
        })
    }

    pub fn name(&self) -> &str {
        &self.item.name
    }

    pub fn detail(&self) -> Option<&str> {
        self.item.detail.as_deref()
    }

    /// 名前の位置。
    pub fn position(&self) -> Position {
        self.item.selection_range.start
    }

    /// 同じ関数か。
    pub fn is_same(&self, other: &Self) -> bool {
        self.path == other.path
            && self.item.selection_range == other.item.selection_range
            && self.name() == other.name()
    }
}

/// 1 つの関数との、呼び出しの関わり。
#[derive(Clone, Debug)]
pub struct Call {
    pub callable: Callable,
    /// 呼び出している所。呼び出す側のファイルの中の位置で、並び順。
    pub sites: Vec<Position>,
}

impl LanguageServers {
    /// `editor` のカーソルの位置の関数を尋ねる。名前が関数でなければ空を返し、対応するサーバーが
    /// なければ、答えは理由のエラーになる。
    pub fn callables_at_cursor(
        &self,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<Callable>>> {
        let at = editor.read(cx).cursor_position();
        let origin: Option<Arc<Path>> = self.path_of(&editor).map(|path| path.as_path().into());
        cx.spawn(async move |this, cx| {
            let asking = Asking {
                supports: |features| features.call_hierarchy,
                is_ready: Running::is_ready,
            };
            let answers = ask_file::<CallHierarchyPrepare>(
                &this,
                &editor,
                asking,
                |text_document, text, encoding| CallHierarchyPrepareParams {
                    text_document_position_params: TextDocumentPositionParams {
                        text_document,
                        // 待つ間に編集されていても、本文の外は指さない。
                        position: to_lsp(text, text.position_to_offset(&at), encoding),
                    },
                    work_done_progress_params: WorkDoneProgressParams::default(),
                },
                cx,
            )
            .await?;
            if answers.is_empty() {
                bail!(tr!(
                    "このファイルの言語サーバーは、呼び出し階層に対応していません",
                    "The language server for this file doesn't support call hierarchies",
                    "이 파일의 언어 서버는 호출 계층 구조를 지원하지 않습니다"
                ));
            }
            let Some(origin) = origin else {
                return Ok(Vec::new());
            };
            let mut found: Vec<Callable> = Vec::new();
            for answer in answers {
                for item in answer.result.unwrap_or_default() {
                    let callable = Callable::new(item, answer.kind, answer.encoding, &origin);
                    found.extend(
                        callable.filter(|callable| !found.iter().any(|it| it.is_same(callable))),
                    );
                }
            }
            Ok(found)
        })
    }

    /// `callable` を呼び出している所か、その中で呼び出しているもの。
    pub fn calls_of(
        callable: Callable,
        direction: CallDirection,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<Call>>> {
        cx.spawn(async move |this, cx| {
            let Callable {
                kind, origin, item, ..
            } = callable;
            let connection = Self::connect(&this, kind, &origin, &mut cx.clone()).await?;
            let work_done_progress_params = WorkDoneProgressParams::default();
            let partial_result_params = PartialResultParams::default();
            let calls: Vec<(CallHierarchyItem, Vec<lsp_types::Range>)> = match direction {
                CallDirection::Incoming => {
                    let params = CallHierarchyIncomingCallsParams {
                        item,
                        work_done_progress_params,
                        partial_result_params,
                    };
                    let calls =
                        ask::<CallHierarchyIncomingCalls>(&connection.server, &params, cx).await?;
                    let calls = calls.unwrap_or_default().into_iter();
                    calls.map(|call| (call.from, call.from_ranges)).collect()
                }
                CallDirection::Outgoing => {
                    let params = CallHierarchyOutgoingCallsParams {
                        item,
                        work_done_progress_params,
                        partial_result_params,
                    };
                    let calls =
                        ask::<CallHierarchyOutgoingCalls>(&connection.server, &params, cx).await?;
                    let calls = calls.unwrap_or_default().into_iter();
                    calls.map(|call| (call.to, call.from_ranges)).collect()
                }
            };
            Ok(calls
                .into_iter()
                .filter_map(|(item, ranges)| {
                    let mut sites: Vec<_> = ranges.iter().map(|range| range.start).collect();
                    sites.sort_unstable();
                    sites.dedup();
                    Some(Call {
                        callable: Callable::new(item, kind, connection.encoding, &origin)?,
                        sites,
                    })
                })
                .collect())
        })
    }

    fn path_of(&self, editor: &Entity<EditorState>) -> Option<&PathBuf> {
        self.documents
            .iter()
            .find(|document| document.editor == *editor)
            .map(|document| &document.path)
    }
}

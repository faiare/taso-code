//! プロジェクトのシンボルを、名前で探す。

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use futures::future::join_all;
use gpui_kit::{Context, Task};
use lsp_types::request::WorkspaceSymbolRequest;
use lsp_types::{
    OneOf, PartialResultParams, Position, WorkDoneProgressParams, WorkspaceSymbolParams,
    WorkspaceSymbolResponse,
};

use super::position::Encoding;
use super::refactoring::ask;
use super::{LanguageServers, Server, uri};

/// 出すシンボルの数の上限。
const MAX_SYMBOLS: usize = 30;

/// シンボルの名前と場所。位置はサーバーの単位で数えている。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolLocation {
    pub name: String,
    pub path: PathBuf,
    pub position: Position,
    pub encoding: Encoding,
}

impl LanguageServers {
    /// `query` に合う、プロジェクトの中のシンボル。動いているサーバーにだけ尋ね、失敗は無視する。
    pub fn find_symbols(&self, query: &str, cx: &mut Context<Self>) -> Task<Vec<SymbolLocation>> {
        let servers: Vec<_> = self
            .servers
            .values()
            .filter_map(|server| match server {
                Server::Running(running) if running.finds_symbols => {
                    Some((Rc::clone(&running.server), running.encoding))
                }
                _ => None,
            })
            .collect();
        let root = self.root.clone();
        let params = WorkspaceSymbolParams {
            query: query.to_owned(),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        };
        cx.spawn(async move |_, cx| {
            let answers = join_all(servers.iter().map(async |(server, encoding)| {
                let answer = ask::<WorkspaceSymbolRequest>(server, &params, cx).await;
                locations(answer.ok().flatten(), *encoding)
            }))
            .await;
            // TypeScript 7 の Vue のプロジェクトでは、2 つのサーバーが同じファイルのものを答える。
            let mut seen = HashSet::new();
            answers
                .into_iter()
                .flatten()
                // 依存ライブラリのものは除く。
                .filter(|symbol| symbol.path.starts_with(&root))
                .filter(|symbol| {
                    let Position { line, character } = symbol.position;
                    seen.insert((symbol.path.clone(), symbol.name.clone(), line, character))
                })
                .take(MAX_SYMBOLS)
                .collect()
        })
    }
}

fn locations(answer: Option<WorkspaceSymbolResponse>, encoding: Encoding) -> Vec<SymbolLocation> {
    let found: Vec<_> = match answer {
        None => Vec::new(),
        Some(WorkspaceSymbolResponse::Flat(symbols)) => symbols
            .into_iter()
            .map(|symbol| {
                let location = symbol.location;
                (symbol.name, location.uri, location.range.start)
            })
            .collect(),
        Some(WorkspaceSymbolResponse::Nested(symbols)) => symbols
            .into_iter()
            .map(|symbol| match symbol.location {
                OneOf::Left(location) => (symbol.name, location.uri, location.range.start),
                OneOf::Right(file) => (symbol.name, file.uri, Position::default()),
            })
            .collect(),
    };
    found
        .into_iter()
        .filter_map(|(name, uri, position)| {
            Some(SymbolLocation {
                name,
                path: uri::to_path(&uri)?,
                position,
                encoding,
            })
        })
        .collect()
}

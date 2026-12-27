//! 利用者の取り込んだ GraphQL のスキーマ（`external_files`）を、gql-taso-lsp に渡す。
//!
//! サーバーは `workspace/configuration` で場所を尋ね、`workspace/didChangeConfiguration` のたびに
//! 尋ね直す。作業フォルダーには足さないので、ほかのサーバーと機能の対象にはならない。

use std::path::PathBuf;

use gpui_kit::Context;
use lsp_types::notification::{DidChangeConfiguration, DidChangeWatchedFiles};
use lsp_types::{
    DidChangeConfigurationParams, DidChangeWatchedFilesParams, FileChangeType, FileEvent,
};
use serde_json::{Value, json};

use super::{LanguageServers, Server, ServerKind, uri};

/// gql-taso-lsp の設定。
pub(super) fn settings(schemas: &[PathBuf]) -> Value {
    let schemas: Vec<_> = schemas.iter().filter_map(|path| path.to_str()).collect();
    json!({"gql-taso-lsp": {"schemas": schemas}})
}

impl LanguageServers {
    /// GraphQL のスキーマとして使う、プロジェクトの外のファイルを決める。
    pub fn set_external_schemas(&mut self, schemas: Vec<PathBuf>, _: &mut Context<Self>) {
        if self.external_schemas == schemas {
            return;
        }
        self.external_schemas = schemas;
        let settings = settings(&self.external_schemas);
        // 初期化している途中でも、サーバーは済んでから尋ねるので、答えだけは替えておく。
        if let Some(process) = self.processes.get(&ServerKind::GraphQl) {
            process.0.set_settings(settings.clone());
        }
        if let Some(Server::Running(running)) = self.servers.get(&ServerKind::GraphQl) {
            running
                .server
                .notify::<DidChangeConfiguration>(&DidChangeConfigurationParams { settings });
        }
    }

    /// `written` の中身が変わった。スキーマとして渡しているものだけを知らせる。
    ///
    /// プロジェクトの外なので、見張り（[`Self::files_changed`]）では知らせない。
    pub fn external_files_written(&self, written: &[PathBuf]) {
        let Some(Server::Running(running)) = self.servers.get(&ServerKind::GraphQl) else {
            return;
        };
        let changes: Vec<_> = written
            .iter()
            .filter(|path| self.external_schemas.contains(path))
            .filter_map(|path| uri::from_path(path))
            .map(|uri| FileEvent::new(uri, FileChangeType::CHANGED))
            .collect();
        if !changes.is_empty() {
            running
                .server
                .notify::<DidChangeWatchedFiles>(&DidChangeWatchedFilesParams { changes });
        }
    }
}

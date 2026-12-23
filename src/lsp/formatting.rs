//! 言語サーバーに、ファイルの整形を尋ねる。

use std::rc::Rc;

use anyhow::{Context as _, Result};
use gpui_kit::component::input::EditorState;
use gpui_kit::{Context, Entity, Task};
use lsp_types::request::Formatting;
use lsp_types::{
    DocumentFormattingParams, FormattingOptions, TextDocumentIdentifier, WorkDoneProgressParams,
};

use super::refactoring::ask;
use super::workspace_edit::apply_edits;
use super::{LanguageServers, Server};

impl LanguageServers {
    /// `editor` のファイルを整形した中身を尋ねる。整形できるサーバーがなければ `None`。
    pub fn format(
        &self,
        editor: &Entity<EditorState>,
        options: FormattingOptions,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<String>>> {
        let document = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)?;
        let running = document
            .opened()
            .find_map(|kind| match self.servers.get(&kind) {
                Some(Server::Running(running)) if running.formats => Some(running),
                _ => None,
            })?;
        let server = Rc::clone(&running.server);
        let encoding = running.encoding;
        let text = editor.read(cx).text().clone();
        let params = DocumentFormattingParams {
            text_document: TextDocumentIdentifier {
                uri: document.uri.clone(),
            },
            options,
            work_done_progress_params: WorkDoneProgressParams::default(),
        };
        Some(cx.spawn(async move |_, cx| {
            let edits = ask::<Formatting>(&server, &params, cx)
                .await?
                .unwrap_or_default();
            apply_edits(&text, edits, encoding).context("言語サーバーの答えを読めませんでした")
        }))
    }
}

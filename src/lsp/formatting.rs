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
use super::servers::ServerKind;
use super::workspace_edit::apply_edits;
use super::{LanguageServers, Server};

impl LanguageServers {
    /// `editor` のファイルを整形した中身を尋ねる。整形できるサーバーがなければ `None`。
    /// 尋ねても、サーバーがそのファイルを整形しなければ、答えが `None` になる。
    pub fn format(
        &self,
        editor: &Entity<EditorState>,
        options: FormattingOptions,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<Option<String>>>> {
        let document = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)?;
        let (kind, running) = document
            .opened()
            .find_map(|kind| match self.servers.get(&kind) {
                Some(Server::Running(running)) if running.formats => Some((kind, running)),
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
            let edits = match ask::<Formatting>(&server, &params, cx).await? {
                Some(edits) => edits,
                // php-taso-lsp の `null` は、整形しないファイル（メールのテンプレートや、構文の
                // 誤りがあるもの）を表す。直すところがなければ、空の一覧を返す。ほかの
                // サーバーは、直すところがないときにも `null` を返しうる。
                None if kind == ServerKind::Php => return Ok(None),
                None => Vec::new(),
            };
            apply_edits(&text, edits, encoding)
                .context("言語サーバーの答えを読めませんでした")
                .map(Some)
        }))
    }
}

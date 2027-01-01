//! 言語サーバーに、ファイルの整形を尋ねる。

use std::ops::Range as ByteRange;
use std::rc::Rc;

use anyhow::{Context as _, Result};
use gpui_kit::component::input::EditorState;
use gpui_kit::{Context, Entity, Task};
use lsp_types::request::{Formatting, RangeFormatting};
use lsp_types::{
    DocumentFormattingParams, DocumentRangeFormattingParams, FormattingOptions, Range,
    TextDocumentIdentifier, TextEdit, WorkDoneProgressParams,
};

use super::refactoring::ask;
use super::workspace_edit::apply_edits;
use super::{LanguageServers, Server, ServerKind, content_mappers, embedded_graphql, position};
use crate::file_types;
use crate::formatter::part_unsupported;
use crate::localization::tr;

impl LanguageServers {
    /// `editor` のファイルを整形した中身を尋ねる。`parts`（バイト）があれば、そこだけを整形させる。
    ///
    /// 整形できるサーバーがなければ `None`。尋ねても、サーバーがそのファイルを整形しなければ、答えが
    /// `None` になる。サーバーが一部だけの整形を宣言していなければ、誤りになる。
    pub fn format(
        &self,
        editor: &Entity<EditorState>,
        parts: Option<&[ByteRange<usize>]>,
        options: FormattingOptions,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<Option<String>>>> {
        let document = self
            .documents
            .iter()
            .find(|document| document.editor == *editor)?;
        let language = file_types::language_of(Some(&self.root), &document.path, cx);
        // GraphQL を埋め込んだファイルは、その言語のものとして整形する。
        let is_host = embedded_graphql::is_host(language);
        let (kind, running) = document
            .opened()
            .filter(|kind| match kind {
                ServerKind::GraphQl => !is_host,
                // 整形できると宣言するが、Vue のファイルには何もしない。
                ServerKind::VueTypeScript => language != "vue",
                // 同じく宣言するが、Astro ではマークアップの行に要らない字下げを足し、Svelte では
                // 何もしない。
                ServerKind::TypeScript => !content_mappers::is_mapped(language),
                _ => true,
            })
            .find_map(|kind| match self.servers.get(&kind) {
                Some(Server::Running(running))
                    if running.formats || (parts.is_some() && running.formats_ranges) =>
                {
                    Some((kind, running))
                }
                _ => None,
            })?;
        if parts.is_some() && !running.formats_ranges {
            return Some(Task::ready(Err(part_unsupported(kind.name()))));
        }
        let server = Rc::clone(&running.server);
        let encoding = running.encoding;
        let text = editor.read(cx).text().clone();
        let text_document = TextDocumentIdentifier {
            uri: document.uri.clone(),
        };
        let ranges: Option<Vec<Range>> = parts.map(|parts| {
            let at = |offset| position::to_lsp(&text, offset, encoding);
            parts
                .iter()
                .map(|part| Range::new(at(part.start), at(part.end)))
                .collect()
        });
        Some(cx.spawn(async move |_, cx| {
            let work_done_progress_params = WorkDoneProgressParams::default();
            let answers = if let Some(ranges) = ranges {
                let mut answers = Vec::with_capacity(ranges.len());
                for range in ranges {
                    let params = DocumentRangeFormattingParams {
                        text_document: text_document.clone(),
                        range,
                        options: options.clone(),
                        work_done_progress_params: work_done_progress_params.clone(),
                    };
                    answers.push(ask::<RangeFormatting>(&server, &params, cx).await?);
                }
                answers
            } else {
                let params = DocumentFormattingParams {
                    text_document,
                    options,
                    work_done_progress_params,
                };
                vec![ask::<Formatting>(&server, &params, cx).await?]
            };
            if kind.declines_formatting_with_null() && answers.iter().all(Option::is_none) {
                return Ok(None);
            }
            apply_edits(&text, merged(answers), encoding)
                .context(tr!(
                    "言語サーバーの答えを読めませんでした",
                    "Couldn't read the language server's response",
                    "언어 서버의 응답을 읽지 못했습니다"
                ))
                .map(Some)
        }))
    }
}

/// 複数の範囲への答えを 1 つにまとめる。広げた範囲が重なると、別の答えに同じ編集が入るので、
/// 重ねない。1 つの答えの中で同じ挿入が 2 つあれば、どちらも行う。
fn merged(answers: Vec<Option<Vec<TextEdit>>>) -> Vec<TextEdit> {
    let mut edits: Vec<TextEdit> = Vec::new();
    for answer in answers.into_iter().flatten() {
        let known = edits.len();
        for edit in answer {
            if !edits[..known].contains(&edit) {
                edits.push(edit);
            }
        }
    }
    edits
}

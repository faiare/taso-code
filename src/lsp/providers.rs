//! エディタ（gpui-component の `EditorState`）の補完・ホバー・定義の受け口を、言語サーバーにつなぐ。
//!
//! サーバーとは列をサーバーの単位で、エディタとは文字で数えるので、受け取った範囲は
//! エディタの位置に直してから渡す。

use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::input::{CompletionProvider, DefinitionProvider, HoverProvider, Rope};
use gpui_kit::{App, AppContext as _, Task, Window};
use lsp_types::request::{Completion, GotoDefinition, HoverRequest};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionParams, CompletionResponse, CompletionTextEdit,
    GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams, LocationLink,
    PartialResultParams, Range, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams,
};

use super::client::LanguageServer;
use super::position::{self, Encoding};

/// 1 つのファイルの、サーバーへの問い合わせ。
pub struct DocumentProvider {
    pub server: Rc<LanguageServer>,
    pub uri: Uri,
    pub encoding: Encoding,
    /// 補完を始める文字（`.` など）。サーバーが決める。
    pub trigger_characters: Vec<String>,
}

impl DocumentProvider {
    fn position_params(&self, text: &Rope, offset: usize) -> TextDocumentPositionParams {
        TextDocumentPositionParams {
            text_document: TextDocumentIdentifier {
                uri: self.uri.clone(),
            },
            position: position::to_lsp(text, offset, self.encoding),
        }
    }
}

fn to_editor_range(text: &Rope, range: Range, encoding: Encoding) -> Range {
    Range::new(
        position::to_editor(text, range.start, encoding),
        position::to_editor(text, range.end, encoding),
    )
}

/// 補完の候補の範囲を、エディタの位置に直す。
fn completion_to_editor(
    mut item: CompletionItem,
    text: &Rope,
    encoding: Encoding,
) -> CompletionItem {
    match item.text_edit.as_mut() {
        Some(CompletionTextEdit::Edit(edit)) => {
            edit.range = to_editor_range(text, edit.range, encoding);
        }
        Some(CompletionTextEdit::InsertAndReplace(edit)) => {
            edit.insert = to_editor_range(text, edit.insert, encoding);
            edit.replace = to_editor_range(text, edit.replace, encoding);
        }
        None => {}
    }
    for edit in item.additional_text_edits.iter_mut().flatten() {
        edit.range = to_editor_range(text, edit.range, encoding);
    }
    item
}

impl CompletionProvider for DocumentProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let request = self.server.request::<Completion>(&CompletionParams {
            text_document_position: self.position_params(text, offset),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: Some(trigger),
        });
        let text = text.clone();
        let encoding = self.encoding;
        cx.background_spawn(async move {
            let items = match request.await? {
                Some(CompletionResponse::Array(items)) => items,
                Some(CompletionResponse::List(list)) => list.items,
                None => Vec::new(),
            };
            Ok(CompletionResponse::Array(
                items
                    .into_iter()
                    .map(|item| completion_to_editor(item, &text, encoding))
                    .collect(),
            ))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().all(|ch| ch.is_alphanumeric() || ch == '_') && !new_text.is_empty()
            || self
                .trigger_characters
                .iter()
                .any(|trigger| new_text.ends_with(trigger.as_str()))
    }
}

impl HoverProvider for DocumentProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let request = self.server.request::<HoverRequest>(&HoverParams {
            text_document_position_params: self.position_params(text, offset),
            work_done_progress_params: WorkDoneProgressParams::default(),
        });
        let text = text.clone();
        let encoding = self.encoding;
        cx.background_spawn(async move {
            Ok(request.await?.map(|mut hover| {
                hover.range = hover
                    .range
                    .map(|range| to_editor_range(&text, range, encoding));
                hover
            }))
        })
    }
}

impl DefinitionProvider for DocumentProvider {
    /// 同じファイルの中の定義は、エディタの位置に直して返す。ほかのファイルの定義は
    /// サーバーの位置のまま返し、`show_document` の受け口が開くときに直す。
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let request = self
            .server
            .request::<GotoDefinition>(&GotoDefinitionParams {
                text_document_position_params: self.position_params(text, offset),
                work_done_progress_params: WorkDoneProgressParams::default(),
                partial_result_params: PartialResultParams::default(),
            });
        let text = text.clone();
        let encoding = self.encoding;
        let uri = self.uri.clone();
        cx.background_spawn(async move {
            let links = match request.await? {
                None => Vec::new(),
                Some(GotoDefinitionResponse::Scalar(location)) => vec![location_link(location)],
                Some(GotoDefinitionResponse::Array(locations)) => {
                    locations.into_iter().map(location_link).collect()
                }
                Some(GotoDefinitionResponse::Link(links)) => links,
            };
            Ok(links
                .into_iter()
                .map(|mut link| {
                    if link.target_uri == uri {
                        link.target_range = to_editor_range(&text, link.target_range, encoding);
                        link.target_selection_range =
                            to_editor_range(&text, link.target_selection_range, encoding);
                    }
                    link
                })
                .collect())
        })
    }
}

fn location_link(location: lsp_types::Location) -> LocationLink {
    LocationLink {
        origin_selection_range: None,
        target_uri: location.uri,
        target_range: location.range,
        target_selection_range: location.range,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;
    use lsp_types::{CompletionItem, CompletionTextEdit, Position, Range, TextEdit};

    use super::completion_to_editor;
    use crate::lsp::position::Encoding;

    #[test]
    fn completion_ranges_are_converted_to_character_columns() {
        // 「😀」は UTF-16 で 2、文字で 1。
        let text = Rope::from("let 😀 = fo");
        let item = CompletionItem {
            label: "foo".into(),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                Range::new(Position::new(0, 9), Position::new(0, 11)),
                "foo".into(),
            ))),
            ..Default::default()
        };
        let item = completion_to_editor(item, &text, Encoding::Utf16);
        let Some(CompletionTextEdit::Edit(edit)) = item.text_edit else {
            panic!("edit");
        };
        assert_eq!(
            edit.range,
            Range::new(Position::new(0, 8), Position::new(0, 10))
        );
    }
}

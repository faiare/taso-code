//! エディタ（gpui-component の `EditorState`）の補完・ホバー・定義の受け口を、言語サーバーにつなぐ。
//!
//! サーバーとは列をサーバーの単位で、エディタとは文字で数えるので、受け取った範囲は
//! エディタの位置に直してから渡す。

use std::cell::RefCell;
use std::ops::Range as ByteRange;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use futures::FutureExt as _;
use futures::future::{BoxFuture, Shared};
use gpui_kit::component::input::{
    CompletionProvider, DefinitionProvider, HoverProvider, Rope, RopeExt as _,
};
use gpui_kit::{App, AppContext as _, Task, Window};
use lsp_types::request::{Completion, GotoDefinition, HoverRequest};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionParams, CompletionResponse, CompletionTextEdit,
    GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams, LocationLink,
    PartialResultParams, Range, ShowDocumentParams, TextDocumentIdentifier,
    TextDocumentPositionParams, Uri, WorkDoneProgressParams,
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
    /// 定義を、名前のある位置でだけ尋ねる（[`ServerKind::defines_names_only`]）。
    ///
    /// [`ServerKind::defines_names_only`]: super::ServerKind::defines_names_only
    names_only: bool,
    /// 最後に尋ねた定義。
    definition: RefCell<Option<AskedDefinition>>,
}

/// 尋ねた定義を、同じ単語について使い回す時間。サーバーに見せていないファイルが外で
/// 変わったときに、古い答えを使い続けないよう短くする。
const DEFINITION_LIFETIME: Duration = Duration::from_secs(5);

type Definition = Shared<BoxFuture<'static, Result<Vec<LocationLink>, String>>>;

/// 単語について尋ねた定義。応答を待っている間も、届いた後も使い回す。
struct AskedDefinition {
    word: ByteRange<usize>,
    /// 尋ねたときの [`LanguageServer::notified`]。
    notified: u64,
    asked_at: Instant,
    links: Definition,
}

impl AskedDefinition {
    /// 見つからなかった・失敗した答えは、サーバーの準備が済めば変わりうるので使い回さない。
    fn answers(&self, word: &ByteRange<usize>, notified: u64) -> bool {
        self.word == *word
            && self.notified == notified
            && self.asked_at.elapsed() < DEFINITION_LIFETIME
            && self
                .links
                .peek()
                .is_none_or(|links| links.as_ref().is_ok_and(|links| !links.is_empty()))
    }
}

impl DocumentProvider {
    pub fn new(
        server: Rc<LanguageServer>,
        uri: Uri,
        encoding: Encoding,
        trigger_characters: Vec<String>,
        names_only: bool,
    ) -> Self {
        Self {
            server,
            uri,
            encoding,
            trigger_characters,
            names_only,
            definition: RefCell::default(),
        }
    }

    /// 最後に尋ねた定義の答えに、`target` があるか。
    pub fn defined(&self, target: &ShowDocumentParams) -> bool {
        self.definition
            .borrow()
            .as_ref()
            .and_then(|asked| asked.links.peek())
            .and_then(|links| links.as_ref().ok())
            .is_some_and(|links| {
                links.iter().any(|link| {
                    link.target_uri == target.uri
                        && target
                            .selection
                            .is_none_or(|range| range == link.target_selection_range)
                })
            })
    }

    /// `trigger` の補完に答えうるか。打った語の途中か、このサーバーの始める文字なら答えうる。
    pub fn wants(&self, trigger: &CompletionContext) -> bool {
        trigger
            .trigger_character
            .as_deref()
            .is_none_or(|typed| typed.is_empty() || self.starts_completion(typed))
    }

    fn starts_completion(&self, typed: &str) -> bool {
        typed.ends_with(|ch: char| ch.is_alphanumeric() || ch == '_')
            || self
                .trigger_characters
                .iter()
                .any(|trigger| typed.ends_with(trigger.as_str()))
    }

    /// `offset` の定義をサーバーに尋ねる。
    fn ask_definition(&self, text: &Rope, offset: usize) -> Definition {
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
        async move {
            let links = match request.await.map_err(|error| format!("{error:#}"))? {
                None => Vec::new(),
                Some(GotoDefinitionResponse::Scalar(location)) => vec![location_link(location)],
                Some(GotoDefinitionResponse::Array(locations)) => {
                    locations.into_iter().map(location_link).collect()
                }
                Some(GotoDefinitionResponse::Link(links)) => links,
            };
            Ok(links
                .into_iter()
                .map(|link| link_to_editor(link, &uri, &text, encoding))
                .collect())
        }
        .boxed()
        .shared()
    }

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

/// 尋ねた側の範囲と、同じファイル（`uri`）の中の定義の範囲を、エディタの位置に直す。
/// ほかのファイルの定義はサーバーの位置のまま返し、`show_document` の受け口が開くときに直す。
fn link_to_editor(
    mut link: LocationLink,
    uri: &Uri,
    text: &Rope,
    encoding: Encoding,
) -> LocationLink {
    link.origin_selection_range = link
        .origin_selection_range
        .map(|range| to_editor_range(text, range, encoding));
    if link.target_uri == *uri {
        link.target_range = to_editor_range(text, link.target_range, encoding);
        link.target_selection_range = to_editor_range(text, link.target_selection_range, encoding);
    }
    link
}

impl DefinitionProvider for DocumentProvider {
    /// エディタは、⌘ を押したままマウスが動くたびに尋ね、クリックでも尋ねる。同じ単語の
    /// 中では 1 つの問い合わせを分け合い、クリックしたときに答えが届いているようにする。
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        if self.names_only && !has_name(text, offset) {
            return Task::ready(Ok(Vec::new()));
        }
        let word = text.word_range(offset).unwrap_or(offset..offset);
        let notified = self.server.notified();
        let mut asked = self.definition.borrow_mut();
        let links = match asked.as_ref() {
            Some(asked) if asked.answers(&word, notified) => asked.links.clone(),
            _ => {
                let links = self.ask_definition(text, offset);
                *asked = Some(AskedDefinition {
                    word,
                    notified,
                    asked_at: Instant::now(),
                    links: links.clone(),
                });
                links
            }
        };
        cx.background_spawn(async move { links.await.map_err(|error| anyhow!(error)) })
    }
}

/// `offset` に PHP の名前があるか。名前の前に付く `$` と `\` の上も含める。
fn has_name(text: &Rope, offset: usize) -> bool {
    text.word_range(offset).is_some() || matches!(text.char_at(offset), Some('$' | '\\'))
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
    use lsp_types::{
        CompletionItem, CompletionTextEdit, LocationLink, Position, Range, TextEdit, Uri,
    };

    use super::{completion_to_editor, has_name, link_to_editor};
    use crate::lsp::position::Encoding;

    #[test]
    fn names_are_words_and_the_marks_before_them() {
        let text = Rope::from("/** */\n$a = \\B::c();\n");
        let names: Vec<usize> = (0..=text.len()).filter(|&at| has_name(&text, at)).collect();
        // `$a`・`\B`・`c` と、それぞれの直後。
        assert_eq!(names, [7, 8, 9, 12, 13, 14, 16, 17]);
    }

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

    #[test]
    fn definition_ranges_are_converted_only_for_the_own_file() {
        let text = Rope::from("let 😀 = fo");
        let own: Uri = "file:///a.ts".parse().unwrap();
        let other: Uri = "file:///b.ts".parse().unwrap();
        let utf16 = Range::new(Position::new(0, 9), Position::new(0, 11));
        let chars = Range::new(Position::new(0, 8), Position::new(0, 10));
        let link = |target_uri: &Uri| LocationLink {
            origin_selection_range: Some(utf16),
            target_uri: target_uri.clone(),
            target_range: utf16,
            target_selection_range: utf16,
        };

        let to_own = link_to_editor(link(&own), &own, &text, Encoding::Utf16);
        assert_eq!(to_own.origin_selection_range, Some(chars));
        assert_eq!(to_own.target_selection_range, chars);

        let to_other = link_to_editor(link(&other), &own, &text, Encoding::Utf16);
        assert_eq!(to_other.origin_selection_range, Some(chars));
        assert_eq!(to_other.target_selection_range, utf16);
    }
}

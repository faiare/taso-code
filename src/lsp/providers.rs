//! エディタ（gpui-component の `EditorState`）の補完・ホバー・定義の受け口を、言語サーバーにつなぐ。
//!
//! サーバーとは列をサーバーの単位で、エディタとは文字で数えるので、受け取った範囲は
//! エディタの位置に直してから渡す。

use std::cell::RefCell;
use std::future::Future;
use std::ops::Range as ByteRange;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use futures::future::{BoxFuture, Shared};
use futures::stream::FuturesUnordered;
use futures::{FutureExt as _, StreamExt as _, pin_mut, select_biased};
use gpui_kit::component::input::{HoverProvider, Rope, RopeExt as _};
use gpui_kit::{App, AppContext as _, BackgroundExecutor, Task, Window};
use lsp_types::request::{
    Completion, GotoDefinition, GotoImplementation, GotoTypeDefinition, HoverRequest, Request,
    ResolveCompletionItem, SignatureHelpRequest,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionParams, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams,
    LocationLink, PartialResultParams, Range, ServerCapabilities, ShowDocumentParams,
    SignatureHelpParams, TextDocumentIdentifier, TextDocumentPositionParams, Uri,
    WorkDoneProgressParams,
};

use super::calls::{CallSite, takes_function};
use super::client::{LanguageServer, Requester};
use super::completion_items::{
    arrange, in_server_order, is_word, with_edit, without_snippet, word_before,
};
use super::content_mappers;
use super::definitions::Goto;
use super::position::{self, Encoding};
use crate::languages::comments::language_at;

/// 1 つのファイルの、サーバーへの問い合わせ。
pub struct DocumentProvider {
    pub server: Rc<LanguageServer>,
    pub uri: Uri,
    pub encoding: Encoding,
    /// 補完を始める文字（`.` など）。サーバーが決める。
    pub trigger_characters: Vec<String>,
    /// ハイライトの言語。
    language: &'static str,
    completion_support: CompletionSupport,
    /// 数字で始まる語でも補完を尋ねるか（`ServerKind::completes_numbers`）。
    completes_numbers: bool,
    /// 最後に尋ねた定義。
    definition: RefCell<Option<AskedDefinition>>,
}

/// 補完の候補について、サーバーに後から尋ねられること。
#[derive(Clone, Copy, Debug)]
pub struct CompletionSupport {
    /// 候補の続き（`completionItem/resolve`）。
    resolves: bool,
    /// 入力している引数（`textDocument/signatureHelp`）。
    describes_arguments: bool,
}

impl CompletionSupport {
    pub fn declared(capabilities: &ServerCapabilities) -> Self {
        Self {
            resolves: capabilities
                .completion_provider
                .as_ref()
                .is_some_and(|completion| completion.resolve_provider == Some(true)),
            describes_arguments: capabilities.signature_help_provider.is_some(),
        }
    }
}

/// 続き（引数の有無・`import` の追加）を尋ねる候補の数。並べた順に、選ばれそうなものだけにする。
const RESOLVED_ITEMS: usize = 20;

/// 候補を出すのを、続きと引数の答えのために待たせてよい時間。過ぎたら、届いた分だけを使う。
const RESOLVE_LIMIT: Duration = if cfg!(test) {
    // テストの時計は、偽のサーバーが答えるより速く進む。
    Duration::from_hours(1)
} else {
    Duration::from_millis(150)
};

/// 尋ねた定義を、同じ単語について使い回す時間。サーバーに見せていないファイルが外で
/// 変わったときに、古い答えを使い続けないよう短くする。
const DEFINITION_LIFETIME: Duration = Duration::from_secs(5);

pub type Definition = Shared<BoxFuture<'static, Result<Vec<LocationLink>, Arc<anyhow::Error>>>>;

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
        language: &'static str,
        completion_support: CompletionSupport,
        completes_numbers: bool,
    ) -> Self {
        Self {
            server,
            uri,
            encoding,
            trigger_characters,
            language,
            completion_support,
            completes_numbers,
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

    /// 補完を尋ねるときに、サーバーに伝えるきっかけ。このサーバーに尋ねることがなければ `None`。
    ///
    /// エディタは打ちかけの語をきっかけの文字として渡してくるが、サーバーの宣言していない文字は
    /// 送れない（TypeScript 7 はエラーを返す）。語の途中なら、利用者が求めたときと同じ形にする。
    pub fn completion_context(
        &self,
        text: &Rope,
        offset: usize,
        asked: CompletionTriggerKind,
    ) -> Option<CompletionContext> {
        let invoked = CompletionContext {
            trigger_kind: CompletionTriggerKind::INVOKED,
            trigger_character: None,
        };
        if asked == CompletionTriggerKind::INVOKED {
            return Some(invoked);
        }
        let word = word_before(text, offset);
        if let Some(first) = word.chars().next() {
            // 数を打っている間は、名前の候補を出さない（`p-4` のような名前を答えるサーバーを除く）。
            return (self.completes_numbers || !first.is_numeric()).then_some(invoked);
        }
        let typed = text.chars_at(offset).reversed().next()?.to_string();
        self.trigger_characters
            .contains(&typed)
            .then_some(CompletionContext {
                trigger_kind: CompletionTriggerKind::TRIGGER_CHARACTER,
                trigger_character: Some(typed),
            })
    }

    /// `offset` に入りうる候補を尋ね、打ちかけの語に合うものを、確定するとそのまま入る形にして返す。
    pub fn completions(
        &self,
        text: &Rope,
        offset: usize,
        context: CompletionContext,
        executor: BackgroundExecutor,
    ) -> impl Future<Output = Result<Vec<CompletionItem>>> + use<> {
        let request = self.server.request::<Completion>(&CompletionParams {
            text_document_position: self.position_params(text, offset),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
            context: Some(context),
        });
        // Vue では、`<script>` の中だけが TypeScript。Astro と Svelte では、ほかの部分の
        // 式も TSX と同じに書く。
        let language = match self.language {
            "vue" => language_at("vue", &text.to_string(), offset),
            mapped if content_mappers::is_mapped(mapped) => {
                match language_at(mapped, &text.to_string(), offset) {
                    embedded if embedded == mapped => "tsx",
                    embedded => embedded,
                }
            }
            language => language,
        };
        let site = CallSite::new(text, offset, language);
        let asks_arguments = self.completion_support.describes_arguments
            && site.as_ref().is_some_and(CallSite::may_pass_function);
        let help = asks_arguments.then(|| {
            self.server
                .request::<SignatureHelpRequest>(&SignatureHelpParams {
                    context: None,
                    text_document_position_params: self.position_params(text, offset),
                    work_done_progress_params: WorkDoneProgressParams::default(),
                })
        });
        let requester = self
            .completion_support
            .resolves
            .then(|| self.server.requester());
        let text = text.clone();
        let encoding = self.encoding;
        async move {
            let items = match request.await? {
                Some(CompletionResponse::Array(items)) => items,
                Some(CompletionResponse::List(list)) => list.items,
                None => Vec::new(),
            };
            let received = in_server_order(items);
            let items = received
                .iter()
                .map(|item| {
                    let item = completion_to_editor(item.clone(), &text, encoding);
                    with_edit(item, &text, offset)
                })
                .collect();
            let items = arrange(items, &text, offset);
            if items.is_empty() {
                return Ok(items);
            }
            let mut resolved = vec![None; items.len().min(RESOLVED_ITEMS)];
            let mut passes_function = false;
            {
                let asking = async {
                    futures::join!(
                        async {
                            if let Some(requester) = requester {
                                resolve(&requester, &received, &items, &mut resolved).await;
                            }
                        },
                        async {
                            if let Some(help) = help
                                && let Ok(Some(help)) = help.await
                            {
                                passes_function = takes_function(&help);
                            }
                        }
                    );
                }
                .fuse();
                let mut limit = executor.timer(RESOLVE_LIMIT).fuse();
                pin_mut!(asking);
                select_biased! {
                    () = asking => {}
                    () = limit => {}
                }
            }
            let mut resolved = resolved.into_iter();
            Ok(items
                .into_iter()
                .map(|mut item| {
                    let mut detail = None;
                    if let Some(more) = resolved.next().flatten() {
                        let more = completion_to_editor(more, &text, encoding);
                        item.additional_text_edits = more.additional_text_edits;
                        detail = more.detail;
                    }
                    if let Some(site) = &site {
                        item = site.complete(item, detail.as_deref(), passes_function);
                    }
                    without_snippet(item, &text)
                })
                .collect())
        }
    }

    /// `typed` を打ったら、補完を尋ねるか。
    pub fn starts_completion(&self, typed: &str) -> bool {
        !typed.is_empty() && typed.chars().all(is_word)
            || self
                .trigger_characters
                .iter()
                .any(|trigger| typed.ends_with(trigger.as_str()))
    }

    /// `offset` の名前の、`goto` の候補。
    pub fn places(&self, goto: Goto, text: &Rope, offset: usize) -> Definition {
        match goto {
            Goto::Definition => self.definition(text, offset),
            Goto::Implementation => self.ask_places::<GotoImplementation>(text, offset),
            Goto::TypeDefinition => self.ask_places::<GotoTypeDefinition>(text, offset),
        }
    }

    /// `offset` の定義。エディタは、⌘ を押したままマウスが動くたびに尋ね、クリックでも尋ねる。
    /// 同じ単語の中では 1 つの問い合わせを分け合い、クリックしたときに答えが届いているようにする。
    pub fn definition(&self, text: &Rope, offset: usize) -> Definition {
        let word = text.word_range(offset).unwrap_or(offset..offset);
        let notified = self.server.notified();
        let mut asked = self.definition.borrow_mut();
        if let Some(asked) = asked.as_ref()
            && asked.answers(&word, notified)
        {
            return asked.links.clone();
        }
        let links = self.ask_places::<GotoDefinition>(text, offset);
        *asked = Some(AskedDefinition {
            word,
            notified,
            asked_at: Instant::now(),
            links: links.clone(),
        });
        links
    }

    /// `offset` の定義などを、`R` の要求でサーバーに尋ねる。
    fn ask_places<R>(&self, text: &Rope, offset: usize) -> Definition
    where
        R: 'static
            + Request<Params = GotoDefinitionParams, Result = Option<GotoDefinitionResponse>>,
    {
        let request = self.server.request::<R>(&GotoDefinitionParams {
            text_document_position_params: self.position_params(text, offset),
            work_done_progress_params: WorkDoneProgressParams::default(),
            partial_result_params: PartialResultParams::default(),
        });
        let text = text.clone();
        let encoding = self.encoding;
        let uri = self.uri.clone();
        async move {
            let links = match request.await.map_err(Arc::new)? {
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

/// 並べた `items` の初めのほうの続きを尋ね、届いた順に `resolved` に入れる。`received` は、
/// 受け取ったままの候補（サーバーには、エディタの位置に直す前のものを返す）。
async fn resolve(
    requester: &Requester,
    received: &[CompletionItem],
    items: &[CompletionItem],
    resolved: &mut [Option<CompletionItem>],
) {
    let mut answers: FuturesUnordered<_> = items
        .iter()
        .take(resolved.len())
        .enumerate()
        // `data` は、続きを尋ねるときにサーバーが使うもの。なければ、続きもない。
        .filter(|(_, item)| item.data.is_some() && item.additional_text_edits.is_none())
        .filter_map(|(ix, item)| {
            let original = received
                .iter()
                .find(|original| original.label == item.label && original.data == item.data)?;
            let answer = requester.request::<ResolveCompletionItem>(original);
            Some(answer.map(move |answer| (ix, answer)))
        })
        .collect();
    while let Some((ix, answer)) = answers.next().await {
        resolved[ix] = answer.ok();
    }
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

    use super::{completion_to_editor, link_to_editor};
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

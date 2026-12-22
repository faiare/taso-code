//! 1 つのファイルを見せている、すべての言語サーバーの答えをまとめる。
//!
//! エディタの補完・ホバー・定義の受け口は 1 つずつしかないので、サーバーごとの
//! [`DocumentProvider`] をここで束ねる。

use std::future::Future;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use futures::StreamExt as _;
use futures::future::join_all;
use futures::stream::FuturesUnordered;
use gpui_kit::component::input::{CompletionProvider, DefinitionProvider, HoverProvider, Rope};
use gpui_kit::{App, AppContext as _, Task, Window};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, Hover, LocationLink, ShowDocumentParams,
};

use super::position::Encoding;
use super::providers::DocumentProvider;

pub struct CombinedProvider {
    providers: Vec<Rc<DocumentProvider>>,
}

impl CombinedProvider {
    pub fn new(providers: Vec<Rc<DocumentProvider>>) -> Self {
        Self { providers }
    }

    /// 開こうとしている定義の位置の数え方（その定義を答えたサーバーのもの）。
    pub fn encoding_of(&self, target: &ShowDocumentParams) -> Encoding {
        self.providers
            .iter()
            .find(|provider| provider.defined(target))
            .or(self.providers.first())
            .map_or(Encoding::Utf16, |provider| provider.encoding)
    }
}

/// 最初に届いた、中身のある（`found`）答え。残りの要求は捨てて取りやめる。
/// どれにも中身がなければ、失敗していない答えを優先して返す。
async fn first_found<T>(
    requests: impl IntoIterator<Item = impl Future<Output = Result<T>>>,
    found: impl Fn(&T) -> bool,
) -> Result<T> {
    let mut answers: FuturesUnordered<_> = requests.into_iter().collect();
    let mut fallback = Err(anyhow!("言語サーバーがありません"));
    while let Some(answer) = answers.next().await {
        match answer {
            Ok(answer) if found(&answer) => return Ok(answer),
            Ok(answer) => fallback = Ok(answer),
            Err(error) if fallback.is_err() => fallback = Err(error),
            Err(_) => {}
        }
    }
    fallback
}

/// すべてのサーバーの候補を、サーバーの順に並べる。答えたサーバーがなければ失敗を返す。
fn merge_completions(answers: Vec<Result<CompletionResponse>>) -> Result<CompletionResponse> {
    let mut items: Vec<CompletionItem> = Vec::new();
    let mut answered = false;
    let mut failure = None;
    for answer in answers {
        match answer {
            Ok(CompletionResponse::Array(more)) => {
                answered = true;
                items.extend(more);
            }
            Ok(CompletionResponse::List(list)) => {
                answered = true;
                items.extend(list.items);
            }
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    match failure {
        Some(error) if !answered => Err(error),
        _ => Ok(CompletionResponse::Array(items)),
    }
}

impl CompletionProvider for CombinedProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        // ほかのサーバーのための文字では尋ねない。
        let requests: Vec<_> = self
            .providers
            .iter()
            .filter(|provider| provider.wants(&trigger))
            .map(|provider| provider.completions(text, offset, trigger.clone(), window, cx))
            .collect();
        cx.background_spawn(async move { merge_completions(join_all(requests).await) })
    }

    fn is_completion_trigger(&self, offset: usize, new_text: &str, cx: &mut App) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.is_completion_trigger(offset, new_text, cx))
    }
}

impl HoverProvider for CombinedProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let requests: Vec<_> = self
            .providers
            .iter()
            .map(|provider| provider.hover(text, offset, window, cx))
            .collect();
        cx.background_spawn(first_found(requests, Option::is_some))
    }
}

impl DefinitionProvider for CombinedProvider {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let requests: Vec<_> = self
            .providers
            .iter()
            .map(|provider| provider.definitions(text, offset, window, cx))
            .collect();
        cx.background_spawn(first_found(requests, |links: &Vec<_>| !links.is_empty()))
    }
}

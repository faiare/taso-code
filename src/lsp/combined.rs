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

#[cfg(test)]
mod tests {
    use anyhow::{Result, anyhow};
    use futures::FutureExt as _;
    use futures::executor::block_on;
    use futures::future::{pending, ready};
    use lsp_types::{CompletionItem, CompletionList, CompletionResponse};

    use super::{first_found, merge_completions};

    fn found(answers: Vec<Result<Option<u8>>>) -> Result<Option<u8>> {
        block_on(first_found(answers.into_iter().map(ready), Option::is_some))
    }

    #[test]
    fn an_answer_with_content_does_not_wait_for_the_other_servers() {
        let requests = [
            pending::<Result<Option<u8>>>().boxed(),
            ready(Ok(Some(1))).boxed(),
        ];
        // 残りを待つと、ここで終わらない（`now_or_never` は `None` を返す）。
        let answer = first_found(requests, Option::is_some).now_or_never();
        assert_eq!(answer.unwrap().unwrap(), Some(1));
    }

    #[test]
    fn an_answer_with_content_wins_over_empty_answers_and_failures() {
        let answer = found(vec![Ok(None), Err(anyhow!("失敗")), Ok(Some(2))]);
        assert_eq!(answer.unwrap(), Some(2));
    }

    #[test]
    fn an_empty_answer_wins_over_a_failure_in_either_order() {
        assert_eq!(found(vec![Ok(None), Err(anyhow!("失敗"))]).unwrap(), None);
        assert_eq!(found(vec![Err(anyhow!("失敗")), Ok(None)]).unwrap(), None);
    }

    #[test]
    fn it_fails_when_every_server_fails_or_there_is_none() {
        assert!(found(vec![Err(anyhow!("a")), Err(anyhow!("b"))]).is_err());
        assert!(found(Vec::new()).is_err());
    }

    fn items(labels: &[&str]) -> Vec<CompletionItem> {
        labels
            .iter()
            .map(|label| CompletionItem {
                label: (*label).into(),
                ..Default::default()
            })
            .collect()
    }

    fn labels(answer: Result<CompletionResponse>) -> Vec<String> {
        let Ok(CompletionResponse::Array(items)) = answer else {
            panic!("{answer:?}");
        };
        items.into_iter().map(|item| item.label).collect()
    }

    #[test]
    fn completions_are_listed_in_the_order_of_the_servers() {
        let merged = merge_completions(vec![
            Ok(CompletionResponse::List(CompletionList {
                is_incomplete: true,
                items: items(&["b", "a"]),
            })),
            Ok(CompletionResponse::Array(items(&["c", "a"]))),
        ]);
        assert_eq!(labels(merged), ["b", "a", "c", "a"]);
    }

    #[test]
    fn a_failure_of_one_server_is_ignored() {
        let merged = merge_completions(vec![
            Err(anyhow!("失敗")),
            Ok(CompletionResponse::Array(items(&["a"]))),
        ]);
        assert_eq!(labels(merged), ["a"]);

        // 答えたサーバーに候補がなくても、失敗にはしない。
        let merged = merge_completions(vec![
            Ok(CompletionResponse::Array(Vec::new())),
            Err(anyhow!("失敗")),
        ]);
        assert_eq!(labels(merged), [] as [String; 0]);
    }

    #[test]
    fn completions_fail_only_when_every_server_fails() {
        let merged = merge_completions(vec![Err(anyhow!("first")), Err(anyhow!("second"))]);
        assert_eq!(merged.unwrap_err().to_string(), "first");
        // 尋ねるサーバーがなければ、候補がないだけ。
        assert_eq!(labels(merge_completions(Vec::new())), [] as [String; 0]);
    }
}

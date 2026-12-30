//! 1 つのファイルを見せている、すべての言語サーバーの答えをまとめる。
//!
//! エディタの補完・ホバーの受け口は 1 つずつしかないので、サーバーごとの [`DocumentProvider`] を
//! ここで束ねる。定義は、準備を待つので [`super::definitions`] が束ねる。

use std::collections::HashSet;
use std::future::Future;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use futures::StreamExt as _;
use futures::future::join_all;
use futures::stream::FuturesUnordered;
use gpui_kit::component::input::{CompletionProvider, HoverProvider, Rope};
use gpui_kit::{App, AppContext as _, Task, Window};
use lsp_types::{CompletionContext, CompletionItem, CompletionResponse, Hover, ShowDocumentParams};

use super::completion_items::arrange;
use super::position::Encoding;
use super::providers::DocumentProvider;
use crate::debugger::ValueHover;
use crate::dependencies::VersionCompletions;
use crate::localization::tr;

pub struct CombinedProvider {
    providers: Vec<Rc<DocumentProvider>>,
    /// 依存を書くファイルの、版の補完。
    versions: Option<VersionCompletions>,
    /// デバッグで止まっている間の、変数の値。
    values: Option<ValueHover>,
}

impl CombinedProvider {
    pub fn new(
        providers: Vec<Rc<DocumentProvider>>,
        versions: Option<VersionCompletions>,
        values: Option<ValueHover>,
    ) -> Self {
        Self {
            providers,
            versions,
            values,
        }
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
pub async fn first_found<T>(
    requests: impl IntoIterator<Item = impl Future<Output = Result<T>>>,
    found: impl Fn(&T) -> bool,
) -> Result<T> {
    let mut answers: FuturesUnordered<_> = requests.into_iter().collect();
    let mut fallback = Err(anyhow!(tr!(
        "言語サーバーがありません",
        "No language server",
        "언어 서버가 없습니다"
    )));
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

/// 候補の指す名前。Blade のディレクティブを、php-taso-lsp は `foreach`、Laravel LSP は
/// `@foreach(...)` と答えるので、揃えて比べる。
fn name(label: &str) -> &str {
    let label = label.strip_prefix('@').unwrap_or(label);
    label.split_once('(').map_or(label, |(name, _)| name)
}

/// すべてのサーバーの候補を、サーバーの順に並べる。前のサーバーと同じ名前の候補は、後のものを
/// 除く（ルートの名前などは、php-taso-lsp と Laravel LSP の両方が答える）。答えたサーバーが
/// なければ失敗を返す。
fn merge_completions(answers: Vec<Result<Vec<CompletionItem>>>) -> Result<Vec<CompletionItem>> {
    let mut items: Vec<CompletionItem> = Vec::new();
    let mut answered = false;
    let mut failure = None;
    for answer in answers {
        match answer {
            Ok(more) => {
                answered = true;
                // 1 つのサーバーの中の同じ名前（別の名前空間のクラスなど）は、別のものなので残す。
                let known: HashSet<String> = items
                    .iter()
                    .map(|item| name(&item.label).to_owned())
                    .collect();
                items.extend(
                    more.into_iter()
                        .filter(|item| !known.contains(name(&item.label))),
                );
            }
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    match failure {
        Some(error) if !answered => Err(error),
        _ => Ok(items),
    }
}

/// 版の候補を先に置き、同じものを除いたサーバーの候補を続ける。
fn versions_first(versions: Vec<CompletionItem>, more: Vec<CompletionItem>) -> Vec<CompletionItem> {
    let known: HashSet<String> = versions
        .iter()
        .map(|item| name(&item.label).trim_matches('"').to_owned())
        .collect();
    let mut items = versions;
    items.extend(
        more.into_iter()
            .filter(|item| !known.contains(name(&item.label).trim_matches('"'))),
    );
    items
}

impl CompletionProvider for CombinedProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        // ほかのサーバーのための文字では尋ねない。
        let asked: Vec<_> = self
            .providers
            .iter()
            .filter_map(|provider| {
                let context = provider.completion_context(text, offset, trigger.trigger_kind)?;
                Some((provider.clone(), context))
            })
            .collect();
        let versions = self
            .versions
            .as_ref()
            .map(|versions| versions.completions(text, offset, trigger.trigger_kind, cx));
        let text = text.clone();
        cx.spawn(async move |cx| {
            // エディタは、編集を知らせ終える前にここを呼ぶ。更新が終わってから尋ねて、打った文字
            // （`didChange`）を先にサーバーに届ける。
            let executor = cx.background_executor().clone();
            let requests: Vec<_> = asked
                .into_iter()
                .map(|(provider, context)| {
                    provider.completions(&text, offset, context, executor.clone())
                })
                .collect();
            let answer = cx.background_spawn(async move {
                let items = merge_completions(join_all(requests).await)?;
                anyhow::Ok(arrange(items, &text, offset))
            });
            let versions = match versions {
                Some(versions) => versions.await,
                None => Vec::new(),
            };
            let items = match answer.await {
                Ok(items) => versions_first(versions, items),
                Err(error) if versions.is_empty() => return Err(error),
                Err(_) => versions,
            };
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.starts_completion(new_text))
            || self.versions.is_some() && VersionCompletions::starts_completion(new_text)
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
        let value = self
            .values
            .as_ref()
            .map(|values| values.hover(text, offset, window, cx));
        cx.background_spawn(async move {
            if let Some(value) = value
                && let Ok(Some(value)) = value.await
            {
                return Ok(Some(value));
            }
            first_found(requests, Option::is_some).await
        })
    }
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, anyhow};
    use futures::FutureExt as _;
    use futures::executor::block_on;
    use futures::future::{pending, ready};
    use lsp_types::CompletionItem;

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

    fn labels(answer: Result<Vec<CompletionItem>>) -> Vec<String> {
        let Ok(items) = answer else {
            panic!("{answer:?}");
        };
        items.into_iter().map(|item| item.label).collect()
    }

    #[test]
    fn completions_are_listed_in_the_order_of_the_servers() {
        let merged = merge_completions(vec![Ok(items(&["b", "a"])), Ok(items(&["c", "a"]))]);
        assert_eq!(labels(merged), ["b", "a", "c"]);
    }

    #[test]
    fn a_later_candidate_of_the_same_name_is_dropped_despite_the_at_and_the_arguments() {
        let merged = merge_completions(vec![
            Ok(items(&["foreach", "@auth", "route"])),
            Ok(items(&[
                "@foreach(...)",
                "auth",
                "route('home')",
                "@forelse(...)",
                "for",
            ])),
        ]);
        // 残るのは、前のサーバーのもの。
        assert_eq!(
            labels(merged),
            ["foreach", "@auth", "route", "@forelse(...)", "for"]
        );
    }

    #[test]
    fn candidates_of_the_same_name_from_one_server_are_all_kept() {
        let same = ["User", "User", "@if", "if(...)"];
        let merged = merge_completions(vec![Ok(items(&same))]);
        assert_eq!(labels(merged), same);
        let merged = merge_completions(vec![Ok(Vec::new()), Ok(items(&same))]);
        assert_eq!(labels(merged), same);
    }

    #[test]
    fn a_failure_of_one_server_is_ignored() {
        let merged = merge_completions(vec![Err(anyhow!("失敗")), Ok(items(&["a"]))]);
        assert_eq!(labels(merged), ["a"]);

        // 答えたサーバーに候補がなくても、失敗にはしない。
        let merged = merge_completions(vec![Ok(Vec::new()), Err(anyhow!("失敗"))]);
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

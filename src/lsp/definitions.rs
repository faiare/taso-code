//! 定義の問い合わせ。サーバーの準備ができるまで答えを待つ。
//!
//! 起動・初期化の間は尋ねる相手がなく、プロジェクトを読み込んでいる間のサーバーは、実在する
//! 定義も「ない」と答える。そのまま返すと移動の操作が黙って捨てられるので、準備が進むたびに
//! 尋ね直す。待つのをやめるとき（カーソルが動いたなど）は、部品が Future を捨てる。

use std::rc::Rc;

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui_kit::component::input::{DefinitionProvider, EditorState, Rope};
use gpui_kit::{App, Task, WeakEntity, Window};
use lsp_types::LocationLink;

use super::LanguageServers;
use super::client::ContentModified;
use super::combined::first_found;
use super::providers::{Definition, DocumentProvider};

/// [`ContentModified`] が続くときに、尋ね直す回数。
const RETRIES: usize = 3;

/// 1 つのファイルの、定義の受け口。サーバーが起動する前からエディタに付けておく。
pub struct DefinitionSource {
    pub servers: WeakEntity<LanguageServers>,
    pub editor: WeakEntity<EditorState>,
}

/// いま使えるサーバーに尋ねた定義。
pub struct Asked {
    requests: Vec<Definition>,
    /// 準備の終わっていないサーバーがあれば、その状態が変わると終わる。
    changed: Option<oneshot::Receiver<()>>,
}

impl Asked {
    pub fn new(
        providers: impl Iterator<Item = Rc<DocumentProvider>>,
        text: &Rope,
        offset: usize,
        changed: Option<oneshot::Receiver<()>>,
    ) -> Self {
        Self {
            requests: providers
                .map(|provider| provider.definition(text, offset))
                .collect(),
            changed,
        }
    }
}

impl DefinitionSource {
    fn ask(&self, text: &Rope, offset: usize, cx: &mut App) -> Option<Asked> {
        let editor = self.editor.entity_id();
        self.servers
            .update(cx, |servers, _| {
                servers.ask_definition(editor, text, offset)
            })
            .ok()
            .flatten()
    }
}

impl DefinitionProvider for DefinitionSource {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let mut asked = self.ask(text, offset, cx);
        let text = text.clone();
        let source = Self {
            servers: self.servers.clone(),
            editor: self.editor.clone(),
        };
        cx.spawn(async move |cx| {
            let mut retries = RETRIES;
            while let Some(Asked { requests, changed }) = asked {
                let requests = requests.into_iter().map(|links| async {
                    links.await.map_err(|error| {
                        if error.is::<ContentModified>() {
                            ContentModified.into()
                        } else {
                            anyhow!("{error:#}")
                        }
                    })
                });
                let answer = first_found(requests, |links: &Vec<_>| !links.is_empty()).await;
                match &answer {
                    Ok(links) if !links.is_empty() => return answer,
                    Err(error) if error.is::<ContentModified>() && retries > 0 => retries -= 1,
                    _ => match changed {
                        // 知らせる側は、送らずに捨てる。
                        Some(changed) => {
                            changed.await.ok();
                        }
                        None => return answer,
                    },
                }
                asked = cx.update(|cx| source.ask(&text, offset, cx));
            }
            // 待っている間に、ファイルかプロジェクトが閉じた。
            Ok(Vec::new())
        })
    }
}

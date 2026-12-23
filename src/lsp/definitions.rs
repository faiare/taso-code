//! 定義の問い合わせ。サーバーの準備ができるまで答えを待つ。
//!
//! 起動・初期化の間は尋ねる相手がなく、プロジェクトを読み込んでいる間のサーバーは、実在する
//! 定義も「ない」と答える。そのまま返すと移動の操作が黙って捨てられるので、準備が進むたびに
//! 尋ね直す。どこにもなければ、最後に補助のサーバー（Phpactor）に尋ねる。待つのをやめるとき
//! （カーソルが動いたなど）は、部品が Future を捨てる。

use std::cell::RefCell;
use std::path::PathBuf;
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
use super::{intelephense, uri};

/// [`ContentModified`] が続くときに、尋ね直す回数。
const RETRIES: usize = 3;

/// 1 つのファイルの、定義の受け口。サーバーが起動する前からエディタに付けておく。
pub struct DefinitionSource {
    pub servers: WeakEntity<LanguageServers>,
    pub editor: WeakEntity<EditorState>,
    /// ダウンロードしたサーバーを置くディレクトリ。スタブもこの下にある。
    pub servers_dir: Option<PathBuf>,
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

    fn ask_backup(&self, text: &Rope, offset: usize, cx: &mut App) -> Option<Asked> {
        let editor = self.editor.entity_id();
        self.servers
            .update(cx, |servers, cx| {
                servers.ask_backup_definition(editor, text, offset, cx)
            })
            .ok()
            .flatten()
    }

    /// 本物のコードではなく、Intelephense に渡した Model のスタブだけを指す答えか。
    fn is_provisional(&self, links: &[LocationLink]) -> bool {
        self.servers_dir.as_deref().is_some_and(|dir| {
            !links.is_empty()
                && links.iter().all(|link| {
                    uri::to_path(&link.target_uri)
                        .is_some_and(|path| intelephense::is_model_stub(&path, dir))
                })
        })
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
            servers_dir: self.servers_dir.clone(),
        };
        cx.spawn(async move |cx| {
            let mut retries = RETRIES;
            // 補助のサーバーに尋ねている間の、ほかのサーバーの答え。
            let mut primary = None;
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
                let asks_backup = primary.is_some();
                // スタブだけを指す答えでは、ほかのサーバーの答えを待つのをやめない。
                let stub = RefCell::new(None);
                let mut answer = first_found(requests, |links: &Vec<_>| {
                    if !asks_backup && source.is_provisional(links) {
                        *stub.borrow_mut() = Some(links.clone());
                        return false;
                    }
                    !links.is_empty()
                })
                .await;
                let stub = stub.into_inner();
                match &answer {
                    Ok(links)
                        if !links.is_empty() && (asks_backup || !source.is_provisional(links)) =>
                    {
                        return answer;
                    }
                    Err(error) if error.is::<ContentModified>() && retries > 0 => retries -= 1,
                    _ => {
                        if let Some(changed) = changed {
                            // 知らせる側は、送らずに捨てる。
                            changed.await.ok();
                        } else if let Some(primary) = primary {
                            return primary;
                        } else {
                            if let Some(stub) = stub {
                                answer = Ok(stub);
                            }
                            asked = cx.update(|cx| source.ask_backup(&text, offset, cx));
                            if asked.is_none() {
                                return answer;
                            }
                            primary = Some(answer);
                            continue;
                        }
                    }
                }
                asked = cx.update(|cx| {
                    if primary.is_some() {
                        source.ask_backup(&text, offset, cx)
                    } else {
                        source.ask(&text, offset, cx)
                    }
                });
            }
            // 補助のサーバーが使えなくなった。
            if let Some(primary) = primary {
                return primary;
            }
            // 待っている間に、ファイルかプロジェクトが閉じた。
            Ok(Vec::new())
        })
    }
}

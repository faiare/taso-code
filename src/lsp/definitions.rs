//! 定義・実装・型定義の問い合わせ。サーバーの準備ができるまで答えを待つ。
//!
//! 起動・初期化の間は尋ねる相手がなく、プロジェクトを読み込んでいる間のサーバーは、実在する
//! 定義も「ない」と答える。そのまま返すと移動の操作が黙って捨てられるので、準備が進むたびに
//! 尋ね直す。待つのをやめるとき（カーソルが動いたなど）は、待つ側が Future を捨てる。

use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Result, anyhow};
use futures::channel::oneshot;
use gpui_kit::component::input::{DefinitionProvider, EditorState, Rope};
use gpui_kit::{App, AsyncApp, Context, Entity, Task, WeakEntity, Window};
use lsp_types::{LocationLink, Position, Range, Uri};

use super::client::ContentModified;
use super::combined::first_found;
use super::position::Encoding;
use super::providers::{Definition, DocumentProvider};
use super::{LanguageServers, LanguageServersEvent, uri};
use crate::localization::tr;

/// [`ContentModified`] が続くときに、尋ね直す回数。
const RETRIES: usize = 3;

/// 名前から移動する先。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goto {
    Definition,
    Implementation,
    TypeDefinition,
}

/// 移動する先の候補。
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    /// 移ったときに選ぶ範囲。列は `encoding` で数える。
    pub range: Range,
    pub encoding: Encoding,
}

/// 1 つのファイルの、定義の受け口。サーバーが起動する前からエディタに付けておく。
#[derive(Clone)]
pub struct DefinitionSource {
    pub servers: WeakEntity<LanguageServers>,
    pub editor: WeakEntity<EditorState>,
}

/// いま使えるサーバーに尋ねた定義など。
pub struct Asked {
    /// 答えの位置の数え方と、答え。
    requests: Vec<(Encoding, Definition)>,
    /// 使えるサーバーはあるが、どれもこの移動に対応していない。
    unsupported: bool,
    /// 準備の終わっていないサーバーがあれば、その状態が変わると終わる。
    changed: Option<oneshot::Receiver<()>>,
}

/// 最初に届いた、中身のある答え。
struct Found {
    links: Vec<LocationLink>,
    encoding: Encoding,
}

impl Asked {
    /// `providers` は、使えるサーバーと、`goto` に対応しているか。
    pub fn new(
        goto: Goto,
        providers: Vec<(Rc<DocumentProvider>, bool)>,
        text: &Rope,
        offset: usize,
        changed: Option<oneshot::Receiver<()>>,
    ) -> Self {
        Self {
            unsupported: !providers.is_empty() && providers.iter().all(|(_, supports)| !supports),
            requests: providers
                .into_iter()
                .filter(|(_, supports)| *supports)
                .map(|(provider, _)| (provider.encoding, provider.places(goto, text, offset)))
                .collect(),
            changed,
        }
    }
}

impl DefinitionSource {
    fn ask(&self, goto: Goto, text: &Rope, offset: usize, cx: &mut App) -> Option<Asked> {
        let editor = self.editor.entity_id();
        self.servers
            .update(cx, |servers, cx| {
                servers.ask_places(editor, goto, text, offset, cx)
            })
            .ok()
            .flatten()
    }

    /// `asked` の答えを待つ。見つからなければ、サーバーの準備が進むたびに尋ね直す。
    async fn find(
        self,
        goto: Goto,
        mut asked: Option<Asked>,
        text: Rope,
        offset: usize,
        cx: &mut AsyncApp,
    ) -> Result<Found> {
        let mut retries = RETRIES;
        while let Some(Asked {
            requests,
            unsupported,
            changed,
        }) = asked
        {
            if unsupported && changed.is_none() {
                return Err(anyhow!(unsupported_reason(goto)));
            }
            let requests = requests.into_iter().map(|(encoding, links)| async move {
                match links.await {
                    Ok(links) => Ok(Found { links, encoding }),
                    Err(error) if error.is::<ContentModified>() => Err(ContentModified.into()),
                    Err(error) => Err(anyhow!("{error:#}")),
                }
            });
            let answer = first_found(requests, |found: &Found| !found.links.is_empty()).await;
            match &answer {
                Ok(found) if !found.links.is_empty() => return answer,
                Err(error) if error.is::<ContentModified>() && retries > 0 => retries -= 1,
                _ => match changed {
                    // 知らせる側は、送らずに捨てる。
                    Some(changed) => {
                        changed.await.ok();
                    }
                    None => return answer,
                },
            }
            asked = cx.update(|cx| self.ask(goto, &text, offset, cx));
        }
        // 待っている間に、ファイルかプロジェクトが閉じた。
        Ok(Found {
            links: Vec::new(),
            encoding: Encoding::Utf32,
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
        let asked = self.ask(Goto::Definition, text, offset, cx);
        let (source, text) = (self.clone(), text.clone());
        cx.spawn(async move |cx| {
            let found = source
                .find(Goto::Definition, asked, text, offset, cx)
                .await?;
            Ok(found.links)
        })
    }
}

fn unsupported_reason(goto: Goto) -> &'static str {
    match goto {
        Goto::Definition => tr!(
            "このファイルの言語サーバーは、宣言への移動に対応していません",
            "The language server for this file can't go to declarations",
            "이 파일의 언어 서버는 선언으로 이동을 지원하지 않습니다"
        ),
        Goto::Implementation => tr!(
            "このファイルの言語サーバーは、実装への移動に対応していません",
            "The language server for this file can't go to implementations",
            "이 파일의 언어 서버는 구현으로 이동을 지원하지 않습니다"
        ),
        Goto::TypeDefinition => tr!(
            "このファイルの言語サーバーは、型定義への移動に対応していません",
            "The language server for this file can't go to type definitions",
            "이 파일의 언어 서버는 타입 정의로 이동을 지원하지 않습니다"
        ),
    }
}

/// 答えを、同じ場所を除いて並べる。`own` のファイルの中の位置は、もうエディタの単位になっている。
fn places(found: Found, own: &Uri) -> Vec<Place> {
    let mut places = Vec::new();
    for link in found.links {
        let Some(path) = uri::to_path(&link.target_uri) else {
            continue;
        };
        let place = Place {
            path,
            range: link.target_selection_range,
            encoding: if link.target_uri == *own {
                Encoding::Utf32
            } else {
                found.encoding
            },
        };
        if !places.contains(&place) {
            places.push(place);
        }
    }
    places
}

impl LanguageServers {
    /// `editor` のカーソルの位置の名前の、`goto` の候補を尋ねる。準備中のサーバーは待つ。尋ねる
    /// サーバーがなければ、答えは理由のエラーになる。
    pub fn find_places(
        &self,
        goto: Goto,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<Place>>> {
        let Some(document) = self
            .documents
            .iter()
            .find(|document| document.editor == *editor && !document.views.is_empty())
        else {
            return Task::ready(Err(anyhow!(tr!(
                "このファイルに対応する言語サーバーがありません",
                "No language server supports this file",
                "이 파일을 지원하는 언어 서버가 없습니다"
            ))));
        };
        let own = document.uri.clone();
        let state = editor.read(cx);
        let (text, offset) = (state.text().clone(), state.cursor());
        let source = DefinitionSource {
            servers: cx.weak_entity(),
            editor: editor.downgrade(),
        };
        cx.spawn(async move |_, cx| {
            let asked = cx.update(|cx| source.ask(goto, &text, offset, cx));
            let found = source.find(goto, asked, text, offset, cx).await?;
            Ok(places(found, &own))
        })
    }

    /// `editor` のファイルから `place` へ移る。定義へ移動と同じく、戻れるように知らせる。
    pub fn open_place(
        &mut self,
        place: Place,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let is_own = self
            .documents
            .iter()
            .any(|document| document.editor == *editor && document.path == place.path);
        if is_own {
            Self::move_within(editor.clone(), place.range, cx);
        } else {
            Self::open_location(place.path, place.range.start, place.encoding, cx);
        }
    }

    /// サーバーの答えた、ほかのファイルの場所を開くよう知らせる。
    pub(super) fn open_location(
        path: PathBuf,
        position: Position,
        encoding: Encoding,
        cx: &mut Context<Self>,
    ) {
        cx.emit(LanguageServersEvent::OpenLocation {
            // Laravel LSP は、Inertia のページのディレクトリを小文字に直したパスも答える。
            path: uri::with_disk_case(path),
            position,
            encoding,
        });
    }
}

#[cfg(test)]
mod tests {
    use lsp_types::{LocationLink, Position, Range};

    use super::{Encoding, Found, places};

    #[test]
    fn places_drop_duplicates_and_what_is_not_a_file() {
        let range = |line| Range::new(Position::new(line, 1), Position::new(line, 2));
        let link = |uri: &str, line| LocationLink {
            origin_selection_range: None,
            target_uri: uri.parse().unwrap(),
            target_range: range(line),
            target_selection_range: range(line),
        };
        let found = Found {
            links: vec![
                link("file:///a.ts", 1),
                link("untitled:b.ts", 1),
                link("file:///b.ts", 1),
                link("file:///a.ts", 1),
                link("file:///a.ts", 2),
            ],
            encoding: Encoding::Utf16,
        };
        let listed: Vec<_> = places(found, &"file:///a.ts".parse().unwrap())
            .into_iter()
            .map(|place| {
                let path = place.path.display().to_string();
                (path, place.range.start.line, place.encoding)
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("/a.ts".to_owned(), 1, Encoding::Utf32),
                ("/b.ts".to_owned(), 1, Encoding::Utf16),
                ("/a.ts".to_owned(), 2, Encoding::Utf32),
            ]
        );
    }
}

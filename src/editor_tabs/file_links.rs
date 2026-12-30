//! Compose のファイルと Dockerfile の中のパスから、そのファイルへ移動する。
//!
//! 操作と見た目は、言語サーバーの定義へ移動と同じ。⌘ を押して乗せたときの下線は、部品の定義の
//! 受け口（[`DefinitionProvider`]）に答えて出す。移動は、部品では開けないもの（ディレクトリなど）が
//! あるので、[`GoToDefinition`] を部品より先に受けて行う。

use std::future::Future;
use std::ops::Range as ByteRange;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::component::input::{
    DefinitionProvider, EditorState, GoToDefinition, Rope, RopeExt as _,
};
use gpui_kit::{App, AppContext as _, Context, Entity, Focusable as _, Task, Window};
use lsp_types::{LocationLink, Range};

use super::code_assist::CodeAssist;
use super::latest::{Answer, Latest};
use super::{Arrival, EditorTabs, EditorTabsEvent, OpenFile, Tenure};
use crate::app_data::home_dir;
use crate::assist::AssistLanguage;
use crate::docker_paths::{Destination, DockerFile, Reference};
use crate::localization::{tr, tr_format};
use crate::lsp::completion_items;
use crate::notifications::Notice;
use crate::welcome::display_path;

/// 言語サーバーを使わずに、エディタに付けた受け口。
#[derive(Clone)]
pub(super) enum Links {
    Paths(Rc<FileLinks>),
    Code(Rc<CodeAssist>),
}

/// 1 つのファイルの、パスを指す所。
pub(super) struct FileLinks {
    file: Arc<DockerFile>,
    references: Latest<Rope, Vec<Reference>>,
}

impl FileLinks {
    fn references(&self, text: &Rope, cx: &App) -> Answer<Vec<Reference>> {
        self.references.get(text.clone(), || {
            let file = self.file.clone();
            let source = text.clone();
            cx.background_spawn(async move { Arc::new(file.references(&source.to_string())) })
        })
    }

    /// `offset` にあるパスと、その指す先。
    fn at(
        &self,
        text: &Rope,
        offset: usize,
        cx: &App,
    ) -> impl Future<Output = Option<(Reference, Destination)>> + use<> {
        let references = self.references(text, cx);
        let file = self.file.clone();
        let executor = cx.background_executor().clone();
        async move {
            let references = references.await;
            // 終わりに置いたカーソルでも、移動できるようにする。
            let reference = references
                .iter()
                .find(|reference| (reference.range.start..=reference.range.end).contains(&offset))?
                .clone();
            let destination = executor
                .spawn({
                    let reference = reference.clone();
                    async move { file.locate(&reference) }
                })
                .await;
            Some((reference, destination))
        }
    }
}

/// 部品の、定義の受け口。
struct Underline(Rc<FileLinks>);

impl DefinitionProvider for Underline {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let found = self.0.at(text, offset, cx);
        let text = text.clone();
        cx.spawn(async move |_| {
            let Some((reference, destination)) = found.await else {
                return Ok(Vec::new());
            };
            // 移動できない所には、下線を引かない。
            if matches!(destination, Destination::Missing(_)) {
                return Ok(Vec::new());
            }
            underline(&text, &reference.range)
        })
    }
}

/// `written` に下線を引かせる答え。移動は [`EditorTabs::follow_link`] が行うので、行き先は使われない。
pub(super) fn underline(text: &Rope, written: &ByteRange<usize>) -> Result<Vec<LocationLink>> {
    let written = Range::new(
        text.offset_to_position(written.start),
        text.offset_to_position(written.end),
    );
    Ok(vec![LocationLink {
        origin_selection_range: Some(written),
        target_uri: "file:///".parse()?,
        target_range: Range::default(),
        target_selection_range: Range::default(),
    }])
}

impl OpenFile {
    /// パスか種類が変わったので、受け口を外す。
    fn remove_links(&mut self, cx: &mut App) {
        if self.links.take().is_some() {
            self.state.update(cx, |state, cx| {
                let lsp = state.lsp_mut();
                lsp.completion_provider = None;
                lsp.definition_provider = None;
                lsp.show_document = None;
                cx.notify();
            });
        }
    }
}

impl EditorTabs {
    /// `state` のファイルのパスか種類が変わったので、受け口を付け直す。
    pub(super) fn refresh_links(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if let Some(file) = self.file_of(state) {
            file.remove_links(cx);
        }
        Self::connect_links(state.clone(), cx);
    }

    /// `state` のファイルが、パスか名前を自分でたどれるものなら、受け口を付ける。
    ///
    /// 開いたことや変化を [`EditorTabsEvent`] で知らせた後に呼ぶ。言語サーバーは、その知らせを
    /// 受けて自分の受け口を外すので、付けるのはそれより後にする。
    pub(super) fn connect_links(state: Entity<EditorState>, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                let root = this.root.clone();
                let Some(file) = this.file_of(&state) else {
                    return;
                };
                file.remove_links(cx);
                if file.light {
                    return;
                }
                let links = if let Some(language) = AssistLanguage::of(file.language) {
                    Links::Code(Rc::new(CodeAssist::new(language)))
                } else if let Some(docker) =
                    DockerFile::new(&file.path, file.language, root.as_deref())
                {
                    Links::Paths(Rc::new(FileLinks {
                        file: Arc::new(docker),
                        references: Latest::default(),
                    }))
                } else {
                    return;
                };
                file.links = Some(Box::new(links.clone()));
                state.update(cx, |state, cx| {
                    let lsp = state.lsp_mut();
                    match links {
                        Links::Paths(links) => {
                            lsp.definition_provider = Some(Rc::new(Underline(links)));
                        }
                        Links::Code(assist) => {
                            lsp.set_completion_highlighter(Rc::new(completion_items::highlight));
                            lsp.completion_provider = Some(assist.clone());
                            lsp.definition_provider = Some(assist);
                        }
                    }
                    // 部品が自分で移動しようとしても（⇧⌘ クリック）、本文の先頭へ移さない。
                    lsp.show_document = Some(Rc::new(|_, _, _| true));
                    cx.notify();
                });
            })
            .ok();
        });
    }

    /// 前面のファイルの、カーソルの位置のパスか名前が指すものへ移動する。
    pub(super) fn follow_link(
        &mut self,
        _: &GoToDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((state, links)) = self
            .active_file()
            .and_then(|file| Some((file.state.clone(), file.links.as_deref()?.clone())))
        else {
            return;
        };
        cx.stop_propagation();
        let editor = state.read(cx);
        let text = editor.text().clone();
        let offset = editor.cursor();
        match links {
            Links::Paths(links) => {
                let found = links.at(&text, offset, cx);
                self.follow(&state, found, window, cx, move |this, found, window, cx| {
                    let (reference, destination) = found;
                    let written = text.slice(reference.range).to_string();
                    this.arrive_at_link(&written, destination, window, cx);
                });
            }
            Links::Code(assist) => {
                let found = Self::locate(&state, &assist, offset, cx);
                self.follow(&state, found, window, cx, Self::arrive_at_definition);
            }
        }
    }

    /// 移動する先が `found` で見つかったら、`arrive` で移る。待っている間にカーソルか本文か
    /// フォーカスが変われば、取りやめる。
    pub(super) fn follow<T: 'static>(
        &mut self,
        state: &Entity<EditorState>,
        found: impl Future<Output = Option<T>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        arrive: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let focus = state.focus_handle(cx);
        focus.focus(window, cx);
        let editor = state.read(cx);
        let text = editor.text().clone();
        let offset = editor.cursor();
        let state = state.clone();
        self.following = Some(cx.spawn_in(window, async move |this, cx| {
            let Some(found) = found.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let editor = state.read(cx);
                let unchanged = editor.cursor() == offset && *editor.text() == text;
                if unchanged && focus.is_focused(window) {
                    arrive(this, found, window, cx);
                }
            })
            .ok();
        }));
    }

    fn arrive_at_link(
        &mut self,
        written: &str,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            Destination::File(path) => {
                if let Some(from) = self.current_place(cx) {
                    self.history.record(from);
                }
                self.keep_active(cx);
                self.arrive(path, Arrival::Front, true, Tenure::Tentative, window, cx);
                cx.notify();
            }
            Destination::Show(location) => cx.emit(EditorTabsEvent::ShowPath(location)),
            Destination::Missing(tried) => {
                let home = home_dir();
                let places: Vec<_> = tried
                    .iter()
                    .map(|path| display_path(path, home.as_deref()))
                    .collect();
                let places = places.join(tr!("、", ", ", ", "));
                cx.emit(
                    Notice::warning(tr_format!(
                        "探した場所：{places}",
                        "Looked for: {places}",
                        "찾은 위치: {places}"
                    ))
                    .title(tr_format!(
                        "{written} が見つかりません",
                        "Couldn't find {written}",
                        "{written}을(를) 찾을 수 없습니다"
                    )),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::TestAppContext;
    use lsp_types::Position;

    use super::super::tests::{active_editor, open_file, setup};
    use super::*;

    /// 下線を引く範囲。引かなければ `None`。
    async fn underlined(
        cx: &mut TestAppContext,
        handle: gpui_kit::AnyWindowHandle,
        editor: &Entity<EditorState>,
        offset: usize,
    ) -> Option<Range> {
        let asked = cx
            .update_window(handle, |_, window, cx| {
                let editor = editor.read(cx);
                let text = editor.text().clone();
                let provider = editor.lsp().definition_provider.clone().unwrap();
                provider.definitions(&text, offset, window, cx)
            })
            .unwrap();
        asked.await.unwrap().first()?.origin_selection_range
    }

    #[gpui_kit::test]
    async fn only_paths_that_exist_are_underlined_as_a_whole(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("app-1")).unwrap();
        let path = dir.path().join("compose.yaml");
        let source = "# あ\nservices: {a: {build: ./app-1, env_file: gone.env}}\n";
        fs::write(&path, source).unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        let editor = active_editor(cx, &tabs);

        let at = |written: &str| source.find(written).unwrap();
        let expected = Range::new(Position::new(1, 22), Position::new(1, 29));
        for offset in [at("./app-1"), at("app-1") + 4, at(", env")] {
            let range = underlined(cx, handle, &editor, offset).await;
            assert_eq!(range, Some(expected), "{offset}");
        }
        for offset in [at("services"), at("gone.env") + 2] {
            assert_eq!(underlined(cx, handle, &editor, offset).await, None);
        }
    }
}

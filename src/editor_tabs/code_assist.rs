//! 言語サーバーのない言語の、組み込みの補完と定義へ移動（[`crate::assist`]）を、エディタにつなぐ。

use std::collections::HashMap;
use std::fs;
use std::future::Future;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use anyhow::Result;
use gpui_kit::component::input::{
    CompletionProvider, DefinitionProvider, EditorState, Rope, RopeExt as _,
};
use gpui_kit::{App, AppContext as _, Context, Entity, Task, Window};
use lsp_types::{
    CompletionContext, CompletionResponse, CompletionTriggerKind, LocationLink, Position,
};

use super::file_links::underline;
use super::latest::{Answer, Latest};
use super::{EditorTabs, Tenure};
use crate::app_data::home_dir;
use crate::assist::AssistLanguage;
use crate::assist::completion::completions;
use crate::assist::definition::{
    Target, TypeFile, choose, is_named_after, target, type_in, word_at,
};
use crate::assist::outline::Outline;
use crate::document::LIGHT_BYTES;
use crate::localization::{tr, tr_format};
use crate::lsp::completion_items::{is_word, word_before};
use crate::notifications::Notice;
use crate::welcome::display_path;

/// 同じ名前のファイルのうち、中を読むものの数の上限。
const MAX_READ: usize = 100;
/// 絞れなかったときに、知らせに出すファイルの数の上限。
const MAX_SHOWN: usize = 5;

/// プロジェクトのファイルを調べる。プロジェクトのディレクトリからのパスを返す。
pub type ListFiles = Box<dyn Fn(&mut App) -> Task<Vec<String>>>;

/// 組み込みで扱う、1 つのファイル。
pub(super) struct CodeAssist {
    language: AssistLanguage,
    outline: Latest<Rope, Outline>,
    target: Latest<(Range<usize>, Rope), Option<Target>>,
}

/// 移動する先。
pub(super) enum Destination {
    Here(Position),
    File(TypeFile),
    /// 1 つに絞れなかった。
    Ambiguous(String, Vec<PathBuf>),
    Missing(String),
}

impl CodeAssist {
    pub(super) fn new(language: AssistLanguage) -> Self {
        Self {
            language,
            outline: Latest::default(),
            target: Latest::default(),
        }
    }

    fn outline(&self, text: &Rope, cx: &App) -> Answer<Outline> {
        self.outline.get(text.clone(), || {
            let text = text.clone();
            let language = self.language;
            cx.background_spawn(async move { Arc::new(Outline::read(&text.to_string(), language)) })
        })
    }

    /// `word` の指す先。ほかのファイルは探さない。
    fn target(&self, text: &Rope, word: Range<usize>, cx: &App) -> Answer<Option<Target>> {
        self.target.get((word.clone(), text.clone()), || {
            let outline = self.outline(text, cx);
            let text = text.clone();
            let language = self.language;
            cx.background_spawn(async move {
                let outline = outline.await;
                Arc::new(target(&text.to_string(), &word, &outline, language))
            })
        })
    }
}

impl CompletionProvider for CodeAssist {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        // 数を打っている間は、読まない。
        if word_before(text, offset).starts_with(char::is_numeric) {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        }
        let invoked = trigger.trigger_kind == CompletionTriggerKind::INVOKED;
        // 本文が変わったので、前の本文と、その答えは要らない。
        self.outline.forget();
        self.target.forget();
        let text = text.clone();
        let language = self.language;
        cx.background_spawn(async move {
            let source = text.to_string();
            let items = completions(&source, &text, offset, language, invoked);
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.ends_with('.') || !new_text.is_empty() && new_text.chars().all(is_word)
    }
}

impl DefinitionProvider for CodeAssist {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let Some(word) = word_at(text, offset) else {
            return Task::ready(Ok(Vec::new()));
        };
        let found = self.target(text, word.clone(), cx);
        let text = text.clone();
        cx.spawn(async move |_| {
            let is_linked = match &*found.await {
                // 宣言の名前そのものからは、移る先がない。
                Some(Target::Here(range)) => *range != word,
                Some(Target::Elsewhere { in_library, .. }) => !in_library,
                None => false,
            };
            if is_linked {
                underline(&text, &word)
            } else {
                Ok(Vec::new())
            }
        })
    }
}

/// `files` のうち `name` と同じ名前のものを読み、`own` のファイルから指しうる宣言を返す。
/// `open` は、開いているファイルの本文（未保存の変更を含む）。
fn find_type(
    files: impl IntoIterator<Item = PathBuf>,
    open: &HashMap<PathBuf, Rope>,
    name: &str,
    in_library: bool,
    own: &Path,
    outline: &Outline,
    language: AssistLanguage,
) -> Vec<TypeFile> {
    let found = files
        .into_iter()
        .filter(|path| path != own && is_named_after(path, name, language))
        .take(MAX_READ)
        .filter_map(|path| {
            let source = match open.get(&path) {
                Some(text) => text.to_string(),
                None => read(&path)?,
            };
            type_in(path, &source, name, language)
        })
        .collect();
    choose(found, name, in_library, own, outline, language)
}

/// `path` の中身。大きいものと、ふつうのファイルでないものは読まない。
fn read(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let is_readable = metadata.is_file() && metadata.len() <= LIGHT_BYTES as u64;
    is_readable.then(|| fs::read_to_string(path).ok())?
}

/// `path` と同じディレクトリにあるもの。
fn siblings(path: &Path) -> Vec<PathBuf> {
    let entries = path.parent().and_then(|dir| fs::read_dir(dir).ok());
    entries
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect()
}

impl EditorTabs {
    /// 型の宣言を探すときに、`list` でプロジェクトのファイルを調べる。渡さなければ、
    /// 開いているファイルと同じディレクトリだけを探す。
    pub fn find_types_in(&mut self, list: ListFiles) {
        self.list_files = Some(list);
    }

    /// `state` の `offset` にある名前の、移動する先。
    pub(super) fn locate(
        state: &Entity<EditorState>,
        assist: &Rc<CodeAssist>,
        offset: usize,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Option<Destination>> + use<> {
        let text = state.read(cx).text().clone();
        let asked = word_at(&text, offset).map(|word| {
            let target = assist.target(&text, word.clone(), cx);
            (word, target, assist.outline(&text, cx))
        });
        let language = assist.language;
        let state = state.clone();
        cx.spawn(async move |this, cx| {
            let (word, target, outline) = asked?;
            let (name, in_library) = match (*target.await).clone()? {
                Target::Here(range) if range == word => return None,
                Target::Here(range) => {
                    return Some(Destination::Here(text.offset_to_position(range.start)));
                }
                Target::Elsewhere { name, in_library } => (name, in_library),
            };
            let outline = outline.await;
            let (own, root, listed, open) = this
                .update(cx, |this, cx| {
                    let own = this.file_of(&state)?.path.clone();
                    let open: HashMap<_, _> = this
                        .editors()
                        .map(|(path, editor)| (path.to_path_buf(), editor.read(cx).text().clone()))
                        .collect();
                    let listed = this.list_files.as_ref().map(|list| list(cx));
                    Some((own, this.root.clone(), listed, open))
                })
                .ok()??;
            let listed = match (root, listed) {
                (Some(root), Some(listed)) => Some((root, listed.await)),
                _ => None,
            };
            let mut found = cx
                .background_spawn({
                    let name = name.clone();
                    async move {
                        let files: Box<dyn Iterator<Item = PathBuf>> = match listed {
                            Some((root, files)) => {
                                Box::new(files.into_iter().map(move |file| root.join(file)))
                            }
                            None => Box::new(siblings(&own).into_iter()),
                        };
                        find_type(files, &open, &name, in_library, &own, &outline, language)
                    }
                })
                .await;
            match found.len() {
                0 if in_library => None,
                0 => Some(Destination::Missing(name)),
                1 => found.pop().map(Destination::File),
                _ => {
                    let mut paths: Vec<_> = found.into_iter().map(|it| it.path).collect();
                    paths.sort();
                    Some(Destination::Ambiguous(name, paths))
                }
            }
        })
    }

    pub(super) fn arrive_at_definition(
        &mut self,
        destination: Destination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            Destination::Here(position) => self.go_to(position, window, cx),
            Destination::File(TypeFile { path, position, .. }) => {
                self.keep_active(cx);
                let placement = Box::new(move |_: &Rope| position);
                self.jump_to(path, placement, Tenure::Tentative, window, cx);
            }
            Destination::Ambiguous(name, paths) => {
                let home = home_dir();
                let mut places: Vec<_> = paths
                    .iter()
                    .take(MAX_SHOWN)
                    .map(|path| {
                        let inside = self
                            .root
                            .as_deref()
                            .and_then(|root| path.strip_prefix(root).ok());
                        inside.map_or_else(
                            || display_path(path, home.as_deref()),
                            |path| path.display().to_string(),
                        )
                    })
                    .collect();
                if paths.len() > MAX_SHOWN {
                    places.push("…".to_owned());
                }
                let places = places.join("\n");
                cx.emit(Notice::info(places).title(tr_format!(
                    "{name} の宣言が複数あり、1 つに絞れません",
                    "{name} is declared in more than one file",
                    "{name}의 선언이 여러 파일에 있어 하나로 좁힐 수 없습니다"
                )));
            }
            Destination::Missing(name) => {
                let message = if self.list_files.is_some() {
                    tr!(
                        "型と同じ名前のファイルを、プロジェクトの中で探しました",
                        "Looked in the project for a file with the same name as the type",
                        "프로젝트에서 유형과 이름이 같은 파일을 찾아보았습니다"
                    )
                } else {
                    tr!(
                        "型と同じ名前のファイルを、同じディレクトリの中で探しました",
                        "Looked in the same directory for a file with the same name as the type",
                        "같은 디렉터리에서 유형과 이름이 같은 파일을 찾아보았습니다"
                    )
                };
                cx.emit(Notice::warning(message).title(tr_format!(
                    "{name} の宣言が見つかりません",
                    "Couldn't find the declaration of {name}",
                    "{name}의 선언을 찾을 수 없습니다"
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests;

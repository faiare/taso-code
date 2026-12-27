//! 定義へ移動する先を決める。

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::component::input::{Rope, RopeExt as _};
use lsp_types::Position;

use super::AssistLanguage;
use super::outline::{Declaration, DeclarationKind, Import, Outline, Place, place_at};
use super::vocabulary;
use crate::languages::language_for;
use crate::lsp::completion_items::is_word;

/// 名前の指す先。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// このファイルの中の、宣言の名前。
    Here(Range<usize>),
    /// このファイルにない型。
    Elsewhere {
        name: String,
        /// そのまま使える標準ライブラリの型と同じ名前か。
        in_library: bool,
    },
}

/// 型を宣言しているファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeFile {
    pub path: PathBuf,
    pub package: Option<String>,
    /// 宣言の名前の始まり。
    pub position: Position,
}

/// `offset` にあるか、そこで終わる語。
pub fn word_at(text: &Rope, offset: usize) -> Option<Range<usize>> {
    let len = |chars: &mut dyn Iterator<Item = char>| -> usize {
        chars
            .take_while(|ch| is_word(*ch))
            .map(char::len_utf8)
            .sum()
    };
    let start = offset - len(&mut text.chars_at(offset).reversed());
    let end = offset + len(&mut text.chars_at(offset));
    (start < end).then_some(start..end)
}

/// `source` の `word` にある名前の指す先。
pub fn target(
    source: &str,
    word: &Range<usize>,
    outline: &Outline,
    language: AssistLanguage,
) -> Option<Target> {
    if let Some(found) = nearest(&outline.definitions(source, word.start), word.start) {
        return Some(Target::Here(found));
    }
    let name = &source[word.clone()];
    if !may_be_elsewhere(name, &place_at(source, word.end, language)) {
        return None;
    }
    let in_library = vocabulary::library(language).any(|known| {
        known.name == name && vocabulary::import_edit(language, source, outline, &known).is_none()
    });
    Some(Target::Elsewhere {
        name: name.to_owned(),
        in_library,
    })
}

/// 多重定義のうち、`offset` にいちばん近いもの。
fn nearest(definitions: &[&Declaration], offset: usize) -> Option<Range<usize>> {
    definitions
        .iter()
        .map(|declaration| declaration.range.clone())
        .min_by_key(|range| range.start.abs_diff(offset))
}

/// ほかのファイルの型を指しうる名前か。`foo.Bar` の `Bar` は、`foo` が分からないので探さない。
fn may_be_elsewhere(name: &str, place: &Place) -> bool {
    // 大文字と小文字のない文字の名前もある。
    name.starts_with(|ch: char| ch.is_alphabetic() && !ch.is_lowercase())
        && matches!(place, Place::Name | Place::Import)
}

/// `path` が、`language` の型 `name` と同じ名前のファイルか。
pub fn is_named_after(path: &Path, name: &str, language: AssistLanguage) -> bool {
    path.file_stem().is_some_and(|stem| stem == name)
        && AssistLanguage::of(language_for(path)) == Some(language)
}

/// `source` の `path` が型 `name` を宣言していれば、その場所。
pub fn type_in(
    path: PathBuf,
    source: &str,
    name: &str,
    language: AssistLanguage,
) -> Option<TypeFile> {
    let outline = Outline::read(source, language);
    let declaration = outline
        .declarations
        .iter()
        .find(|it| it.kind == DeclarationKind::Type && it.name == name)?;
    Some(TypeFile {
        path,
        position: Rope::from(source).offset_to_position(declaration.range.start),
        package: outline.package,
    })
}

/// `name` を宣言している `found` のうち、`outline` のファイル `own` から指しうるもの。
pub fn choose(
    found: Vec<TypeFile>,
    name: &str,
    in_library: bool,
    own: &Path,
    outline: &Outline,
    language: AssistLanguage,
) -> Vec<TypeFile> {
    let explicit: Vec<&str> = match language {
        // `using` が指すのは、型でなく名前空間。
        AssistLanguage::CSharp => Vec::new(),
        AssistLanguage::Java | AssistLanguage::Kotlin => outline
            .imports
            .iter()
            .filter_map(|import| import.path.rsplit_once('.'))
            .filter(|(_, imported)| *imported == name)
            .map(|(package, _)| package)
            .collect(),
    };
    let found = if explicit.is_empty() {
        let mut packages = visible_packages(outline, language).into_iter();
        match packages.find(|package| found.iter().any(|it| package.contains(&it.package()))) {
            Some(package) => retain(found, |it| package.contains(&it.package())),
            None if in_library => Vec::new(),
            None => found,
        }
    } else {
        retain(found, |it| explicit.contains(&it.package()))
    };
    let beside = |it: &TypeFile| it.path.parent() == own.parent();
    if found.len() > 1 && found.iter().any(beside) {
        return retain(found, beside);
    }
    found
}

fn retain(mut found: Vec<TypeFile>, keep: impl Fn(&TypeFile) -> bool) -> Vec<TypeFile> {
    found.retain(keep);
    found
}

impl TypeFile {
    fn package(&self) -> &str {
        self.package.as_deref().unwrap_or_default()
    }
}

/// `import` を書かずに型を指せるパッケージを、優先する順に並べたもの。同じ優先度のものはまとめる。
fn visible_packages(outline: &Outline, language: AssistLanguage) -> Vec<Vec<&str>> {
    let own = outline.package.as_deref().unwrap_or_default();
    let mut packages = vec![vec![own]];
    let imported = |import: &'_ Import| -> Option<usize> {
        match language {
            AssistLanguage::CSharp => Some(import.path.len()),
            AssistLanguage::Java | AssistLanguage::Kotlin => {
                import.path.strip_suffix(".*").map(str::len)
            }
        }
    };
    if language == AssistLanguage::CSharp {
        // 外側の名前空間の型も、そのまま指せる。
        let outer = own.rmatch_indices('.').map(|(end, _)| vec![&own[..end]]);
        packages.extend(outer);
    }
    packages.push(
        outline
            .imports
            .iter()
            .filter_map(|import| Some(&import.path[..imported(import)?]))
            .collect(),
    );
    packages
}

#[cfg(test)]
mod tests;

//! 補完の候補を作る。

use std::collections::HashSet;

use gpui_kit::component::input::Rope;
use lsp_types::{CompletionItem, CompletionItemKind, InsertTextFormat, TextEdit};
use serde_json::Value;

use super::AssistLanguage;
use super::outline::{Declaration, DeclarationKind, Outline, Place, place_at};
use super::vocabulary::{self, LibraryKind, LibraryName, StaticMember};
use crate::lsp::calls::{call, escaped};
use crate::lsp::completion_items::{arrange, is_word, with_edit, without_snippet, word_before};

/// 出しうる候補。
#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    name: String,
    kind: CompletionItemKind,
    /// 呼び出すものなら、引数があるか。
    takes_arguments: Option<bool>,
    /// 標準ライブラリの名前。確定すると、要る `import` も足す。
    library: Option<LibraryName>,
}

impl Candidate {
    fn new(name: &str, kind: CompletionItemKind) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            takes_arguments: None,
            library: None,
        }
    }

    fn of_library(name: &str, kind: LibraryKind) -> Self {
        let (kind, takes_arguments) = match kind {
            LibraryKind::Type => (CompletionItemKind::CLASS, None),
            LibraryKind::Function { takes_arguments } => {
                (CompletionItemKind::FUNCTION, Some(takes_arguments))
            }
            LibraryKind::Property => (CompletionItemKind::PROPERTY, None),
        };
        Self {
            takes_arguments,
            ..Self::new(name, kind)
        }
    }
}

/// `offset` に入りうる候補を、確定するとそのまま入る形にして返す。`invoked` は、利用者が求めたか。
/// 打っただけなら、語がまだないときは、型の名前と `.` の後でしか出さない。
pub fn completions(
    source: &str,
    text: &Rope,
    offset: usize,
    outline: &Outline,
    language: AssistLanguage,
    invoked: bool,
) -> Vec<CompletionItem> {
    let candidates = match place_at(source, offset, language) {
        Place::Nothing | Place::Import | Place::Member { qualifier: None } => return Vec::new(),
        Place::Member {
            qualifier: Some(qualifier),
        } => members(
            &qualifier,
            &outline.visible_at(offset),
            outline,
            &vocabulary::library(language).collect::<Vec<_>>(),
            vocabulary::static_members(language, &qualifier),
        ),
        Place::Name if !invoked && word_before(text, offset).is_empty() => return Vec::new(),
        Place::Name => names(
            &outline.visible_at(offset),
            outline,
            vocabulary::keywords(language),
            &vocabulary::library(language).collect::<Vec<_>>(),
            offset,
        ),
    };
    arranged(&candidates, source, text, offset, language, |name| {
        vocabulary::import_edit(language, source, outline, name)
    })
}

/// ファイルの宣言・キーワード・標準ライブラリの順の候補。`visible` は、その場で見える宣言。
fn names(
    visible: &[&Declaration],
    outline: &Outline,
    keywords: impl Iterator<Item = &'static str>,
    library: &[LibraryName],
    offset: usize,
) -> Vec<Candidate> {
    let mut known = HashSet::new();
    let declared = visible
        .iter()
        // 打ちかけの語そのものを、宣言と読み違えていることがある。
        .filter(|declaration| !touches(declaration, offset))
        .map(|declaration| declared(declaration, outline));
    let mut candidates: Vec<_> = declared
        .chain(keywords.map(|word| Candidate::new(word, CompletionItemKind::KEYWORD)))
        .filter(|candidate| known.insert(candidate.name.clone()))
        .collect();
    candidates.extend(
        library
            .iter()
            .filter(|name| !known.contains(name.name) && !is_taken(name.name, outline, library))
            .map(|name| Candidate {
                library: Some(*name),
                ..Candidate::of_library(name.name, name.kind)
            }),
    );
    candidates
}

fn touches(declaration: &Declaration, offset: usize) -> bool {
    (declaration.range.start..=declaration.range.end).contains(&offset)
}

fn declared(declaration: &Declaration, outline: &Outline) -> Candidate {
    let name = &declaration.name;
    let same_name = || {
        outline
            .declarations
            .iter()
            .filter(|other| other.name == *name)
    };
    let kind = match declaration.kind {
        // コンストラクターは、型の名前として入れる（`Foo x` とも書く）。
        DeclarationKind::Function if same_name().any(|it| it.kind == DeclarationKind::Type) => {
            CompletionItemKind::CLASS
        }
        DeclarationKind::Function => CompletionItemKind::FUNCTION,
        DeclarationKind::Type => CompletionItemKind::CLASS,
        DeclarationKind::TypeParameter => CompletionItemKind::TYPE_PARAMETER,
        DeclarationKind::Property => CompletionItemKind::PROPERTY,
        DeclarationKind::EnumMember => CompletionItemKind::ENUM_MEMBER,
        DeclarationKind::Parameter | DeclarationKind::Variable => CompletionItemKind::VARIABLE,
    };
    Candidate {
        // 多重定義のどれかに引数があれば、括弧の中から書けるようにする。
        takes_arguments: (kind == CompletionItemKind::FUNCTION).then(|| {
            same_name().any(|it| it.kind == DeclarationKind::Function && it.takes_arguments)
        }),
        ..Candidate::new(name, kind)
    }
}

/// 標準ライブラリの型 `qualifier` の、静的なメンバー。同じ名前の別のものを指すなら空。
fn members(
    qualifier: &str,
    visible: &[&Declaration],
    outline: &Outline,
    library: &[LibraryName],
    members: impl Iterator<Item = StaticMember>,
) -> Vec<Candidate> {
    if visible.iter().any(|it| it.name == qualifier) || is_taken(qualifier, outline, library) {
        return Vec::new();
    }
    members
        .map(|member| Candidate::of_library(member.name, member.kind))
        .collect()
}

/// `name` が、標準ライブラリでない同じ名前のものとして `import` されているか。
fn is_taken(name: &str, outline: &Outline, library: &[LibraryName]) -> bool {
    outline
        .imports
        .iter()
        .filter_map(|import| import.path.rsplit_once('.'))
        .any(|(package, imported)| {
            imported == name
                && !library
                    .iter()
                    .any(|known| known.name == name && known.package == package)
        })
}

/// 打ちかけの語に合う候補だけを並べ、入れる文字と `import` を付ける。
fn arranged(
    candidates: &[Candidate],
    source: &str,
    text: &Rope,
    offset: usize,
    language: AssistLanguage,
    import: impl Fn(&LibraryName) -> Option<TextEdit>,
) -> Vec<CompletionItem> {
    let start = offset - word_before(text, offset).len();
    let callable = can_call(&source[..start], &source[offset..], language);
    let items = candidates
        .iter()
        .enumerate()
        .map(|(ix, candidate)| {
            let mut item = CompletionItem {
                label: candidate.name.clone(),
                kind: Some(candidate.kind),
                detail: candidate
                    .library
                    .map(|name| name.package.to_owned())
                    .filter(|package| !package.is_empty()),
                // 並べた後に、元の候補を引く。
                data: Some(Value::from(ix)),
                ..CompletionItem::default()
            };
            if candidate.takes_arguments.is_some() && callable {
                item.insert_text = Some(call(&escaped(&candidate.name), candidate.takes_arguments));
                item.insert_text_format = Some(InsertTextFormat::SNIPPET);
            }
            with_edit(item, text, offset)
        })
        .collect();
    arrange(items, text, offset)
        .into_iter()
        .map(|mut item| {
            let library = item
                .data
                .take()
                .and_then(|ix| usize::try_from(ix.as_u64()?).ok())
                .and_then(|ix| candidates[ix].library);
            item.additional_text_edits = library
                .and_then(|name| import(&name))
                .map(|edit| vec![edit]);
            without_snippet(item, text)
        })
        .collect()
}

/// 関数の名前の後に `()` を足してよいか。`before` は打ちかけの語より前、`after` はカーソルより後ろ。
fn can_call(before: &str, after: &str, language: AssistLanguage) -> bool {
    let next = after.trim_start_matches(' ');
    let is_called = next.starts_with('(')
        || after.starts_with(is_word)
        || after.starts_with('<')
        // 最後の引数のラムダ。
        || (language == AssistLanguage::Kotlin && next.starts_with('{'));
    // メソッド参照と、名前だけを書く `nameof(…)`。
    let is_named = before.ends_with("::")
        || (language == AssistLanguage::CSharp && before.trim_end().ends_with("nameof("));
    !is_called && !is_named
}

#[cfg(test)]
mod tests;

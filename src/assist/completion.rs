//! 補完の候補を作る。

use std::collections::HashSet;

use gpui_kit::component::input::Rope;
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, InsertTextFormat, TextEdit,
};

use super::AssistLanguage;
use super::outline::{Declaration, DeclarationKind, Outline, Place, place_at};
use super::vocabulary::{self, LibraryKind, LibraryName};
use crate::lsp::calls::{call, escaped};
use crate::lsp::completion_items::{
    arrange, fits, is_word, with_edit, without_snippet, word_before,
};

/// 出しうる候補。
#[derive(Clone, Debug, PartialEq)]
struct Candidate<'a> {
    name: &'a str,
    kind: CompletionItemKind,
    /// 呼び出すものなら、その形。
    call: Option<Call>,
    /// 標準ライブラリの名前。確定すると、要る `import` も足す。
    library: Option<LibraryName>,
}

/// 関数の名前の後に入れるもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Parentheses {
        takes_arguments: bool,
    },
    /// Kotlin の `run { … }`。
    Lambda,
}

impl Call {
    fn snippet(self, name: &str) -> String {
        let name = escaped(name);
        match self {
            Self::Parentheses { takes_arguments } => call(&name, Some(takes_arguments)),
            Self::Lambda => format!("{name} {{ $0 }}"),
        }
    }
}

impl<'a> Candidate<'a> {
    fn new(name: &'a str, kind: CompletionItemKind) -> Self {
        Self {
            name,
            kind,
            call: None,
            library: None,
        }
    }

    fn of_library(name: &'a str, kind: LibraryKind) -> Self {
        let (kind, call) = match kind {
            LibraryKind::Type => (CompletionItemKind::CLASS, None),
            LibraryKind::Function { takes_arguments } => (
                CompletionItemKind::FUNCTION,
                Some(Call::Parentheses { takes_arguments }),
            ),
            LibraryKind::LambdaFunction => (CompletionItemKind::FUNCTION, Some(Call::Lambda)),
            LibraryKind::Property => (CompletionItemKind::PROPERTY, None),
        };
        Self {
            call,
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
    language: AssistLanguage,
    invoked: bool,
) -> Vec<CompletionItem> {
    let qualifier = match place_at(source, offset, language) {
        Place::Nothing | Place::Import | Place::Member { qualifier: None } => return Vec::new(),
        Place::Name if !invoked && word_before(text, offset).is_empty() => return Vec::new(),
        Place::Name => None,
        Place::Member { qualifier } => qualifier,
    };
    // 何も出さない所（コメントの中など）では、宣言まで読まない。
    let outline = Outline::read(source, language);
    suggestions(
        source,
        text,
        offset,
        qualifier.as_deref(),
        &outline,
        language,
    )
}

/// `offset` に入りうる候補。`qualifier` は、`.` の後なら、その前の名前。
fn suggestions(
    source: &str,
    text: &Rope,
    offset: usize,
    qualifier: Option<&str>,
    outline: &Outline,
    language: AssistLanguage,
) -> Vec<CompletionItem> {
    let mut visible = outline.visible_at(offset);
    let candidates = if let Some(qualifier) = qualifier {
        members(source, qualifier, &visible, outline, language)
    } else {
        // 1 件ずつの判断が重いので、打ちかけの語に合うものだけを調べる。
        let word = word_before(text, offset);
        visible.retain(|declaration| fits(&word, &declaration.name));
        let library = vocabulary::library(language).filter(|name| {
            fits(&word, name.name) && !vocabulary::is_shadowed(language, source, outline, name)
        });
        let keywords = vocabulary::keywords(language);
        names(&visible, outline, keywords, library, offset)
    };
    arranged(&candidates, source, text, offset, language, |name| {
        vocabulary::import_edit(language, source, outline, name)
    })
}

/// ファイルの宣言・キーワード・標準ライブラリの順の候補。`visible` は、その場で見える宣言、`library` は、その名前のまま使えるもの。
fn names<'a>(
    visible: &[&'a Declaration],
    outline: &Outline,
    keywords: impl Iterator<Item = &'static str>,
    library: impl Iterator<Item = LibraryName>,
    offset: usize,
) -> Vec<Candidate<'a>> {
    let mut known = HashSet::new();
    let declared = visible
        .iter()
        // 打ちかけの語そのものを、宣言と読み違えていることがある。
        .filter(|declaration| !touches(declaration, offset))
        .map(|declaration| declared(declaration, outline));
    let mut candidates: Vec<_> = declared
        .chain(keywords.map(|word| Candidate::new(word, CompletionItemKind::KEYWORD)))
        .filter(|candidate| known.insert(candidate.name))
        .collect();
    candidates.extend(
        library
            .filter(|name| !known.contains(name.name))
            .map(|name| Candidate {
                library: Some(name),
                ..Candidate::of_library(name.name, name.kind)
            }),
    );
    candidates
}

fn touches(declaration: &Declaration, offset: usize) -> bool {
    (declaration.range.start..=declaration.range.end).contains(&offset)
}

fn declared<'a>(declaration: &'a Declaration, outline: &Outline) -> Candidate<'a> {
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
        call: (kind == CompletionItemKind::FUNCTION).then(|| Call::Parentheses {
            takes_arguments: same_name()
                .any(|it| it.kind == DeclarationKind::Function && it.takes_arguments),
        }),
        ..Candidate::new(name, kind)
    }
}

/// 標準ライブラリの型 `qualifier` の、静的なメンバー。同じ名前の別のものを指すなら空。
fn members(
    source: &str,
    qualifier: &str,
    visible: &[&Declaration],
    outline: &Outline,
    language: AssistLanguage,
) -> Vec<Candidate<'static>> {
    let is_shadowed = vocabulary::library(language)
        .filter(|name| name.kind == LibraryKind::Type && name.name == qualifier)
        .any(|name| vocabulary::is_shadowed(language, source, outline, &name));
    // 型でない宣言（同じ名前の変数など）も、その場ではそちらを指す。
    if is_shadowed || visible.iter().any(|it| it.name == qualifier) {
        return Vec::new();
    }
    vocabulary::static_members(language, qualifier)
        .map(|member| Candidate::of_library(member.name, member.kind))
        .collect()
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
    let word = word_before(text, offset);
    let start = offset - word.len();
    let callable = can_call(&source[..start], &source[offset..], language);
    let items = candidates
        .iter()
        .filter(|candidate| fits(&word, candidate.name))
        .map(|candidate| {
            let library = candidate.library.as_ref();
            let item = CompletionItem {
                label: candidate.name.to_owned(),
                kind: Some(candidate.kind),
                detail: library
                    .map(|name| name.package.to_owned())
                    .filter(|package| !package.is_empty()),
                additional_text_edits: library.and_then(&import).map(|edit| vec![edit]),
                ..CompletionItem::default()
            };
            // 置き換える範囲は、名前だけで決める。`max($0)` で決めると、手前に書いた `max(` まで含む。
            let mut item = with_edit(item, text, offset);
            if let Some(call) = candidate.call.filter(|_| callable)
                && let Some(CompletionTextEdit::Edit(edit)) = &mut item.text_edit
            {
                edit.new_text = call.snippet(candidate.name);
                item.insert_text_format = Some(InsertTextFormat::SNIPPET);
            }
            item
        })
        .collect();
    arrange(items, text, offset)
        .into_iter()
        .map(|item| without_snippet(item, text))
        .collect()
}

/// 関数の名前の後に `()` か `{ }` を足してよいか。`before` は打ちかけの語より前、`after` はカーソルより後ろ。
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

//! 言語のキーワードと、標準ライブラリのよく使う名前。

use lsp_types::TextEdit;

use super::AssistLanguage;
use super::outline::Outline;

/// 標準ライブラリの型か、最上位の関数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LibraryName {
    pub name: &'static str,
    /// `java.util`・`System.Collections.Generic`。
    pub package: &'static str,
    pub kind: LibraryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryKind {
    Type,
    Function { takes_arguments: bool },
    Property,
}

/// 型の、静的なメンバー（`Math.max`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticMember {
    pub name: &'static str,
    pub kind: LibraryKind,
}

/// 言語のキーワード。
pub fn keywords(_language: AssistLanguage) -> impl Iterator<Item = &'static str> {
    std::iter::empty()
}

/// 標準ライブラリの、よく使う型と関数。
pub fn library(_language: AssistLanguage) -> impl Iterator<Item = LibraryName> {
    std::iter::empty()
}

/// 標準ライブラリの型 `type_name` の、静的なメンバー。知らない型なら空。
pub fn static_members(
    _language: AssistLanguage,
    _type_name: &str,
) -> impl Iterator<Item = StaticMember> {
    std::iter::empty()
}

/// `name` を使うのに要る `import`・`using` を足す編集。すでに使えるなら `None`。
/// 位置はエディタの単位（列は文字で数える）。
pub fn import_edit(
    _language: AssistLanguage,
    _source: &str,
    _outline: &Outline,
    _name: &LibraryName,
) -> Option<TextEdit> {
    None
}

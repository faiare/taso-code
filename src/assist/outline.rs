//! ファイルの字句から、宣言とその見える範囲を読む。
//!
//! 構文は組み立てない。位置はすべて、本文の先頭からのバイト。

use std::ops::Range;

use super::AssistLanguage;

/// 1 つのファイルから読んだこと。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outline {
    /// 書かれた順の宣言。
    pub declarations: Vec<Declaration>,
    /// `package` か `namespace` の名前。
    pub package: Option<String>,
    /// `import` か `using` の、書かれた順の並び。
    pub imports: Vec<Import>,
    /// 新しい `import` を足せる、行の先頭。
    pub import_position: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// `java.util.List`・`java.util.*`・`System.Linq`。`static` と別名は含まない。
    pub path: String,
    pub range: Range<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    pub name: String,
    /// 名前の書かれた範囲。
    pub range: Range<usize>,
    pub kind: DeclarationKind,
    /// 修飾せずに、この名前で指せる範囲。メンバーは型の本体、ローカル変数は宣言の後からブロックの終わりまで。
    pub scope: Range<usize>,
    /// 関数なら、引数があるか。
    pub takes_arguments: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeclarationKind {
    /// クラス・インターフェース・列挙・レコード・オブジェクトなど。
    Type,
    TypeParameter,
    /// メソッドとコンストラクターを含む。
    Function,
    /// フィールドとプロパティ。Kotlin の最上位の `val` も含む。
    Property,
    EnumMember,
    Parameter,
    /// ローカル変数。`for`・`catch`・ラムダの引数なども含む。
    Variable,
}

/// カーソルの位置で、何を補えるか。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// 文字列・コメント・数値の中と、新しい名前を付ける所（`class |`・`String |`）。何も補わない。
    Nothing,
    /// `Math.` のように、名前と `.` の後。`qualifier` は `.` の直前の 1 語で、式の値なら `None`。
    Member { qualifier: Option<String> },
    /// `import`・`using`・`package` の行の中。
    Import,
    /// ほかの所。
    Name,
}

impl Outline {
    pub fn read(_source: &str, _language: AssistLanguage) -> Self {
        Self::default()
    }

    /// `offset` で、修飾せずに指せる宣言。内側のものが先で、同じ名前の隠れたものは除く
    /// （多重定義の関数は 1 つにまとめる）。
    pub fn visible_at(&self, _offset: usize) -> Vec<&Declaration> {
        Vec::new()
    }

    /// `offset` にある名前の宣言。`.` の後なら、このファイルの同じ名前のメンバー。なければ空。
    /// `offset` が宣言の名前そのものなら、その宣言。多重定義はすべて返す。
    pub fn definitions(&self, _source: &str, _offset: usize) -> Vec<&Declaration> {
        Vec::new()
    }
}

/// `offset`（打ちかけの語の終わり）で、何を補えるか。
pub fn place_at(_source: &str, _offset: usize, _language: AssistLanguage) -> Place {
    Place::Name
}

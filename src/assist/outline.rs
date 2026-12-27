//! ファイルの字句から、宣言とその見える範囲を読む。
//!
//! 構文は組み立てない。位置はすべて、本文の先頭からのバイト。

mod place;
mod reader;
#[cfg(test)]
mod tests;
mod tokens;
mod words;

use std::collections::HashSet;
use std::ops::Range;

use super::AssistLanguage;

/// 1 つのファイルから読んだこと。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outline {
    /// 書かれた順の宣言。
    pub declarations: Vec<Declaration>,
    /// `package` か `namespace` の名前。
    pub package: Option<String>,
    /// `import` か `using` の、書かれた順の並び。別名を付けたものは、元の名前では使えないので入れない。
    pub imports: Vec<Import>,
    /// 新しい `import` を足せる、行の先頭。最後の行が改行で終わっていなければ、本文の終わり。
    pub import_position: usize,
    /// 文字列（中の式を除く）とコメントなどの、名前を読まない範囲。書かれた順。
    pub skipped: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// `java.util.List`・`java.util.*`・`System.Linq`。`static` は含まない。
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
    /// コンストラクターなど、修飾しないと指せないものは空。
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
    /// 時間がかかりうるので、大きなファイルではバックグラウンドで呼ぶ。
    pub fn read(source: &str, language: AssistLanguage) -> Self {
        let Some(tokens) = tokens::Tokens::read(source, language) else {
            return Self::default();
        };
        let mut outline = reader::read(&tokens);
        outline.skipped = tokens.skipped;
        outline
    }

    /// `offset` で、修飾せずに指せる宣言。内側のものが先で、同じ名前の隠れたものは除く
    /// （多重定義の関数は 1 つにまとめる。関数と変数は、互いに隠さない）。
    pub fn visible_at(&self, offset: usize) -> Vec<&Declaration> {
        let mut names = HashSet::new();
        self.in_scope(offset)
            .into_iter()
            .filter(|declaration| {
                names.insert((declaration.name.as_str(), declaration.is_function()))
            })
            .collect()
    }

    /// `offset` で見えるすべての宣言。内側のものが先。
    fn in_scope(&self, offset: usize) -> Vec<&Declaration> {
        let mut visible: Vec<_> = self
            .declarations
            .iter()
            .filter(|declaration| {
                let scope = &declaration.scope;
                scope.start < scope.end && (scope.start..=scope.end).contains(&offset)
            })
            .collect();
        visible.sort_by_key(|declaration| declaration.scope.len());
        visible
    }

    /// `offset` にある名前の宣言。`.` の後なら、このファイルの同じ名前のメンバー。なければ空。
    /// `offset` が宣言の名前そのものなら、その宣言。多重定義はすべて返す。
    pub fn definitions(&self, source: &str, offset: usize) -> Vec<&Declaration> {
        let own = self.declarations.iter().find(|declaration| {
            (declaration.range.start..=declaration.range.end).contains(&offset)
        });
        if let Some(own) = own {
            return vec![own];
        }
        let quoted = quoted_name_at(source, offset).filter(|range| {
            let name = &source[range.clone()];
            self.declarations.iter().any(|it| it.name == name)
        });
        let Some(range) = quoted.or_else(|| name_at(source, offset)) else {
            return Vec::new();
        };
        let is_import = |import: &Import| import.range.contains(&range.start);
        if self.is_skipped(range.start) || self.imports.iter().any(is_import) {
            return Vec::new();
        }
        let name = &source[range.clone()];
        let before = source[..range.start].trim_end();
        let after = source[range.end..].trim_start();
        if (before.ends_with('.') && !before.ends_with("..")) || before.ends_with("::") {
            return self.members(name, after.starts_with('('));
        }
        let mut found = self.in_scope(range.start);
        found.retain(|declaration| declaration.name == name);
        // `name(` なら関数を、ほかは関数でないものを先に選ぶ。
        let is_call = after.starts_with('(') && !ends_with_word(before, "new");
        if found
            .iter()
            .any(|declaration| declaration.is_function() == is_call)
        {
            found.retain(|declaration| declaration.is_function() == is_call);
        }
        let Some(first) = found.first().copied() else {
            return Vec::new();
        };
        found.retain(|declaration| first.is_function() && declaration.scope == first.scope);
        if found.is_empty() {
            found.push(first);
        }
        found
    }

    /// 名前が `name` のメンバー。
    fn members(&self, name: &str, is_call: bool) -> Vec<&Declaration> {
        let mut found: Vec<_> = self
            .declarations
            .iter()
            .filter(|declaration| declaration.name == name && declaration.is_member())
            .collect();
        if found
            .iter()
            .any(|declaration| declaration.is_function() == is_call)
        {
            found.retain(|declaration| declaration.is_function() == is_call);
        }
        found
    }

    fn is_skipped(&self, offset: usize) -> bool {
        let next = self.skipped.partition_point(|range| range.start <= offset);
        next > 0 && self.skipped[next - 1].contains(&offset)
    }
}

impl Declaration {
    fn is_function(&self) -> bool {
        self.kind == DeclarationKind::Function
    }

    /// `.` の後で指せるか。Kotlin のローカル関数は、見える範囲が名前の後から始まる。
    fn is_member(&self) -> bool {
        match self.kind {
            DeclarationKind::Function | DeclarationKind::Type => {
                self.scope.is_empty() || self.scope.start <= self.range.start
            }
            DeclarationKind::Property | DeclarationKind::EnumMember => true,
            DeclarationKind::TypeParameter
            | DeclarationKind::Parameter
            | DeclarationKind::Variable => false,
        }
    }
}

fn is_name_char(char: char) -> bool {
    char == '_' || char.is_alphanumeric()
}

fn ends_with_word(text: &str, word: &str) -> bool {
    text.strip_suffix(word)
        .is_some_and(|rest| !rest.ends_with(is_name_char))
}

/// `offset` を囲む、Kotlin の `` `名前` `` の範囲。
fn quoted_name_at(source: &str, offset: usize) -> Option<Range<usize>> {
    let before = source.get(..offset)?;
    let line = before.rfind('\n').map_or(0, |end| end + 1);
    let start = if before[line..].matches('`').count() % 2 == 1 {
        before.rfind('`')?
    } else {
        offset
    };
    let rest = source[start..].lines().next()?.strip_prefix('`')?;
    Some(start..start + rest.find('`')? + 2)
}

/// `offset` にある名前の範囲。C# の `@名前` は `@` を含む。
fn name_at(source: &str, offset: usize) -> Option<Range<usize>> {
    let (before, after) = (source.get(..offset)?, source.get(offset..)?);
    let start = offset
        - before
            .chars()
            .rev()
            .take_while(|char| is_name_char(*char))
            .map(char::len_utf8)
            .sum::<usize>();
    let end = offset
        + after
            .chars()
            .take_while(|char| is_name_char(*char))
            .map(char::len_utf8)
            .sum::<usize>();
    let first = source[start..end].chars().next()?;
    if first.is_numeric() {
        return None;
    }
    // `@Override` は注釈なので、C# の予約語だけ。
    let is_verbatim = source[..start].ends_with('@')
        && words::is_reserved(AssistLanguage::CSharp, &source[start..end]);
    Some(start - usize::from(is_verbatim)..end)
}

/// `offset`（打ちかけの語の終わり）で、何を補えるか。時間は `Outline::read` と同じだけかかる。
pub fn place_at(source: &str, offset: usize, language: AssistLanguage) -> Place {
    place::place_at(source, offset, language)
}

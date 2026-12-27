//! 言語のキーワードと、標準ライブラリのよく使う名前。

mod csharp;
mod imports;
mod java;
mod kotlin;
#[cfg(test)]
mod tests;

pub use imports::{import_edit, is_shadowed};

use super::AssistLanguage;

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
    /// 多重定義に引数のあるものとないものがあれば、ふだん使うほう（`LocalDate.now()`・`println(…)`）。
    Function {
        takes_arguments: bool,
    },
    /// ふつうラムダだけを渡す、Kotlin の関数（`run { … }`）。
    LambdaFunction,
    Property,
}

/// 型の、静的なメンバー（`Math.max`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticMember {
    pub name: &'static str,
    pub kind: LibraryKind,
}

/// 1 つのパッケージ（C# は名前空間）の名前。どれも空白で区切る。
struct Package {
    name: &'static str,
    types: &'static str,
    /// 型でない、最上位のもの。書き方は `member`。
    members: &'static str,
}

/// 型の静的なメンバー。書き方は `member`。
struct Statics {
    type_name: &'static str,
    members: &'static str,
}

/// `max(`（引数のある関数）・`now()`（引数のない関数）・`run{`（ラムダだけを渡す関数）・`PI`（プロパティ・定数）・`*Entry`（中の型）を読む。
fn member(written: &'static str) -> StaticMember {
    let function = |name, takes_arguments| StaticMember {
        name,
        kind: LibraryKind::Function { takes_arguments },
    };
    if let Some(name) = written.strip_suffix("()") {
        function(name, false)
    } else if let Some(name) = written.strip_suffix('(') {
        function(name, true)
    } else if let Some(name) = written.strip_suffix('{') {
        StaticMember {
            name,
            kind: LibraryKind::LambdaFunction,
        }
    } else if let Some(name) = written.strip_prefix('*') {
        StaticMember {
            name,
            kind: LibraryKind::Type,
        }
    } else {
        StaticMember {
            name: written,
            kind: LibraryKind::Property,
        }
    }
}

fn packages(language: AssistLanguage) -> &'static [Package] {
    match language {
        AssistLanguage::Java => java::PACKAGES,
        AssistLanguage::Kotlin => kotlin::PACKAGES,
        AssistLanguage::CSharp => csharp::PACKAGES,
    }
}

/// 言語のキーワード。
pub fn keywords(language: AssistLanguage) -> impl Iterator<Item = &'static str> {
    match language {
        AssistLanguage::Java => java::KEYWORDS,
        AssistLanguage::Kotlin => kotlin::KEYWORDS,
        AssistLanguage::CSharp => csharp::KEYWORDS,
    }
    .split_whitespace()
}

/// 標準ライブラリの、よく使う型と関数。
pub fn library(language: AssistLanguage) -> impl Iterator<Item = LibraryName> {
    packages(language).iter().flat_map(|package| {
        let types = package
            .types
            .split_whitespace()
            .map(|name| (name, LibraryKind::Type));
        let members = package
            .members
            .split_whitespace()
            .map(member)
            .map(|member| (member.name, member.kind));
        types.chain(members).map(|(name, kind)| LibraryName {
            name,
            package: package.name,
            kind,
        })
    })
}

/// 標準ライブラリの型 `type_name` の、静的なメンバー。知らない型なら空。
/// C# は、`string` などのキーワードでも引ける。
pub fn static_members(
    language: AssistLanguage,
    type_name: &str,
) -> impl Iterator<Item = StaticMember> + use<> {
    let find = |table: &[Statics], name: &str| {
        table
            .iter()
            .find(|statics| statics.type_name == name)
            .map(|statics| statics.members)
    };
    let members = match language {
        AssistLanguage::Java => find(java::STATICS, type_name),
        AssistLanguage::Kotlin => find(kotlin::STATICS, type_name).or_else(|| {
            is_java_type_of_kotlin(type_name)
                .then(|| find(java::STATICS, type_name))
                .flatten()
        }),
        AssistLanguage::CSharp => {
            let name = csharp::TYPE_KEYWORDS
                .iter()
                .find(|(keyword, _)| *keyword == type_name)
                .map_or(type_name, |(_, name)| name);
            find(csharp::STATICS, name)
        }
    };
    members
        .unwrap_or_default()
        .split_whitespace()
        .map(member)
        // Kotlin では `` ` `` で囲まないと書けない名前（`System.in`・`Thread.yield`）。
        .filter(move |member| {
            language != AssistLanguage::Kotlin || !matches!(member.name, "in" | "yield")
        })
}

/// Kotlin の一覧にある、Java の型か（`List` のように Kotlin に同じ名前の型があれば、そちらを指す）。
fn is_java_type_of_kotlin(type_name: &str) -> bool {
    kotlin::PACKAGES.iter().any(|package| {
        package.name.starts_with("java.")
            && package
                .types
                .split_whitespace()
                .any(|name| name == type_name)
    })
}

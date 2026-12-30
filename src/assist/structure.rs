//! 字句から読んだ宣言を、ファイルの構造の一覧にする。

use lsp_types::SymbolKind;

use super::AssistLanguage;
use super::outline::{Declaration, DeclarationKind, Outline};
use crate::file_symbols::{FileSymbol, nest};

/// `source` の型とそのメンバー。引数・型引数・ローカル変数は入れない。
pub fn symbols(source: &str, language: AssistLanguage) -> Vec<FileSymbol> {
    let declarations = Outline::read(source, language).declarations;
    let symbols = declarations
        .iter()
        .enumerate()
        .filter_map(|(ix, declaration)| {
            let kind = match declaration.kind {
                DeclarationKind::Type => SymbolKind::CLASS,
                DeclarationKind::Function => SymbolKind::METHOD,
                DeclarationKind::Property => SymbolKind::FIELD,
                DeclarationKind::EnumMember => SymbolKind::ENUM_MEMBER,
                DeclarationKind::TypeParameter
                | DeclarationKind::Parameter
                | DeclarationKind::Variable => return None,
            };
            let detail = if declaration.kind == DeclarationKind::Function {
                parameters(declaration, &declarations[ix + 1..])
            } else {
                String::new()
            };
            Some(FileSymbol {
                name: declaration.name.clone().into(),
                detail: detail.into(),
                kind,
                range: declaration.range.start..declaration.end.max(declaration.range.end),
                target: declaration.range.start,
                depth: 0,
            })
        });
    nest(symbols.collect())
}

/// 多重定義を見分けられるよう、引数の名前を並べる。`following` は、関数の後の宣言。
fn parameters(function: &Declaration, following: &[Declaration]) -> String {
    let names: Vec<_> = following
        .iter()
        .take_while(|it| {
            matches!(
                it.kind,
                DeclarationKind::Parameter | DeclarationKind::TypeParameter
            )
        })
        // 本体の中の、名前のない関数の引数は除く。
        .filter(|it| it.kind == DeclarationKind::Parameter && it.scope.end == function.end)
        .map(|it| it.name.as_str())
        .collect();
    format!("({})", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::super::AssistLanguage::{self, CSharp, Java, Kotlin};
    use super::symbols;

    /// 1 行に 1 つ、深さだけ字下げした名前と引数。
    fn listed(source: &str, language: AssistLanguage) -> Vec<String> {
        symbols(source, language)
            .iter()
            .map(|symbol| {
                assert!(source[symbol.target..].starts_with(symbol.name.as_ref()));
                let indent = "  ".repeat(symbol.depth);
                format!("{indent}{}{}", symbol.name, symbol.detail)
            })
            .collect()
    }

    #[test]
    fn java_members_are_nested_in_their_types() {
        let source = "\
package a;
class User<T> {
    private final int age = 1, size;
    User(int age) { this.age = age; }
    int add(int a, String b) { int local = a; return local; }
    int add() { return 0; }
    abstract void draw(int x);
    enum Color { RED, GREEN; int code() { return 1; } }
    interface Shape { void area(); }
}
record Point(int x, int y) {}
";
        assert_eq!(
            listed(source, Java),
            [
                "User",
                "  age",
                "  size",
                "  User(age)",
                "  add(a, b)",
                "  add()",
                "  draw(x)",
                "  Color",
                "    RED",
                "    GREEN",
                "    code()",
                "  Shape",
                "    area()",
                "Point",
                "  x",
                "  y",
            ]
        );
    }

    #[test]
    fn kotlin_top_level_functions_and_companions_are_listed() {
        let source = "\
package a
class User(val name: String, age: Int) {
    val size = 1
    fun greet(to: String) = \"hi\"
    companion object {
        fun create() = User(\"a\", 1)
    }
}
fun main() {
    val local = 1
    listOf(1).map { it -> it }
}
";
        assert_eq!(
            listed(source, Kotlin),
            [
                "User",
                "  name",
                "  size",
                "  greet(to)",
                "  create()",
                "main()",
            ]
        );
    }

    #[test]
    fn csharp_properties_and_arguments_of_inner_functions_are_told_apart() {
        let source = "\
namespace A {
    class User : IShape {
        public int Age { get; set; }
        void IShape.Draw(int x) { Run(delegate (int inner) { return inner; }); }
        void Run(Func<int, int> f) {}
    }
    enum Color { Red = 1, Green }
}
";
        assert_eq!(
            listed(source, CSharp),
            [
                "User",
                "  Age",
                "  Draw(x)",
                "  Run(f)",
                "Color",
                "  Red",
                "  Green",
            ]
        );
    }
}

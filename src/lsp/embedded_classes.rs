//! TypeScript や PHP などに書いた、CSS のクラス名の見分け方。
//!
//! html-class-taso-lsp が見つける書き方（`class="…"`・`className={…}`・`@class([…])`・`cn(…)` など）に
//! 合わせる。字句の始まりだけを探すので、コメントの中のものも拾う。間違えても、サーバーが何も答えない
//! だけで済む。

use std::sync::LazyLock;

use regex::Regex;

static OPENING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        \bclass(?:Name)?\s*=\s*[\x22'{]
        | @class\s*\(
        | (?:^|[^\w$.>:])(?:clsx|classnames|classNames|cx|cn|twMerge|twJoin|cva)\s*(?:<[^()]*>\s*)?\(
        ",
    )
    .expect("valid pattern")
});

/// クラス名を書いたファイルだけを見せる言語か。HTML・Vue・Astro・Svelte・Blade とスタイルシートは、いつも見せる。
pub fn is_host(language: &str) -> bool {
    matches!(language, "typescript" | "tsx" | "javascript" | "php")
}

/// `source` に、クラス名を書く所があるか。
pub fn is_in(source: &str) -> bool {
    OPENING.is_match(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_names_are_looked_for_only_in_typescript_javascript_and_php() {
        for language in ["typescript", "tsx", "javascript", "php"] {
            assert!(is_host(language), "{language}");
        }
        // HTML などは、中身を調べずにいつも見せる。
        for language in [
            "html", "css", "vue", "astro", "svelte", "blade", "json", "rust", "markdown", "",
        ] {
            assert!(!is_host(language), "{language}");
        }
    }

    #[test]
    fn class_attributes_and_directives_are_found() {
        for source in [
            "<p class=\"a\">",
            "<p class='a'>",
            "<p class = \"a\">",
            "<p className=\"a\" />",
            "<p className={name} />",
            "@class(['a' => true])",
            "@class (['a'])",
        ] {
            assert!(is_in(source), "{source}");
        }
    }

    #[test]
    fn calls_of_class_name_helpers_are_found() {
        for name in [
            "clsx",
            "classnames",
            "classNames",
            "cx",
            "cn",
            "twMerge",
            "twJoin",
            "cva",
        ] {
            for source in [
                format!("{name}(\"a\")"),
                format!("const a = {name}(\"a\");"),
                format!("f({name}(\"a\"))"),
                format!("const a =\n{name} (\n  \"a\"\n);"),
            ] {
                assert!(is_in(&source), "{source}");
            }
        }
        assert!(is_in("const a = cva<Props>(\"a\");"));
    }

    #[test]
    fn methods_of_the_same_name_and_longer_names_are_not_found() {
        for source in [
            "utils.cn(\"a\")",
            "$this->cn('a')",
            "Foo::cn('a')",
            "mycn(\"a\")",
            "my_cx(\"a\")",
            "$cn('a')",
            "cnx(\"a\")",
        ] {
            assert!(!is_in(source), "{source}");
        }
    }

    #[test]
    fn classes_of_the_language_and_names_without_a_call_are_not_found() {
        for source in [
            "",
            "class Foo {",
            "export class Foo extends Bar {}",
            "const a = Foo::class;",
            "import { cn } from \"./utils\";",
            "const classification = \"a\";",
        ] {
            assert!(!is_in(source), "{source}");
        }
    }
}

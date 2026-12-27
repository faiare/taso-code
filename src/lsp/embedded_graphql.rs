//! TypeScript などに埋め込んだ GraphQL の見分け方。
//!
//! gql-taso-lsp が見つける書き方（`` gql`…` ``・`` graphql(`…`) ``・`` /* GraphQL */ `…` ``・`#graphql` で
//! 始まるテンプレートなど）に合わせる。字句の始まりだけを探すので、コメントの中のものも拾う。間違えても、
//! サーバーが何も答えないだけで済む。

use std::sync::LazyLock;

use regex::Regex;

/// 埋め込みの始まり。名前の付いたグループは、中身を囲む記号。上から順に、次のもの。
///
/// - タグ（`` gql`…` ``・`` apollo.gql`…` ``・`` gql.name`…` ``・`` gql<T>`…` ``）
/// - 呼び出し。`octokit.graphql(…)` のような、ほかのものの呼び出しは、別のスキーマに送ることが多いので
///   除く。引用符の文字列は、パスなどと見分けるため、`{` のあるものだけ
/// - 印（`` /* GraphQL */ `…` `` と、`#graphql` で始まるテンプレート）
static OPENING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?x)
        \b(?:gql|graphql)(?:\.\w+)?\s*(?:<[^`]*>\s*)?(?P<tag>`)
        | (?:^|[^\w$.])(?:gql|graphql)\s*(?:<[^`]*>\s*)?\(\s*(?:
            (?P<call>`)
            | (?P<double>")\s*(?:[a-zA-Z\#][^"\n]*)?\{
            | (?P<single>')\s*(?:[a-zA-Z\#][^'\n]*)?\{
        )
        | /\*\s*(?i:graphql)\s*\*/\s*(?P<comment>`)
        | (?P<marked>`)\s*\#graphql\b
        "#,
    )
    .expect("valid pattern")
});

/// 埋め込みを調べる言語か。
pub fn is_host(language: &str) -> bool {
    matches!(language, "typescript" | "tsx" | "javascript" | "vue")
}

/// `source` に、GraphQL を埋め込んだ所があるか。
pub fn is_in(source: &str) -> bool {
    OPENING.is_match(source)
}

/// `offset`（バイト）が、埋め込んだ GraphQL の中（端を含む）か。`${…}` の中は含まない。
pub fn touches(source: &str, offset: usize) -> bool {
    OPENING
        .captures_iter(source)
        .filter_map(|found| found.iter().skip(1).flatten().next())
        .take_while(|open| open.end() <= offset)
        .any(|open| section_touches(source, open.start(), offset))
}

/// `open` にある記号から閉じる記号までの、GraphQL の部分に `offset` があるか。閉じていなければ、
/// どこまでが中身か分からないので、ないことにする。
fn section_touches(source: &str, open: usize, offset: usize) -> bool {
    let bytes = source.as_bytes();
    let quote = bytes[open];
    let mut at = open + 1;
    // `${…}` の中の、閉じていない `{` の数。
    let mut depth = 0_usize;
    let mut is_inside = false;
    while let Some(byte) = bytes.get(at) {
        // `${` と `}` の外側の端は、GraphQL に含める。
        is_inside |= at == offset && depth == 0;
        match byte {
            b'\\' => {
                is_inside |= at + 1 == offset && depth == 0;
                at += 1;
            }
            b'$' if depth == 0 && quote == b'`' && bytes.get(at + 1) == Some(&b'{') => {
                depth = 1;
                at += 1;
            }
            b'{' if depth > 0 => depth += 1,
            b'}' if depth > 0 => depth -= 1,
            b'\n' if quote != b'`' => return false,
            _ if *byte == quote && depth == 0 => return is_inside,
            _ => {}
        }
        at += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `source` の中で、最初に `needle` が始まる位置。
    fn at(source: &str, needle: &str) -> usize {
        source.find(needle).unwrap()
    }

    #[test]
    fn graphql_is_looked_for_only_in_typescript_javascript_and_vue() {
        for language in ["typescript", "tsx", "javascript", "vue"] {
            assert!(is_host(language), "{language}");
        }
        for language in [
            "graphql", "rust", "php", "blade", "html", "json", "markdown", "svelte", "",
        ] {
            assert!(!is_host(language), "{language}");
        }
    }

    #[test]
    fn tagged_templates_calls_and_comments_are_found() {
        for source in [
            "const q = gql`{ a }`;",
            "const q = graphql`{ a }`;",
            "const q = apollo.gql`{ a }`;",
            "const q = gql.name`{ a }`;",
            "const q = gql<T>`{ a }`;",
            "const q = gql<A<B>>(`{ a }`);",
            "const q = gql(`{ a }`);",
            "const q = graphql(`{ a }`);",
            "const q = gql(\n  `{ a }`,\n);",
            "gql(\"query { a }\")",
            "gql('query { a }')",
            "const q = /* GraphQL */ `{ a }`;",
            "const q = /* graphql */ `{ a }`;",
            "const q = /*GRAPHQL*/`{ a }`;",
            "const q = `#graphql\n  { a }\n`;",
            "const q = ` #graphql\n  { a }\n`;",
            "const q = `\n  #graphql\n  { a }\n`;",
        ] {
            assert!(is_in(source), "{source}");
        }
    }

    #[test]
    fn a_query_without_the_keyword_in_a_string_is_found() {
        for source in ["gql(\"{ a }\")", "gql('{ a }')"] {
            assert!(is_in(source), "{source}");
        }
    }

    #[test]
    fn imports_other_clients_and_other_templates_are_not_graphql() {
        for source in [
            "",
            "const a = 1;",
            "import { gql } from \"@apollo/client\";",
            "import { graphql } from \"graphql\";",
            "octokit.graphql(`{ viewer { login } }`)",
            "graphql(\"./schema\")",
            "const q = sql`SELECT 1`;",
            "const q = mygql`{ a }`;",
            "const q = `#graphqlx { a }`;",
        ] {
            assert!(!is_in(source), "{source}");
        }
    }

    #[test]
    fn graphql_is_touched_from_the_opening_to_the_closing_mark() {
        for (source, mark) in [
            ("const q = gql`{ a }`;", '`'),
            ("const q = gql<T>(`{ a }`);", '`'),
            ("const q = gql(\"query { a }\");", '"'),
            ("const q = gql('query { a }');", '\''),
            ("const q = /* GraphQL */ `{ a }`;", '`'),
        ] {
            let open = source.find(mark).unwrap();
            let close = source.rfind(mark).unwrap();
            for offset in 0..=source.len() {
                let is_inside = open < offset && offset <= close;
                assert_eq!(touches(source, offset), is_inside, "{source} の {offset}");
            }
        }
    }

    #[test]
    fn a_template_marked_with_a_comment_of_graphql_is_touched() {
        let source = "const q = `#graphql\n  { a }\n`;";

        assert!(touches(source, at(source, "a }")));
        assert!(!touches(source, at(source, "const")));
        assert!(!touches(source, source.len()));
    }

    #[test]
    fn interpolations_are_not_graphql() {
        let source = "gql`query { a } ${fields({ b: { c } })} { d }`";

        for inside in ["fields", "b:", "c }"] {
            assert!(!touches(source, at(source, inside)), "{inside}");
        }
        assert!(touches(source, at(source, "a }")));
        assert!(touches(source, at(source, "d }")));
    }

    #[test]
    fn an_unclosed_template_is_not_touched() {
        for source in [
            "const q = gql`{ a ",
            "const q = gql`{ a ${b} ",
            "const q = gql`{ a ${b`",
            "gql(\"query { a ",
        ] {
            assert!(!touches(source, at(source, "a ")), "{source}");
        }
    }

    #[test]
    fn the_second_embedding_is_touched_and_the_code_between_is_not() {
        let source = "const a = gql`{ first }`;\nconst between = 1;\nconst b = gql`{ second }`;\n";

        assert!(touches(source, at(source, "first")));
        assert!(!touches(source, at(source, "between")));
        assert!(touches(source, at(source, "second")));
    }

    #[test]
    fn an_escaped_backtick_does_not_close_the_template() {
        let source = "gql`\"\"\" \\` \"\"\" { a }` + b";

        assert!(touches(source, at(source, "a }")));
        assert!(!touches(source, at(source, "+ b")));
    }

    #[test]
    fn multibyte_text_is_read_without_panicking() {
        let source =
            "// 日本語😀\nconst q = gql`# 説明😀\n{ a(name: \"あ\") \\あ ${値} }`; // 終\n";

        for offset in 0..=source.len() {
            touches(source, offset);
        }
        assert!(is_in(source));
        assert!(touches(source, at(source, "説明")));
        assert!(touches(source, at(source, "a(name")));
        assert!(!touches(source, at(source, "値")));
        assert!(!touches(source, at(source, "終")));
    }
}

//! 言語ごとのコメントの書き方と、埋め込まれた言語の範囲。

use std::ops::Range;

/// 行のコメントの始まりと、範囲のコメントの始まりと終わり。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommentSyntax {
    pub line: Option<&'static str>,
    pub block: Option<(&'static str, &'static str)>,
}

/// `language`（[`super::language_for`] の名前）のコメントの書き方。
pub fn comment_syntax(language: &str) -> CommentSyntax {
    const C_BLOCK: Option<(&str, &str)> = Some(("/*", "*/"));
    const MARKUP: Option<(&str, &str)> = Some(("<!--", "-->"));
    let (line, block) = match language {
        // `tsconfig.json` などは、コメントを書ける JSON。
        "rust" | "c" | "cpp" | "csharp" | "java" | "kotlin" | "swift" | "dart" | "typescript"
        | "tsx" | "javascript" | "go" | "php" | "json" => (Some("//"), C_BLOCK),
        "sql" => (Some("--"), C_BLOCK),
        // SCSS・Less の行のコメントは、素の CSS では使えない。
        "css" => (None, C_BLOCK),
        "html" | "vue" | "xml" | "markdown" => (None, MARKUP),
        "blade" => (None, Some(("{{--", "--}}"))),
        "hcl" => (Some("#"), C_BLOCK),
        "ini" => (Some(";"), None),
        "python" | "ruby" | "bash" | "make" | "graphql" | "containerfile" | "toml" | "yaml"
        | "nginx" | "dotenv" | "gitignore" | "gitattributes" | "properties" => (Some("#"), None),
        _ => (None, None),
    };
    CommentSyntax { line, block }
}

/// `offset` の位置の言語。HTML・Vue・Blade の `<script>` と `<style>` の中なら、その言語。
pub fn language_at(language: &'static str, text: &str, offset: usize) -> &'static str {
    embedded_at(language, text, offset).map_or(language, |embedded| embedded.language)
}

/// `offset` の位置の言語と、その言語の続く範囲。埋め込まれていなければ `text` の全体。
pub fn region_at(
    language: &'static str,
    text: &str,
    offset: usize,
) -> (&'static str, Range<usize>) {
    let Some(embedded) = embedded_at(language, text, offset) else {
        return (language, 0..text.len());
    };
    let end = text[offset..]
        .find(&format!("</{}", embedded.tag))
        .map_or(text.len(), |ix| offset + ix);
    (embedded.language, embedded.start..end)
}

/// `<script>` か `<style>` の中身。
struct Embedded {
    tag: &'static str,
    language: &'static str,
    start: usize,
}

fn embedded_at(language: &str, text: &str, offset: usize) -> Option<Embedded> {
    if !matches!(language, "html" | "vue" | "blade") {
        return None;
    }
    let before = &text[..offset];
    let inside = |tag: &'static str, language: &'static str| {
        let open = before.rfind(&format!("<{tag}"))?;
        let start = open + before[open..].find('>')? + 1;
        (!before[start..].contains(&format!("</{tag}"))).then_some(Embedded {
            tag,
            language,
            start,
        })
    };
    let blocks = [inside("script", "typescript"), inside("style", "css")];
    blocks.into_iter().flatten().max_by_key(|block| block.start)
}

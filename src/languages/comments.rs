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
        | "tsx" | "javascript" | "go" | "php" | "json" | "proto" => (Some("//"), C_BLOCK),
        "sql" => (Some("--"), C_BLOCK),
        "lua" => (Some("--"), Some(("--[[", "]]"))),
        "cmake" => (Some("#"), Some(("#[[", "]]"))),
        // SCSS・Less の行のコメントは、素の CSS では使えない。
        "css" => (None, C_BLOCK),
        // ERB と EJS の `<%# %>` は、中に `%>` のある行を囲めない。
        "html" | "vue" | "astro" | "svelte" | "xml" | "markdown" | "erb" | "ejs" => (None, MARKUP),
        "blade" => (None, Some(("{{--", "--}}"))),
        "hcl" => (Some("#"), C_BLOCK),
        "ini" => (Some(";"), None),
        "python" | "ruby" | "bash" | "make" | "graphql" | "containerfile" | "toml" | "yaml"
        | "nginx" | "dotenv" | "gitignore" | "gitattributes" | "properties" => (Some("#"), None),
        _ => (None, None),
    };
    CommentSyntax { line, block }
}

/// `offset` の位置の言語。HTML・Vue・Astro・Svelte・Blade・ERB・EJS の `<script>` と `<style>`、Astro のフロントマターの
/// 中なら、その言語。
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
        .find(&embedded.close)
        .map_or(text.len(), |ix| offset + ix);
    (embedded.language, embedded.start..end)
}

/// Astro のフロントマターを囲む行。終わりの印には、前の改行も含める。
const FENCE: &str = "\n---";

/// Astro のフロントマターの中身。始まりの `---` の直後から、終わりの `---` の前の行の終わりまで。
/// 閉じていなければ、終わりまで。
fn frontmatter(text: &str) -> Option<Range<usize>> {
    let start = text.len() - text.trim_start().strip_prefix("---")?.len();
    let end = text[start..]
        .find(FENCE)
        .map_or(text.len(), |ix| start + ix);
    Some(start..end + 1)
}

/// `<script>` か `<style>` か、フロントマターの中身。
struct Embedded {
    /// 中身の終わりの印。
    close: String,
    language: &'static str,
    start: usize,
}

fn embedded_at(language: &str, text: &str, offset: usize) -> Option<Embedded> {
    if !matches!(
        language,
        "html" | "vue" | "astro" | "svelte" | "blade" | "erb" | "ejs"
    ) {
        return None;
    }
    let mut body = 0;
    if language == "astro"
        && let Some(frontmatter) = frontmatter(text)
    {
        if frontmatter.contains(&offset) {
            return Some(Embedded {
                close: FENCE.to_owned(),
                language: "typescript",
                start: frontmatter.start,
            });
        }
        // フロントマターの文字列にある `<script>` などを数えない。始まりの `---` より前には、空白しかない。
        if offset >= frontmatter.end {
            body = frontmatter.end;
        }
    }
    let before = &text[..offset];
    let inside = |tag: &'static str, language: &'static str| {
        let open = body + before[body..].rfind(&format!("<{tag}"))?;
        let start = open + before[open..].find('>')? + 1;
        let close = format!("</{tag}");
        (!before[start..].contains(&close)).then_some(Embedded {
            close,
            language,
            start,
        })
    };
    let blocks = [inside("script", "typescript"), inside("style", "css")];
    blocks.into_iter().flatten().max_by_key(|block| block.start)
}

//! 言語ごとのコメントの書き方。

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
        "rust" | "typescript" | "tsx" | "javascript" | "go" | "php" | "json" => {
            (Some("//"), C_BLOCK)
        }
        // SCSS・Less の行のコメントは、素の CSS では使えない。
        "css" => (None, C_BLOCK),
        "html" | "vue" | "xml" | "markdown" => (None, MARKUP),
        "blade" => (None, Some(("{{--", "--}}"))),
        "hcl" => (Some("#"), C_BLOCK),
        "ini" => (Some(";"), None),
        "python" | "bash" | "make" | "graphql" | "containerfile" | "toml" | "yaml" | "nginx"
        | "dotenv" | "gitignore" | "gitattributes" | "properties" => (Some("#"), None),
        _ => (None, None),
    };
    CommentSyntax { line, block }
}

/// `offset` の位置の言語。HTML・Vue・Blade の `<script>` と `<style>` の中なら、その言語。
pub fn language_at(language: &'static str, text: &str, offset: usize) -> &'static str {
    if !matches!(language, "html" | "vue" | "blade") {
        return language;
    }
    let before = &text[..offset];
    let inside = |tag: &str| {
        let open = before.rfind(&format!("<{tag}"))?;
        let content = open + before[open..].find('>')? + 1;
        (!before[content..].contains(&format!("</{tag}"))).then_some(open)
    };
    match (inside("script"), inside("style")) {
        (Some(script), Some(style)) if style > script => "css",
        (Some(_), _) => "typescript",
        (None, Some(_)) => "css",
        (None, None) => language,
    }
}

use std::path::Path;

use gpui_kit::component::Rope;
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};

use super::{grammars, indent_width, language_for};

/// (パス, 言語名) の組がすべて成り立つことを確かめる。
fn assert_languages(cases: &[(&str, &str)]) {
    for &(path, language) in cases {
        assert_eq!(language_for(Path::new(path)), language, "{path}");
    }
}

/// `code` の中の `context`（最初の出現）にある `token`（その中の最初の出現）が、
/// 両方のテーマで `style` の色だけになることを、組ごとに確かめる。
fn assert_highlights(language: &str, code: &str, expected: &[(&str, &str, &str)]) {
    grammars::init();
    let mut highlighter = SyntaxHighlighter::new(language);
    assert_eq!(highlighter.language().as_ref(), language);
    highlighter.update(None, &Rope::from(code), None);

    for theme in [
        HighlightTheme::default_dark(),
        HighlightTheme::default_light(),
    ] {
        for &(context, token, style) in expected {
            let color = theme.style(style).and_then(|style| style.color);
            assert!(color.is_some(), "テーマに {style} の色がない");

            let start = code.find(context).expect("context が本文にない")
                + context.find(token).expect("token が context にない");
            let range = start..start + token.len();
            let styles = highlighter.styles(&range, &*theme);
            let colors: Vec<_> = styles
                .iter()
                .filter(|(part, _)| part.start < range.end && range.start < part.end)
                .map(|(_, style)| style.color)
                .collect();
            assert!(
                !colors.is_empty() && colors.iter().all(|&actual| actual == color),
                "{language} ({}): {context:?} の {token:?} が {style} でない: {styles:?}",
                theme.name
            );
        }
    }
}

#[test]
fn picks_the_existing_languages_from_the_extension() {
    assert_languages(&[
        ("src/main.rs", "rust"),
        ("a.ts", "typescript"),
        ("a.mts", "typescript"),
        ("a.cts", "typescript"),
        ("a.tsx", "tsx"),
        ("a.js", "javascript"),
        ("a.mjs", "javascript"),
        ("a.cjs", "javascript"),
        ("a.jsx", "javascript"),
        ("a.html", "html"),
        ("a.htm", "html"),
        ("a.css", "css"),
        ("a.scss", "css"),
        ("a.php", "php"),
        ("a.phtml", "php"),
        ("a.json", "json"),
        ("a.jsonc", "json"),
        ("a.toml", "toml"),
        ("a.md", "markdown"),
        ("a.markdown", "markdown"),
        ("a.yaml", "yaml"),
        ("a.yml", "yaml"),
    ]);
}

#[test]
fn picks_markup_and_data_languages_from_the_added_extensions() {
    assert_languages(&[
        ("a.xhtml", "html"),
        ("a.less", "css"),
        ("a.mdx", "markdown"),
        ("a.webmanifest", "json"),
        ("a.geojson", "json"),
        ("a.code-workspace", "json"),
        ("a.xml", "xml"),
        ("Info.plist", "xml"),
        ("a.svg", "xml"),
        ("a.xsd", "xml"),
        ("a.xsl", "xml"),
        ("a.xslt", "xml"),
        ("a.iml", "xml"),
        ("a.csproj", "xml"),
        ("a.props", "xml"),
        ("a.targets", "xml"),
        ("a.resx", "xml"),
        ("a.xaml", "xml"),
        ("a.storyboard", "xml"),
        ("a.xib", "xml"),
        ("a.entitlements", "xml"),
        ("a.config", "xml"),
    ]);
}

#[test]
fn picks_config_and_code_languages_from_the_added_extensions() {
    assert_languages(&[
        ("a.ini", "ini"),
        ("a.cfg", "ini"),
        ("a.cnf", "ini"),
        ("a.service", "ini"),
        ("a.properties", "properties"),
        ("a.conf", "properties"),
        ("prod.env", "dotenv"),
        ("a.sh", "bash"),
        ("a.bash", "bash"),
        ("a.zsh", "bash"),
        ("a.command", "bash"),
        ("a.py", "python"),
        ("a.pyi", "python"),
        ("a.go", "go"),
        ("a.mk", "make"),
        ("a.tf", "hcl"),
        ("a.tfvars", "hcl"),
        ("a.hcl", "hcl"),
        ("a.diff", "diff"),
        ("a.patch", "diff"),
        ("a.graphql", "graphql"),
        ("a.gql", "graphql"),
        ("a.vue", "vue"),
        ("app.dockerfile", "containerfile"),
    ]);
}

#[test]
fn picks_the_language_of_dotfiles_from_the_name() {
    assert_languages(&[
        (".env", "dotenv"),
        ("app/.env.local", "dotenv"),
        (".env.example", "dotenv"),
        (".envrc", "bash"),
        (".gitignore", "gitignore"),
        (".dockerignore", "gitignore"),
        (".prettierignore", "gitignore"),
        (".gitattributes", "gitattributes"),
        (".github/CODEOWNERS", "gitattributes"),
        (".editorconfig", "ini"),
        (".gitconfig", "ini"),
        (".gitmodules", "ini"),
        (".npmrc", "ini"),
        (".htaccess", "properties"),
        (".babelrc", "json"),
        (".swcrc", "json"),
        (".prettierrc", "yaml"),
        (".eslintrc", "yaml"),
        (".stylelintrc", "yaml"),
        (".clang-format", "yaml"),
        (".bashrc", "bash"),
        (".zshrc", "bash"),
        (".zprofile", "bash"),
        (".profile", "bash"),
    ]);
}

#[test]
fn picks_the_language_of_well_known_files_from_the_name() {
    // 拡張子のある名前（Cargo.lock・Dockerfile.dev など）は、名前の規則が先。
    assert_languages(&[
        ("Dockerfile", "containerfile"),
        ("Dockerfile.dev", "containerfile"),
        ("Containerfile", "containerfile"),
        ("Makefile", "make"),
        ("GNUmakefile", "make"),
        ("Cargo.lock", "toml"),
        ("poetry.lock", "toml"),
        ("uv.lock", "toml"),
        ("Pipfile", "toml"),
        ("composer.lock", "json"),
        ("Package.resolved", "json"),
        ("Podfile.lock", "yaml"),
        ("pubspec.lock", "yaml"),
        ("artisan", "php"),
    ]);
}

#[test]
fn picks_nginx_from_the_name_or_the_parent_directory() {
    assert_languages(&[
        ("nginx.conf", "nginx"),
        ("etc/nginx/site.conf", "nginx"),
        ("etc/nginx/conf.d/default.conf", "nginx"),
        ("sites-available/example.conf", "nginx"),
        ("sites-enabled/example.conf", "nginx"),
        ("etc/redis/redis.conf", "properties"),
    ]);
}

#[test]
fn ignores_the_case_of_names_and_extensions() {
    assert_languages(&[
        ("App.TSX", "tsx"),
        ("INFO.PLIST", "xml"),
        (".ENV", "dotenv"),
        ("dockerfile", "containerfile"),
        ("makefile", "make"),
        ("cargo.LOCK", "toml"),
        ("NGINX.CONF", "nginx"),
    ]);
}

#[test]
fn falls_back_to_text() {
    assert_languages(&[
        ("README", "text"),
        ("a.log", "text"),
        ("yarn.lock", "text"),
        ("a.txt", "text"),
        ("", "text"),
    ]);
}

#[test]
fn indents_by_four_or_two_depending_on_the_language() {
    for language in ["rust", "php", "python", "go", "make", "nginx"] {
        assert_eq!(indent_width(language), 4, "{language}");
    }
    for language in [
        "typescript",
        "javascript",
        "html",
        "css",
        "json",
        "yaml",
        "xml",
        "vue",
        "bash",
        "hcl",
        "text",
    ] {
        assert_eq!(indent_width(language), 2, "{language}");
    }
}

#[test]
fn every_language_has_a_grammar_that_colors_something() {
    let samples = [
        ("rust", "fn main() {}\n"),
        ("typescript", "const a: number = 1;\n"),
        ("tsx", "const a = <div />;\n"),
        ("javascript", "const a = 1;\n"),
        ("html", "<p>a</p>\n"),
        ("css", "a { color: red; }\n"),
        ("php", "<?php echo 'a';\n"),
        ("json", "{\"a\": 1}\n"),
        ("toml", "a = 1\n"),
        ("markdown", "# title\n"),
        ("yaml", "a: 1\n"),
        ("xml", "<a b=\"c\"/>\n"),
        ("ini", "[a]\nb = c\n"),
        ("properties", "a=b\n"),
        ("dotenv", "A=b\n"),
        ("bash", "echo a\n"),
        ("python", "def f():\n    pass\n"),
        ("go", "package main\n"),
        ("make", "A = b\n"),
        ("hcl", "a = \"b\"\n"),
        ("diff", "+a\n"),
        ("graphql", "type A { b: C }\n"),
        ("vue", "<template><p>a</p></template>\n"),
        ("containerfile", "FROM alpine\n"),
        ("gitignore", "*.log\n"),
        ("gitattributes", "*.txt text\n"),
        ("nginx", "listen 80;\n"),
    ];
    grammars::init();
    // 部品の登録は何度呼んでもよい。
    grammars::init();
    let theme = HighlightTheme::default_dark();
    for (language, code) in samples {
        // クエリのコンパイルに失敗すると "text" に落ちる。
        let mut highlighter = SyntaxHighlighter::new(language);
        assert_eq!(highlighter.language().as_ref(), language);
        highlighter.update(None, &Rope::from(code), None);
        let styles = highlighter.styles(&(0..code.len()), &*theme);
        assert!(
            styles.iter().any(|(_, style)| style.color.is_some()),
            "{language} に色が付かない"
        );
    }
}

#[test]
fn highlights_dotenv() {
    assert_highlights(
        "dotenv",
        "# note\nKEY=value\nB=${VAR}\nexport A=b\nAPP_NAME=My App (dev) & more\nNEXT=1\n",
        &[
            ("# note", "# note", "comment"),
            ("KEY=value", "KEY", "attribute"),
            ("KEY=value", "value", "string"),
            ("${VAR}", "VAR", "constant"),
            ("export A", "export", "keyword"),
            // 空白や記号を含む値の次の行も、壊れずに読む。
            ("NEXT=1", "NEXT", "attribute"),
        ],
    );
}

#[test]
fn highlights_gitignore() {
    assert_highlights(
        "gitignore",
        "# note\n*.log\n!keep.log\n",
        &[
            ("# note", "# note", "comment"),
            ("*.log", "*.log", "string"),
            ("!keep.log", "!keep.log", "keyword"),
        ],
    );
}

#[test]
fn highlights_gitattributes() {
    assert_highlights(
        "gitattributes",
        "*.txt text=auto\n",
        &[
            ("*.txt", "*.txt", "string"),
            ("text=auto", "text=auto", "attribute"),
        ],
    );
}

#[test]
fn highlights_ini_up_to_a_last_line_without_a_newline() {
    assert_highlights(
        "ini",
        "; semi\n# hash\n[core]\nname = value\nlast = end",
        &[
            ("; semi", "semi", "comment"),
            ("# hash", "hash", "comment"),
            ("[core]", "core", "type"),
            ("name = value", "name", "attribute"),
            ("name = value", "value", "string"),
            ("last = end", "last", "attribute"),
            ("last = end", "end", "string"),
        ],
    );
}

#[test]
fn highlights_a_plist_as_xml() {
    let code = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<!-- note -->
<dict>
  <key>CFBundleName</key>
</dict>
</plist>
"#;
    assert_highlights(
        "xml",
        code,
        &[
            ("<plist version", "plist", "tag"),
            ("<dict>", "dict", "tag"),
            ("<key>", "key", "tag"),
            ("<plist version", "version", "attribute"),
            (r#"<plist version="1.0">"#, "1.0", "string"),
            ("<!-- note -->", "note", "comment"),
        ],
    );
}

#[test]
fn highlights_a_containerfile_with_shell_commands() {
    assert_highlights(
        "containerfile",
        "# note\nFROM alpine\nRUN echo \"hi\"\n",
        &[
            ("# note", "# note", "comment"),
            ("FROM alpine", "FROM", "keyword"),
            // RUN の中は bash として読む。
            ("RUN echo", "echo", "function"),
        ],
    );
}

#[test]
fn highlights_hcl() {
    assert_highlights(
        "hcl",
        "resource \"aws_instance\" \"web\" {\n  # note\n  ami = \"abc\"\n  monitoring = true\n}\n",
        &[
            ("resource", "resource", "keyword"),
            ("# note", "# note", "comment"),
            ("ami =", "ami", "attribute"),
            ("\"abc\"", "abc", "string"),
            ("= true", "true", "boolean"),
        ],
    );
}

#[test]
fn highlights_nginx() {
    assert_highlights(
        "nginx",
        "# note\nserver {\n    listen 80;\n}\n",
        &[
            ("# note", "# note", "comment"),
            ("listen 80", "listen", "keyword"),
            ("listen 80", "80", "number"),
        ],
    );
}

#[test]
fn highlights_graphql() {
    assert_highlights(
        "graphql",
        "# note\ntype User {\n  name: String\n}\n",
        &[
            ("# note", "# note", "comment"),
            ("type User", "type", "keyword"),
            ("type User", "User", "type"),
            ("name:", "name", "attribute"),
        ],
    );
}

#[test]
fn highlights_vue_with_typescript() {
    let code = r#"<template>
  <p>{{ "hello" }}</p>
</template>
<script setup lang="ts">
const count: number = 1;
</script>
<style>
p { color: red; }
</style>
"#;
    assert_highlights(
        "vue",
        code,
        &[
            ("<template>", "template", "tag"),
            (r#""hello""#, "hello", "string"),
            ("const count", "const", "keyword"),
        ],
    );
}

#[test]
fn highlights_a_vue_script_without_lang() {
    assert_highlights(
        "vue",
        "<script>\nconst count = 1;\n</script>\n",
        &[("const count", "const", "keyword")],
    );
}

#[test]
fn highlights_diff() {
    assert_highlights(
        "diff",
        "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-b\n+a\n",
        &[("+a", "+a", "string"), ("-b", "-b", "keyword")],
    );
}

#[test]
fn highlights_keywords_of_bash_python_and_go() {
    assert_highlights(
        "bash",
        "if true; then\n  echo a\nfi\n",
        &[("if true", "if", "keyword")],
    );
    assert_highlights(
        "python",
        "def main():\n    pass\n",
        &[("def main", "def", "keyword")],
    );
    assert_highlights(
        "go",
        "package main\n\nfunc main() {}\n",
        &[("func main", "func", "keyword")],
    );
}

#[test]
fn highlights_make_variable_names() {
    assert_highlights("make", "NAME = value\n", &[("NAME =", "NAME", "constant")]);
}

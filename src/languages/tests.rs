use std::path::Path;

use gpui_kit::Hsla;
use gpui_kit::component::Rope;
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};

use super::{PLAIN_TEXT, grammars, indent_width, language_for};

/// (パス, 言語名) の組がすべて成り立つことを確かめる。
fn assert_languages(cases: &[(&str, &str)]) {
    for &(path, language) in cases {
        assert_eq!(language_for(Path::new(path)), language, "{path}");
    }
}

/// `code` を `language` としてハイライトする。
fn highlighted(language: &str, code: &str) -> SyntaxHighlighter {
    grammars::init();
    let mut highlighter = SyntaxHighlighter::new(language);
    assert_eq!(highlighter.language().as_ref(), language);
    highlighter.update(None, &Rope::from(code), None);
    highlighter
}

/// `code` の中の `context`（最初の出現）にある `token`（その中の最初の出現）の範囲の、
/// `theme` での色。
fn colors(
    highlighter: &SyntaxHighlighter,
    theme: &HighlightTheme,
    code: &str,
    context: &str,
    token: &str,
) -> Vec<Option<Hsla>> {
    let start = code.find(context).expect("context が本文にない")
        + context.find(token).expect("token が context にない");
    let range = start..start + token.len();
    highlighter
        .styles(&range, theme)
        .iter()
        .filter(|(part, _)| part.start < range.end && range.start < part.end)
        .map(|(_, style)| style.color)
        .collect()
}

/// `context` の中の `token` が、両方のテーマで `style` の色だけになることを、組ごとに確かめる。
fn assert_highlights(language: &str, code: &str, expected: &[(&str, &str, &str)]) {
    let highlighter = highlighted(language, code);

    for theme in [
        HighlightTheme::default_dark(),
        HighlightTheme::default_light(),
    ] {
        for &(context, token, style) in expected {
            let color = theme.style(style).and_then(|style| style.color);
            assert!(color.is_some(), "テーマに {style} の色がない");

            let colors = colors(&highlighter, &theme, code, context, token);
            assert!(
                !colors.is_empty() && colors.iter().all(|&actual| actual == color),
                "{language} ({}): {context:?} の {token:?} が {style} でない: {colors:?}",
                theme.name
            );
        }
    }
}

/// `context` の中の `token` に、両方のテーマで色が付かないことを、組ごとに確かめる。
fn assert_uncolored(language: &str, code: &str, expected: &[(&str, &str)]) {
    let highlighter = highlighted(language, code);

    for theme in [
        HighlightTheme::default_dark(),
        HighlightTheme::default_light(),
    ] {
        for &(context, token) in expected {
            let colors = colors(&highlighter, &theme, code, context, token);
            assert!(
                colors.iter().all(Option::is_none),
                "{language} ({}): {context:?} の {token:?} に色が付く: {colors:?}",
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
        ("a.c", "c"),
        ("a.h", "c"),
        ("a.cpp", "text"),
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
fn picks_dockerfiles_from_their_conventional_names() {
    for name in [
        "Dockerfile.prod",
        "Dockerfile.dev.local",
        "Dockerfile.service",
        "Dockerfile.template",
        "Dockerfile.php",
        "Dockerfile.8.2",
        "Dockerfile-dev",
        "Dockerfile_dev",
        "dev.Dockerfile",
        "app.dockerfile",
        "Containerfile.dev",
        "Containerfile-dev",
        "dev.Containerfile",
        "dockerfile.dev",
        "DOCKERFILE",
        "docker/php/Dockerfile.fpm",
    ] {
        assert_languages(&[(name, "containerfile")]);
    }
}

#[test]
fn leaves_other_files_that_mention_dockerfiles_alone() {
    assert_languages(&[
        ("Dockerfile.md", "markdown"),
        ("Dockerfile.dev.md", "markdown"),
        ("Dockerfile.json", "json"),
        ("Dockerfile.yml", "yaml"),
        ("Dockerfile.txt", "text"),
        ("Dockerfile.sh", "bash"),
        ("dockerfile.go", "go"),
        ("dockerfile.py", "python"),
        ("dockerfile.rb", "text"),
        ("dockerfile-parser.js", "javascript"),
        ("dockerfile_test.rb", "text"),
        ("Dockerfiles", "text"),
        ("my-dockerfile", "text"),
        ("Dockerfile.dockerignore", "gitignore"),
        ("dev.Dockerfile.dockerignore", "gitignore"),
        ("Containerfile.containerignore", "gitignore"),
        (".dockerignore", "gitignore"),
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
fn picks_blade_from_the_end_of_the_name() {
    assert_languages(&[
        ("resources/views/home.blade.php", "blade"),
        ("Home.BLADE.PHP", "blade"),
        // 名前が `blade.php` そのものや、ディレクトリの名前は、ふつうの PHP。
        ("blade.php", "php"),
        ("views.blade.php/User.php", "php"),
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
    for language in ["rust", "c", "php", "blade", "python", "go", "make", "nginx"] {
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
        ("c", "int a;\n"),
        ("make", "A = b\n"),
        ("hcl", "a = \"b\"\n"),
        ("diff", "+a\n"),
        ("graphql", "type A { b: C }\n"),
        ("vue", "<template><p>a</p></template>\n"),
        ("containerfile", "FROM alpine\n"),
        ("gitignore", "*.log\n"),
        ("gitattributes", "*.txt text\n"),
        ("nginx", "listen 80;\n"),
        ("blade", "@if($a)\n@endif\n"),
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
    // 利用者は、そのどれでも選べる。
    let mut colored: Vec<_> = samples.iter().map(|(language, _)| *language).collect();
    let mut selectable: Vec<_> = crate::file_types::all()
        .map(|file_type| file_type.language)
        .filter(|language| *language != PLAIN_TEXT)
        .collect();
    colored.sort_unstable();
    selectable.sort_unstable();
    assert_eq!(colored, selectable);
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
fn highlights_c() {
    let code = "#include <stdio.h>\n#define LIMIT 10\n#define SQUARE(x) ((x) * (x))\n\n\
                /* a point */\ntypedef struct point {\n    int x;\n    char *name;\n} point_t;\n\n\
                enum color { Red, Green };\n\n\
                static int area(const point_t *p) {\n    // twice\n    \
                if (p->x > LIMIT) return -1;\n    printf(\"%d\", 42);\n    \
                return p->name == NULL ? 'a' : SQUARE(p->x);\n}\n";
    assert_highlights(
        "c",
        code,
        &[
            ("#include <stdio.h>", "#include", "keyword"),
            ("#include <stdio.h>", "<stdio.h>", "string"),
            ("#define LIMIT 10", "LIMIT", "constant"),
            ("#define SQUARE(x)", "SQUARE", "function"),
            ("/* a point */", "/* a point */", "comment"),
            ("typedef struct point", "struct", "keyword"),
            ("typedef struct point", "point", "type"),
            ("int x;", "int", "type"),
            ("int x;", "x", "attribute"),
            ("{ Red, Green }", "Red", "constant"),
            ("static int area", "static", "keyword"),
            ("static int area", "area", "function"),
            ("const point_t *p", "point_t", "type"),
            ("// twice", "// twice", "comment"),
            ("p->x > LIMIT", "LIMIT", "constant"),
            ("printf(\"%d\", 42)", "printf", "function"),
            ("printf(\"%d\", 42)", "\"%d\"", "string"),
            ("printf(\"%d\", 42)", "42", "number"),
            ("== NULL", "NULL", "constant"),
            ("? 'a'", "'a'", "string"),
        ],
    );
}

#[test]
fn highlights_make_variable_names() {
    assert_highlights("make", "NAME = value\n", &[("NAME =", "NAME", "constant")]);
}

#[test]
fn highlights_blade_directives() {
    let code = r"@if($a)
@else
@endif
@foo
@php
@endphp
<p>完了@endif</p>
";
    assert_highlights(
        "blade",
        code,
        &[
            ("@if", "@if", "keyword"),
            ("@else", "@else", "keyword"),
            ("@endif", "@endif", "keyword"),
            ("@foo", "@foo", "keyword"),
            ("@php", "@php", "keyword"),
            ("@endphp", "@endphp", "keyword"),
            // 日本語の直後でもディレクティブとして読む。
            ("完了@endif", "@endif", "keyword"),
        ],
    );
}

#[test]
fn highlights_blade_and_html_comments() {
    assert_highlights(
        "blade",
        "{{-- blade note --}}\n<!-- html note -->\n",
        &[
            ("{{-- blade note --}}", "{{-- blade note --}}", "comment"),
            ("<!-- html note -->", "<!-- html note -->", "comment"),
        ],
    );
}

#[test]
fn highlights_php_in_blade_echoes_and_directive_arguments() {
    // 暗いテーマには `variable` の色がないので、PHP の変数は `property` の色にする。
    let code = r"<p>{{ route('home', 42) }}</p>
<p>{!! $body !!}</p>
<p>{{ new App\Models\User(true, false, null) }}</p>
<p>{{ App\Models\Post::count() /* note */ }}</p>
@foreach ($users as $user)
@endforeach
@include('partials.nav', ['f' => fn () => 7])
";
    assert_highlights(
        "blade",
        code,
        &[
            ("{{ route", "{{", "keyword"),
            ("42) }}", "}}", "keyword"),
            ("{!! $body !!}", "{!!", "keyword"),
            ("{!! $body !!}", "!!}", "keyword"),
            ("route(", "route", "function"),
            ("'home'", "'home'", "string"),
            ("42", "42", "number"),
            ("$body", "body", "property"),
            ("new App", "new", "keyword"),
            ("true,", "true", "boolean"),
            ("false,", "false", "boolean"),
            ("null)", "null", "boolean"),
            (r"Models\Post", "Post", "type"),
            ("count()", "count", "function"),
            ("/* note */", "/* note */", "comment"),
            ("$users as", "users", "property"),
            (" as $user", "as", "keyword"),
            ("'partials.nav'", "'partials.nav'", "string"),
            ("fn ()", "fn", "keyword"),
            ("=> 7", "7", "number"),
        ],
    );
}

#[test]
fn highlights_php_blocks_in_blade() {
    let code = r#"@php
    // first
    $total = 1;
@endphp
<?php
    $name = 'a';
?>
<p class="after">x</p>
"#;
    assert_highlights(
        "blade",
        code,
        &[
            ("// first", "// first", "comment"),
            ("$total", "total", "property"),
            ("= 1", "1", "number"),
            ("$name", "name", "property"),
            ("'a'", "'a'", "string"),
            ("class=", "class", "attribute"),
        ],
    );
}

#[test]
fn highlights_html_in_blade() {
    let code = r#"<!DOCTYPE html>
<div class="box">
    <x-alert type="info" :message="$message" @click="open = true" />
</div>
"#;
    assert_highlights(
        "blade",
        code,
        &[
            ("<!DOCTYPE html>", "<!DOCTYPE html>", "constant"),
            ("<div", "div", "tag"),
            ("</div>", "div", "tag"),
            ("<x-alert", "x-alert", "tag"),
            ("class=", "class", "attribute"),
            (r#""box""#, "box", "string"),
            (":message", ":message", "attribute"),
            // 値の付いた `@click` は、ディレクティブではなく属性の名前。
            ("@click=", "@click", "attribute"),
            (r#""info""#, "info", "string"),
        ],
    );
}

#[test]
fn highlights_blade_inside_tags_and_attribute_values() {
    let code = r#"<div class="box {{ $color }} @if($active) on @endif">
<input @if($locked) hidden @endif>
"#;
    assert_highlights(
        "blade",
        code,
        &[
            ("$color", "color", "property"),
            ("@if($active)", "@if", "keyword"),
            ("$active", "active", "property"),
            ("on @endif", "@endif", "keyword"),
            ("@if($locked)", "@if", "keyword"),
            ("$locked", "locked", "property"),
            ("hidden", "hidden", "attribute"),
            ("hidden @endif", "@endif", "keyword"),
        ],
    );
}

#[test]
fn highlights_html_after_an_unbalanced_tag_in_a_blade_directive() {
    let code = r#"@if($a)
<div class="open">
@endif
<span id="after">x</span>
</div>
"#;
    assert_highlights(
        "blade",
        code,
        &[
            ("<span", "span", "tag"),
            ("id=", "id", "attribute"),
            (r#""after""#, "after", "string"),
            ("</div>", "div", "tag"),
        ],
    );
}

#[test]
fn highlights_scripts_and_styles_in_blade() {
    let code = r#"<script>
const a = {{ $x }};
const b = @json($y);
let c = 3;
</script>
<style>
@media print { a { margin: 1px; } }
@font-face { font-family: "f"; }
p { margin: 0; }
</style>
"#;
    assert_highlights(
        "blade",
        code,
        &[
            ("const a", "const", "keyword"),
            ("$x", "x", "property"),
            // 埋め込んだ Blade の後ろの JavaScript も読む。
            ("const b", "const", "keyword"),
            ("@json", "@json", "keyword"),
            ("$y", "y", "property"),
            ("let c", "let", "keyword"),
            ("= 3", "3", "number"),
            // `@media`・`@font-face` は CSS の規則で、後ろの CSS も壊れない。
            ("@media", "@media", "keyword"),
            ("@font-face", "@font-face", "keyword"),
            ("p { margin: 0", "p", "tag"),
            ("margin: 0", "0", "number"),
        ],
    );
}

#[test]
fn ends_blade_directive_arguments_at_their_parentheses() {
    let code = r#"@if (count($a) > 0 && f([1, 2]))
<p>new items as true 42</p>
@endif
@php($x = 1)
<p class="after">as new</p>
@auth
(new as true)
@endauth
"#;
    assert_highlights(
        "blade",
        code,
        &[
            ("count(", "count", "function"),
            ("[1, 2]", "2", "number"),
            ("$x = 1", "x", "property"),
            // `@php(...)` は、`@endphp` までのブロックではない。
            ("class=", "class", "attribute"),
            (r#""after""#, "after", "string"),
        ],
    );
    assert_uncolored(
        "blade",
        code,
        &[
            ("new items as true 42", "new items as true 42"),
            (">as new<", "as new"),
            // 次の行の括弧は、引数ではない。
            ("(new as true)", "new as true"),
        ],
    );
}

#[test]
fn leaves_escaped_blade_syntax_and_mail_addresses_uncolored() {
    assert_uncolored(
        "blade",
        "<p>a@example.com</p>\n<p>@@if</p>\n<p>@{{ $x }}</p>\n",
        &[
            ("a@example.com", "@example.com"),
            ("@@if", "@@if"),
            ("@{{ $x }}", "@{{ $x }}"),
        ],
    );
}

//! gpui-component に入っていない文法を、ハイライトの言語として登録する。
//!
//! クエリ（`queries/*.scm`）の名前は、テーマに色があるもの（`attribute`・`string` など）を使う。
//! 同じノードに 2 つのパターンが当たると、外側のノードから書いたものが効き、同じなら先に書いたほうが
//! 効く。

use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
use tree_sitter_language::LanguageFn;

/// 部品にない文法を登録する。エディタを開く前に呼ぶ。
pub fn init() {
    let registry = LanguageRegistry::singleton();
    for config in configs() {
        registry.register(&config.name, &config);
    }
    for (name, highlights) in replaced_highlights() {
        if let Some(mut config) = registry.language(name) {
            config.highlights = highlights.into();
            // 変数の定義と参照の組。部品は使わず、名前の色を先に取ってしまう。
            config.locals = "".into();
            registry.register(name, &config);
        }
    }
    // 付属のクエリに、色のない名前の代わりを足す。先に書いたほうが効く。
    for (name, highlights) in [
        ("yaml", "[(anchor_name) (alias_name)] @constant\n"),
        (
            "markdown",
            "(link_destination) @link_uri\n(link_label) @link_text\n",
        ),
    ] {
        if let Some(mut config) = registry.language(name) {
            config.highlights = [highlights, &config.highlights].concat().into();
            registry.register(name, &config);
        }
    }
    for (name, grammar, highlights) in token_languages() {
        registry.register(name, &language(name, grammar, &highlights, "", &[]));
    }
    if let Some(mut c) = registry.language("c") {
        c.injections = include_str!("queries/c_injections.scm").into();
        c.injection_languages = vec!["c".into()];
        registry.register("c", &c);
    }
    for (name, injections) in [
        ("astro", include_str!("queries/astro_injections.scm")),
        ("svelte", include_str!("queries/svelte_injections.scm")),
    ] {
        if let Some(mut config) = registry.language(name) {
            config.injections = injections.into();
            registry.register(name, &config);
        }
    }
    // 部品の ERB は、中のコードを JavaScript として読む。
    for (name, code, injections) in [
        ("erb", "ruby", include_str!("queries/erb_injections.scm")),
        (
            "ejs",
            "javascript",
            include_str!("queries/ejs_injections.scm"),
        ),
    ] {
        if let Some(mut config) = registry.language(name) {
            config.injections = injections.into();
            config.injection_languages = vec!["html".into(), code.into()];
            registry.register(name, &config);
        }
    }
    if let Some(mut make) = registry.language("make") {
        make.highlights = include_str!("queries/make.scm").into();
        make.injections = include_str!("queries/make_injections.scm").into();
        make.injection_languages = vec!["bash".into()];
        registry.register("make", &make);
    }
}

/// 部品に文法のある言語の、付属のものと置き換えるクエリ。
///
/// 付属のクエリは、後に書いたものが勝つ前提のもの・空のもの・テーマに色のない名前を使うものなので、
/// 変数・型・モジュールなどの名前に色が付かない。
fn replaced_highlights() -> [(&'static str, String); 19] {
    let javascript = include_str!("queries/javascript.scm");
    let typescript = include_str!("queries/typescript.scm");
    let jsx = include_str!("queries/jsx.scm");
    let template = include_str!("queries/embedded_template.scm");
    // TypeScript の文法では、名前の違う節。
    let field = "(field_definition property: (property_identifier) @function \
                 value: [(function_expression) (arrow_function)])\n";
    [
        ("rust", include_str!("queries/rust.scm").into()),
        ("javascript", [field, jsx, javascript].concat()),
        ("typescript", [typescript, javascript].concat()),
        ("tsx", [jsx, typescript, javascript].concat()),
        ("php", include_str!("queries/php.scm").into()),
        ("python", include_str!("queries/python.scm").into()),
        ("go", include_str!("queries/go.scm").into()),
        ("bash", include_str!("queries/bash.scm").into()),
        ("css", include_str!("queries/css.scm").into()),
        ("toml", include_str!("queries/toml.scm").into()),
        ("c", include_str!("queries/c.scm").into()),
        ("graphql", include_str!("queries/graphql.scm").into()),
        ("astro", include_str!("queries/astro.scm").into()),
        ("svelte", include_str!("queries/svelte.scm").into()),
        ("lua", include_str!("queries/lua.scm").into()),
        ("proto", include_str!("queries/proto.scm").into()),
        ("cmake", include_str!("queries/cmake.scm").into()),
        ("erb", template.into()),
        ("ejs", template.into()),
    ]
}

/// 字句だけの文法（`crates/tree-sitter-tokens`）で読む言語。公開されている文法は、多くが 1 つで
/// 3〜26 MB ある。
pub(super) fn token_languages() -> [(&'static str, LanguageFn, String); 8] {
    use tree_sitter_tokens::{CPP, CSHARP, DART, JAVA, KOTLIN, RUBY, SQL, SWIFT};
    let shared = |name, grammar, highlights: &str| {
        let highlights = [highlights, include_str!("queries/tokens.scm")].concat();
        (name, grammar, highlights)
    };
    [
        shared("java", JAVA, include_str!("queries/java.scm")),
        shared("kotlin", KOTLIN, include_str!("queries/kotlin.scm")),
        shared("swift", SWIFT, include_str!("queries/swift.scm")),
        shared("csharp", CSHARP, include_str!("queries/csharp.scm")),
        shared("cpp", CPP, include_str!("queries/cpp.scm")),
        shared("dart", DART, include_str!("queries/dart.scm")),
        shared("ruby", RUBY, include_str!("queries/ruby.scm")),
        ("sql", SQL, include_str!("queries/sql.scm").into()),
    ]
}

fn configs() -> [LanguageConfig; 11] {
    // `.env`・`.gitignore`・`.gitattributes` は、どれも「行頭が # ならコメント、ほかは語と残り」
    // なので、properties の文法を共有する（文法を増やすとバイナリが増える）。
    // `.conf`・`.htaccess` などの緩い書式も同じ。
    let properties =
        |name, highlights| language(name, tree_sitter_properties::LANGUAGE, highlights, "", &[]);
    [
        properties("properties", include_str!("queries/properties.scm")),
        properties("dotenv", include_str!("queries/properties.scm")),
        properties("gitignore", include_str!("queries/gitignore.scm")),
        properties("gitattributes", include_str!("queries/gitattributes.scm")),
        language(
            "blade",
            tree_sitter_blade::LANGUAGE,
            include_str!("queries/blade.scm"),
            include_str!("queries/blade_injections.scm"),
            &["javascript", "css"],
        ),
        language(
            "ini",
            tree_sitter_ini::LANGUAGE,
            include_str!("queries/ini.scm"),
            "",
            &[],
        ),
        language(
            "xml",
            tree_sitter_xml::LANGUAGE_XML,
            include_str!("queries/xml.scm"),
            "",
            &[],
        ),
        language(
            "containerfile",
            tree_sitter_containerfile::LANGUAGE,
            include_str!("queries/containerfile.scm"),
            include_str!("queries/containerfile_injections.scm"),
            &["bash"],
        ),
        language(
            "hcl",
            tree_sitter_hcl::LANGUAGE,
            include_str!("queries/hcl.scm"),
            "",
            &[],
        ),
        language(
            "nginx",
            tree_sitter_nginx::LANGUAGE,
            include_str!("queries/nginx.scm"),
            "",
            &[],
        ),
        language(
            "vue",
            tree_sitter_vue_next::LANGUAGE,
            include_str!("queries/vue.scm"),
            include_str!("queries/vue_injections.scm"),
            &["javascript", "typescript", "tsx", "css"],
        ),
    ]
}

fn language(
    name: &'static str,
    grammar: LanguageFn,
    highlights: &str,
    injections: &str,
    injected: &[&'static str],
) -> LanguageConfig {
    LanguageConfig::new(
        name,
        grammar.into(),
        injected.iter().map(|&name| name.into()).collect(),
        highlights,
        injections,
        "",
    )
}

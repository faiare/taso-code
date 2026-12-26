//! gpui-component に入っていない文法を、ハイライトの言語として登録する。
//!
//! クエリ（`queries/*.scm`）の名前は、テーマに色があるもの（`attribute`・`string` など）を使う。
//! 同じノードに 2 つのパターンが当たると、先に書いたほうが効く。

use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
use tree_sitter_language::LanguageFn;

/// 部品にない文法を登録する。エディタを開く前に呼ぶ。
pub fn init() {
    let registry = LanguageRegistry::singleton();
    for config in configs() {
        registry.register(&config.name, &config);
    }
    // 部品に文法だけがあってクエリが空か（GraphQL）、付属のクエリの名前にテーマの色がない（Make）。
    if let Some(mut graphql) = registry.language("graphql") {
        graphql.highlights = include_str!("queries/graphql.scm").into();
        registry.register("graphql", &graphql);
    }
    // 付属のクエリは、すべての名前に先に `variable` を当てるので、関数や定数に色が付かない。
    if let Some(mut c) = registry.language("c") {
        c.highlights = include_str!("queries/c.scm").into();
        registry.register("c", &c);
    }
    if let Some(mut make) = registry.language("make") {
        make.highlights = include_str!("queries/make.scm").into();
        make.injections = include_str!("queries/make_injections.scm").into();
        make.injection_languages = vec!["bash".into()];
        registry.register("make", &make);
    }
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

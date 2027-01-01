//! フォーマッタの選び方と実行、`.editorconfig`。

mod editorconfig;
mod find;
mod run;

use std::fs;
use std::path::Path;

/// `root` の下の `relative` に、親ディレクトリを作って書く。
fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

#[test]
fn a_file_of_a_chosen_type_is_named_after_that_type() {
    for (path, language, name) in [
        ("/p/a.ts", "typescript", "/p/a.ts"),
        ("/p/a.jsx", "javascript", "/p/a.jsx"),
        ("/p/a.txt", "javascript", "/p/a.txt.js"),
        ("/p/a.html", "vue", "/p/a.html.vue"),
        ("/p/a.astro", "astro", "/p/a.astro"),
        ("/p/a.html", "astro", "/p/a.html.astro"),
        ("/p/a.svelte", "svelte", "/p/a.svelte"),
        ("/p/a.html", "svelte", "/p/a.html.svelte"),
        ("/p/script", "python", "/p/script.py"),
        ("/p/artisan", "php", "/p/artisan"),
    ] {
        assert_eq!(super::named_as(Path::new(path), language), Path::new(name));
    }
    // 足した拡張子で、選んだ種類と判定される。
    for language in [
        "typescript",
        "tsx",
        "javascript",
        "json",
        "css",
        "graphql",
        "html",
        "vue",
        "yaml",
        "toml",
        "markdown",
        "php",
        "python",
    ] {
        let name = super::named_as(Path::new("/p/a"), language);
        assert_eq!(crate::languages::language_for(&name), language);
    }
}

//! 似た言語で共有する、字句だけの tree-sitter の文法。
//!
//! 文法は `grammar.js` と `src/scanner.c` に書き、`src/parser.c` は生成する。`grammar.js` を変えたら、この
//! クレートのディレクトリで `npx tree-sitter-cli@0.25.10 generate` を実行し、`parser.c` もコミットする
//! （ほかに生成される `grammar.json`・`node-types.json`・`array.h` は要らない）。

use std::sync::Once;

use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_tokens_init();
    fn tree_sitter_tokens_dialect(dialect: u32) -> *const ();
}

/// `scanner.c` の `Dialect` の、`dialect` 番目の言語。
fn language(dialect: u32) -> *const () {
    static INIT: Once = Once::new();
    // SAFETY: 言語の並びは、ここで 1 度だけ書き、後は読むだけ。
    INIT.call_once(|| unsafe { tree_sitter_tokens_init() });
    // SAFETY: 並びは書き終えていて、`dialect` は下の表にある番号だけ。
    unsafe { tree_sitter_tokens_dialect(dialect) }
}

/// 言語の定数を、`scanner.c` の `Dialect` の番号で作る。
macro_rules! languages {
    ($($name:ident = $dialect:literal,)*) => {
        $(pub const $name: LanguageFn = {
            extern "C" fn get() -> *const () {
                language($dialect)
            }
            // SAFETY: `get` は、いつまでも残る `TSLanguage` へのポインタを返す。
            unsafe { LanguageFn::from_raw(get) }
        };)*
    };
}

languages! {
    JAVA = 0,
    KOTLIN = 1,
    SWIFT = 2,
    CSHARP = 3,
    CPP = 4,
    DART = 5,
    SQL = 6,
}

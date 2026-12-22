//! Blade（Laravel のテンプレート）の tree-sitter の文法。
//!
//! 文法は `grammar.js` と `src/scanner.c` に書き、`src/parser.c` は生成する。変えたら、このクレートの
//! ディレクトリで `npx tree-sitter-cli@0.25.10 generate` を実行し、`parser.c` もコミットする。

use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_blade() -> *const ();
}

/// Blade の文法。
// SAFETY: `tree_sitter_blade` は、tree-sitter が生成した、文法の表へのポインタを返す関数。
pub const LANGUAGE: LanguageFn = unsafe { LanguageFn::from_raw(tree_sitter_blade) };

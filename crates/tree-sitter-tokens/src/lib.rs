//! 似た言語で共有する、字句だけの tree-sitter の文法。
//!
//! 文法は `grammar.js` と `src/scanner.c` に書き、`src/parser.c` は生成する。`grammar.js` を変えたら、この
//! クレートのディレクトリで `npx tree-sitter-cli@0.25.10 generate` を実行し、`parser.c` もコミットする。

use std::ffi::c_void;
use std::ops::Range;
use std::sync::Once;

use tree_sitter_language::LanguageFn;

unsafe extern "C" {
    fn tree_sitter_tokens_init();
    fn tree_sitter_tokens_dialect(dialect: u32) -> *const ();
    fn tree_sitter_tokens_read(
        dialect: u32,
        source: *const u8,
        length: u32,
        context: *mut c_void,
        emit: extern "C" fn(*mut c_void, u32, u32, u32),
    );
}

fn initialize() {
    static INIT: Once = Once::new();
    // SAFETY: 言語の並びは、ここで 1 度だけ書き、後は読むだけ。
    INIT.call_once(|| unsafe { tree_sitter_tokens_init() });
}

/// `scanner.c` の `Dialect` の、`dialect` 番目の言語。
fn language(dialect: u32) -> *const () {
    initialize();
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
    RUBY = 7,
}

/// 語の種類。色を付けるための細かい違いは分けない。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Comment,
    /// 文字列の、式を除いた部分。`\n` などを含む。
    String,
    /// 文字列の中の式の、始まりか終わりの区切り。
    Interpolation,
    Number,
    Annotation,
    /// `#if` の `#if`。
    Directive,
    Name,
    Punctuation,
}

/// `read` で読める言語。値は、`scanner.c` の `Dialect` の番号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Java = 0,
    Kotlin = 1,
    CSharp = 3,
}

/// `source` の語を、書かれた順に `each` に渡す。構文木を作らないので、解析するよりずっと速い。
/// 4 GiB を超える本文は読まない。
pub fn read<F: FnMut(TokenKind, Range<u32>)>(source: &str, dialect: Dialect, mut each: F) {
    extern "C" fn emit<F: FnMut(TokenKind, Range<u32>)>(
        context: *mut c_void,
        kind: u32,
        start: u32,
        end: u32,
    ) {
        // `scanner.c` の `TokenType` の順番。
        let kind = match kind {
            0 => TokenKind::Comment,
            1 | 2 => TokenKind::String,
            3 => TokenKind::Interpolation,
            4 => TokenKind::Number,
            5 => TokenKind::Annotation,
            6 => TokenKind::Directive,
            14 => TokenKind::Punctuation,
            _ => TokenKind::Name,
        };
        // SAFETY: `context` は、下で渡した `each`。読み終えるまで、ほかからは触らない。
        let each = unsafe { &mut *context.cast::<F>() };
        each(kind, start..end);
    }
    let Ok(length) = u32::try_from(source.len()) else {
        return;
    };
    initialize();
    // SAFETY: `source` は `length` バイトの正しい UTF-8。`emit` は、この呼び出しの間だけ呼ばれる。
    unsafe {
        tree_sitter_tokens_read(
            dialect as u32,
            source.as_ptr(),
            length,
            (&raw mut each).cast(),
            emit::<F>,
        );
    }
}

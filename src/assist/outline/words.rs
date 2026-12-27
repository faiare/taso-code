//! 語の種類。宣言を読むのに要る分だけを、言語ごとに分ける。

use super::super::AssistLanguage;

/// 言語ごとの語。二分探索で探すので、並べ替えておく。
struct Words {
    /// 名前にも型にも使えない語。
    reserved: &'static [&'static str],
    /// 型としてだけ使える語。
    builtin_types: &'static [&'static str],
    /// 名前には使えるが、型には見えない語（`await foo`・`orderby x`）。
    contextual: &'static [&'static str],
}

const JAVA: Words = Words {
    reserved: &[
        "abstract",
        "assert",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "do",
        "else",
        "enum",
        "extends",
        "false",
        "final",
        "finally",
        "for",
        "goto",
        "if",
        "implements",
        "import",
        "instanceof",
        "interface",
        "native",
        "new",
        "null",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "static",
        "strictfp",
        "super",
        "switch",
        "synchronized",
        "this",
        "throw",
        "throws",
        "transient",
        "true",
        "try",
        "volatile",
        "while",
    ],
    builtin_types: &[
        "boolean", "byte", "char", "double", "float", "int", "long", "short", "var", "void",
    ],
    contextual: &["permits", "record", "sealed", "when", "yield"],
};

const KOTLIN: Words = Words {
    reserved: &[
        "as",
        "break",
        "class",
        "continue",
        "do",
        "else",
        "false",
        "for",
        "fun",
        "if",
        "in",
        "interface",
        "is",
        "null",
        "object",
        "package",
        "return",
        "super",
        "this",
        "throw",
        "true",
        "try",
        "typealias",
        "typeof",
        "val",
        "var",
        "when",
        "while",
    ],
    builtin_types: &[],
    contextual: &[],
};

const CSHARP: Words = Words {
    reserved: &[
        "abstract",
        "as",
        "base",
        "break",
        "case",
        "catch",
        "checked",
        "class",
        "const",
        "continue",
        "default",
        "delegate",
        "do",
        "else",
        "enum",
        "event",
        "explicit",
        "extern",
        "false",
        "finally",
        "fixed",
        "for",
        "foreach",
        "goto",
        "if",
        "implicit",
        "in",
        "interface",
        "internal",
        "is",
        "lock",
        "namespace",
        "new",
        "null",
        "operator",
        "out",
        "override",
        "params",
        "private",
        "protected",
        "public",
        "readonly",
        "ref",
        "return",
        "sealed",
        "sizeof",
        "stackalloc",
        "static",
        "struct",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "typeof",
        "unchecked",
        "unsafe",
        "using",
        "virtual",
        "volatile",
        "while",
    ],
    builtin_types: &[
        "bool", "byte", "char", "decimal", "double", "dynamic", "float", "int", "long", "nint",
        "nuint", "object", "sbyte", "short", "string", "uint", "ulong", "ushort", "var", "void",
    ],
    contextual: &[
        "and",
        "ascending",
        "async",
        "await",
        "by",
        "descending",
        "equals",
        "file",
        "from",
        "get",
        "group",
        "init",
        "into",
        "join",
        "let",
        "not",
        "on",
        "or",
        "orderby",
        "partial",
        "record",
        "required",
        "scoped",
        "select",
        "set",
        "when",
        "where",
        "with",
        "yield",
    ],
};

fn words(language: AssistLanguage) -> &'static Words {
    match language {
        AssistLanguage::Java => &JAVA,
        AssistLanguage::Kotlin => &KOTLIN,
        AssistLanguage::CSharp => &CSHARP,
    }
}

/// 名前にも型にも使えない語か。
pub fn is_reserved(language: AssistLanguage, word: &str) -> bool {
    words(language).reserved.binary_search(&word).is_ok()
}

/// 型としてだけ使える語か。
pub fn is_builtin_type(language: AssistLanguage, word: &str) -> bool {
    words(language).builtin_types.binary_search(&word).is_ok()
}

/// 宣言の名前に使える語か。
pub fn is_free(language: AssistLanguage, word: &str) -> bool {
    word != "_" && !is_reserved(language, word) && !is_builtin_type(language, word)
}

/// 型の始まりになる語か。
pub fn is_type(language: AssistLanguage, word: &str) -> bool {
    word != "_"
        && !is_reserved(language, word)
        && words(language).contextual.binary_search(&word).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_sorted() {
        for words in [JAVA, KOTLIN, CSHARP] {
            assert!(words.reserved.is_sorted());
            assert!(words.builtin_types.is_sorted());
            assert!(words.contextual.is_sorted());
        }
    }
}

//! ステートメント補完。

use super::{apply, parse};
use crate::editing::statement::complete;

#[track_caller]
fn check(language: &'static str, before: &str, after: &str) {
    let (text, selection) = parse(before);
    let change = complete(&text, &[selection[0].start], |_| language, "    ").unwrap();
    assert_eq!(apply(&text, &change), after, "入力: {before:?}");
}

#[test]
fn rust_closes_brackets_and_ends_the_statement() {
    check("rust", "let a = foo(1|", "let a = foo(1);\n|");
    check(
        "rust",
        "fn f() {\n    let a = foo(1|\n}\n",
        "fn f() {\n    let a = foo(1);\n    |\n}\n",
    );
}

#[test]
fn rust_completes_from_the_middle_of_the_line() {
    check("rust", "let a| = foo(\"日本", "let a = foo(\"日本\");\n|");
}

#[test]
fn rust_opens_a_block_after_a_header() {
    check("rust", "if x|", "if x {\n    |\n}");
    check("rust", "    fn f()|", "    fn f() {\n        |\n    }");
    check("rust", "pub struct S|", "pub struct S {\n    |\n}");
}

#[test]
fn rust_ends_a_block_used_as_a_value_with_a_semicolon() {
    check("rust", "let v = match x|", "let v = match x {\n    |\n};");
}

#[test]
fn rust_match_arms_and_struct_fields_end_with_a_comma() {
    check(
        "rust",
        "match x {\n    A => 1|\n}",
        "match x {\n    A => 1,\n    |\n}",
    );
    check(
        "rust",
        "struct S {\n    a: u32|\n}",
        "struct S {\n    a: u32,\n    |\n}",
    );
}

#[test]
fn a_finished_line_only_gets_a_new_line() {
    check("rust", "    let a = 1;|", "    let a = 1;\n    |");
    check("typescript", "f(|);", "f();\n|");
}

#[test]
fn a_trailing_line_comment_stays_after_what_is_added() {
    check("rust", "let a = 1| // メモ", "let a = 1; // メモ\n|");
    check("rust", "let a = foo(1| // )", "let a = foo(1); // )\n|");
    check("php", "$a = 1| # note", "$a = 1; # note\n|");
}

#[test]
fn no_semicolon_is_added_when_the_next_line_continues_with_a_method() {
    check(
        "rust",
        "let a = foo|\n    .bar();",
        "let a = foo\n|\n    .bar();",
    );
}

#[test]
fn no_block_is_added_when_the_next_line_opens_one() {
    check("rust", "if x|\n{\n}", "if x\n{\n    |\n}");
}

#[test]
fn brackets_closed_on_a_later_line_are_not_added() {
    check("rust", "foo(|\n    a,\n);", "foo(\n    |\n    a,\n);");
}

#[test]
fn brackets_in_strings_and_comments_are_ignored() {
    check("rust", "let a = foo(\"(\"|", "let a = foo(\"(\");\n|");
    check(
        "rust",
        "let a = foo(1 /* ( */|",
        "let a = foo(1 /* ( */);\n|",
    );
    check(
        "typescript",
        "const a = f('[', `{`|",
        "const a = f('[', `{`);\n|",
    );
}

#[test]
fn rust_lifetimes_characters_and_raw_strings_are_told_apart() {
    check("rust", "let a = f::<'a>(x|", "let a = f::<'a>(x);\n|");
    check("rust", "let a = g('(', x|", "let a = g('(', x);\n|");
    check("rust", "let a = g('\\'', x|", "let a = g('\\'', x);\n|");
    check("rust", "let s = f(r#\"(\"#|", "let s = f(r#\"(\"#);\n|");
}

#[test]
fn typescript_arrow_functions_get_a_block_and_a_semicolon() {
    check(
        "typescript",
        "const f = () =>|",
        "const f = () => {\n    |\n};",
    );
}

#[test]
fn typescript_closes_the_quote_and_the_call() {
    for language in ["typescript", "tsx", "javascript"] {
        check(language, "foo(\"a|", "foo(\"a\");\n|");
    }
}

#[test]
fn a_callback_block_closes_the_call_as_well() {
    check(
        "typescript",
        "foo(function () {|",
        "foo(function () {\n    |\n});",
    );
}

#[test]
fn object_properties_end_with_a_comma() {
    check(
        "typescript",
        "const o = {\n    a: 1|\n};",
        "const o = {\n    a: 1,\n    |\n};",
    );
}

#[test]
fn files_written_without_semicolons_get_none() {
    check(
        "typescript",
        "const a = 1\nconst b = 2|\n",
        "const a = 1\nconst b = 2\n|\n",
    );
}

#[test]
fn php_headers_open_blocks_and_statements_get_semicolons() {
    check("php", "if ($a)|", "if ($a) {\n    |\n}");
    check(
        "php",
        "foreach ($a as $b|",
        "foreach ($a as $b) {\n    |\n}",
    );
    check("php", "$a = 1|", "$a = 1;\n|");
}

#[test]
fn a_case_label_ends_with_a_colon_and_indents() {
    for language in ["typescript", "php"] {
        check(
            language,
            "switch (a) {\n    case 1|\n}",
            "switch (a) {\n    case 1:\n        |\n}",
        );
    }
}

#[test]
fn css_declarations_get_a_semicolon_and_selectors_a_block() {
    check(
        "css",
        ".a {\n    color: red|\n}",
        ".a {\n    color: red;\n    |\n}",
    );
    check("css", ".btn|", ".btn {\n    |\n}");
}

#[test]
fn json_adds_a_comma_only_when_another_item_follows() {
    check(
        "json",
        "{\n    \"a\": 1|\n    \"b\": 2\n}",
        "{\n    \"a\": 1,\n    |\n    \"b\": 2\n}",
    );
    check("json", "{\n    \"a\": 1|\n}", "{\n    \"a\": 1\n    |\n}");
}

#[test]
fn python_headers_get_a_colon_and_an_indented_line() {
    check("python", "if x|", "if x:\n    |");
    check("python", "    def f():|", "    def f():\n        |");
    check("python", "x = 1|", "x = 1\n|");
}

#[test]
fn an_unknown_language_only_gets_a_new_line_with_the_same_indent() {
    check("text", "    he|llo(\n", "    hello(\n    |\n");
    check("text", "|", "\n|");
}

#[test]
fn an_empty_text_only_gets_a_new_line() {
    check("rust", "|", "\n|");
}

#[test]
fn c_ends_statements_and_opens_blocks() {
    for (before, after) in [
        ("    printf(\"%d\", a|", "    printf(\"%d\", a);\n    |"),
        ("    char c = 'a|", "    char c = 'a';\n    |"),
        (
            "    struct point origin|",
            "    struct point origin;\n    |",
        ),
        ("if (a|", "if (a) {\n    |\n}"),
        ("int main(void|", "int main(void) {\n    |\n}"),
        (
            "static char *name(int a)|",
            "static char *name(int a) {\n    |\n}",
        ),
        ("extern int f(void)|", "extern int f(void);\n|"),
        ("MODULE_LICENSE(\"GPL|", "MODULE_LICENSE(\"GPL\");\n|"),
        ("struct point|", "struct point {\n    |\n};"),
        ("typedef struct {|", "typedef struct {\n    |\n};"),
        ("int a[] = {1, 2|", "int a[] = {1, 2};\n|"),
        ("#include <stdio.h>|", "#include <stdio.h>\n|"),
        (
            "switch (a) {\ncase 1|\n}",
            "switch (a) {\ncase 1:\n    |\n}",
        ),
        (
            "enum color {\n    RED|\n};",
            "enum color {\n    RED,\n    |\n};",
        ),
        (
            "void f(void) {\n    int x = g(1|\n}",
            "void f(void) {\n    int x = g(1);\n    |\n}",
        ),
        (
            "do {\n    a();\n} while (a|",
            "do {\n    a();\n} while (a);\n|",
        ),
    ] {
        check("c", before, after);
    }
}

#[test]
fn java_csharp_and_dart_open_blocks_and_end_statements() {
    for (language, before, after) in [
        ("java", "foo(\"a|", "foo(\"a\");\n|"),
        ("java", "if (a|", "if (a) {\n    |\n}"),
        ("java", "@Override|", "@Override\n|"),
        ("java", "public class A|", "public class A {\n    |\n}"),
        (
            "java",
            "class A {\n    void f() throws E|\n}",
            "class A {\n    void f() throws E {\n        |\n    }\n}",
        ),
        (
            "java",
            "class A {\n    abstract void f()|\n}",
            "class A {\n    abstract void f();\n    |\n}",
        ),
        (
            "java",
            "interface A {\n    void f()|\n}",
            "interface A {\n    void f();\n    |\n}",
        ),
        (
            "java",
            "enum A {\n    RED|\n}",
            "enum A {\n    RED,\n    |\n}",
        ),
        (
            "java",
            "enum A {\n    RED;\n    int x|\n}",
            "enum A {\n    RED;\n    int x;\n    |\n}",
        ),
        (
            "java",
            "Runnable r = () ->|",
            "Runnable r = () -> {\n    |\n};",
        ),
        (
            "java",
            "switch (a) {\n    case 1 -> f()|\n}",
            "switch (a) {\n    case 1 -> f();\n    |\n}",
        ),
        (
            "java",
            "String a = \"\"\"\n    if (x \"y\n    \"\"\";\nfoo(|",
            "String a = \"\"\"\n    if (x \"y\n    \"\"\";\nfoo();\n|",
        ),
        ("csharp", "using System|", "using System;\n|"),
        (
            "csharp",
            "using (var a = b|",
            "using (var a = b) {\n    |\n}",
        ),
        (
            "csharp",
            "foreach (var a in b|",
            "foreach (var a in b) {\n    |\n}",
        ),
        ("csharp", "[Serializable]|", "[Serializable]\n|"),
        ("csharp", "Console.WriteLine(a|", "Console.WriteLine(a);\n|"),
        ("csharp", "namespace A|", "namespace A {\n    |\n}"),
        ("dart", "void main()|", "void main() {\n    |\n}"),
        ("dart", "await load(a|", "await load(a);\n|"),
        ("dart", "final a = 'b|", "final a = 'b';\n|"),
    ] {
        check(language, before, after);
    }
}

#[test]
fn kotlin_and_swift_get_no_semicolons() {
    for (language, before, after) in [
        ("kotlin", "val a = f(\"b|", "val a = f(\"b\")\n|"),
        (
            "kotlin",
            "fun f(a: Int = 1): Int|",
            "fun f(a: Int = 1): Int {\n    |\n}",
        ),
        ("kotlin", "fun f(a: Int) = a|", "fun f(a: Int) = a\n|"),
        (
            "kotlin",
            "data class A(val b: Int|",
            "data class A(val b: Int)\n|",
        ),
        ("kotlin", "class A : B()|", "class A : B() {\n    |\n}"),
        ("kotlin", "val a = when (b|", "val a = when (b) {\n    |\n}"),
        (
            "kotlin",
            "interface A {\n    fun f()|\n}",
            "interface A {\n    fun f()\n    |\n}",
        ),
        (
            "kotlin",
            "enum class A {\n    RED|\n}",
            "enum class A {\n    RED,\n    |\n}",
        ),
        (
            "swift",
            "func f(a: Int) -> Int|",
            "func f(a: Int) -> Int {\n    |\n}",
        ),
        ("swift", "if let a = b|", "if let a = b {\n    |\n}"),
        ("swift", "guard let a else|", "guard let a else {\n    |\n}"),
        ("swift", "let a = [1, 2|", "let a = [1, 2]\n|"),
        (
            "swift",
            "switch a {\n    case .b|\n}",
            "switch a {\n    case .b:\n        |\n}",
        ),
        (
            "swift",
            "enum A {\n    case b|\n}",
            "enum A {\n    case b\n    |\n}",
        ),
    ] {
        check(language, before, after);
    }
}

#[test]
fn cpp_ends_types_with_a_semicolon() {
    for (before, after) in [
        ("class A : public B|", "class A : public B {\n    |\n};"),
        ("enum class A|", "enum class A {\n    |\n};"),
        ("namespace a::b|", "namespace a::b {\n    |\n}"),
        ("template <typename T>|", "template <typename T>\n|"),
        ("int A::f() const|", "int A::f() const {\n    |\n}"),
        ("A::A(int x|", "A::A(int x) {\n    |\n}"),
        ("std::cout << a|", "std::cout << a;\n|"),
        ("try|", "try {\n    |\n}"),
        (
            "class A {\n    int f() const|\n};",
            "class A {\n    int f() const;\n    |\n};",
        ),
    ] {
        check("cpp", before, after);
    }
}

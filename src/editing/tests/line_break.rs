//! 複数の行にわたる文の後の改行。

use std::ops::Range;

use super::{apply, edited, parse};
use crate::editing::TextChange;
use crate::editing::line_break::after_statement;
use crate::languages::comments::region_at;

fn line_break(
    language: &'static str,
    text: &str,
    selections: &[Range<usize>],
) -> Option<TextChange> {
    after_statement(text, selections, |offset| region_at(language, text, offset))
}

#[track_caller]
fn check(language: &'static str, before: &str, after: &str) {
    let (text, selection) = parse(before);
    let change =
        line_break(language, &text, &selection).unwrap_or_else(|| panic!("改行しない: {before:?}"));
    assert_eq!(apply(&text, &change), after, "入力: {before:?}");
}

/// 部品の既定の改行に任せる。
#[track_caller]
fn leaves(language: &'static str, before: &str) {
    let (text, selection) = parse(before);
    assert_eq!(
        line_break(language, &text, &selection),
        None,
        "入力: {before:?}"
    );
}

#[test]
fn a_method_chain_is_followed_by_a_line_indented_like_its_start() {
    check(
        "php",
        "$parentPosts = Post::query()\n    ->with('comments')\n    ->orderBy('position')\n    \
         ->published()\n    ->whereIn('id', $ids->keys())\n    ->get();|",
        "$parentPosts = Post::query()\n    ->with('comments')\n    ->orderBy('position')\n    \
         ->published()\n    ->whereIn('id', $ids->keys())\n    ->get();\n|",
    );
    check(
        "php",
        "class A {\n    public function f() {\n        $posts = Post::query()\n            \
         ->get();|\n    }\n}\n",
        "class A {\n    public function f() {\n        $posts = Post::query()\n            \
         ->get();\n        |\n    }\n}\n",
    );
}

#[test]
fn an_unfinished_statement_is_left_to_the_editor() {
    leaves(
        "php",
        "$parentPosts = Post::query()\n    ->with('comments')\n    \
         ->whereIn('id', $ids->keys())|\n    ->get();",
    );
}

#[test]
fn a_line_already_indented_like_the_start_of_its_statement_is_left_to_the_editor() {
    leaves("php", "$a = 1;|");
    leaves("rust", "fn f() {\n    a();\n    let b = 1;|\n}\n");
    leaves("rust", "fn f() {\n    foo(\n        a,\n    );|\n}\n");
}

#[test]
fn code_after_the_cursor_is_left_to_the_editor() {
    leaves("php", "$a = foo()\n    ->bar();| $b = 1;");
    leaves("php", "$a = foo()\n    ->bar()|;");
}

#[test]
fn a_selection_is_left_to_the_editor() {
    leaves("php", "$a = foo()\n    |->bar();|");
}

#[test]
fn a_semicolon_in_a_for_header_does_not_end_a_statement() {
    leaves(
        "typescript",
        "for (let i = 0;\n    i < n;|\n    i++) {\n}\n",
    );
}

#[test]
fn a_semicolon_in_a_string_or_a_comment_does_not_end_a_statement() {
    leaves("rust", "let a = \"x\n    y;|");
    leaves("typescript", "const a = b\n    // c;|");
    leaves("typescript", "const a = b\n    /* c;|\n    */");
}

#[test]
fn languages_without_statement_semicolons_are_left_to_the_editor() {
    leaves("python", "a = b \\\n    .c();|");
    leaves("toml", "a = [\n    1];|");
}

#[test]
fn a_line_comment_after_the_semicolon_is_passed_over() {
    check(
        "rust",
        "let a = b\n    .c(); // メモ|",
        "let a = b\n    .c(); // メモ\n|",
    );
}

#[test]
fn spaces_after_the_cursor_do_not_stop_the_line_break() {
    let (text, selection) = parse("let a = b\n    .c();|  ");
    let change = line_break("rust", &text, &selection).unwrap();
    assert!(apply(&text, &change).starts_with("let a = b\n    .c();\n|"));
}

#[test]
fn the_statement_starts_after_the_previous_statement_or_block() {
    check(
        "rust",
        "fn f() {\n    let a = 1;\n    let b = a\n        .pow(2);|\n}\n",
        "fn f() {\n    let a = 1;\n    let b = a\n        .pow(2);\n    |\n}\n",
    );
    check(
        "rust",
        "fn f() {\n    if a {\n        b();\n    }\n    c()\n        .d();|\n}\n",
        "fn f() {\n    if a {\n        b();\n    }\n    c()\n        .d();\n    |\n}\n",
    );
    check(
        "php",
        "<?php\n$a = foo()\n    ->bar();|",
        "<?php\n$a = foo()\n    ->bar();\n|",
    );
}

#[test]
fn the_statement_after_a_case_label_keeps_the_indent_of_the_body() {
    for label in ["case 'x':", "default:"] {
        check(
            "typescript",
            &format!("switch (x) {{\n    {label}\n        a()\n            .b();|\n}}\n"),
            &format!("switch (x) {{\n    {label}\n        a()\n            .b();\n        |\n}}\n"),
        );
    }
}

#[test]
fn comments_attributes_and_preprocessor_lines_are_not_part_of_the_statement() {
    // 文より浅い行を、文の始まりにしない。
    check(
        "rust",
        "fn f() {\n// メモ\n    a()\n        .b();|\n}\n",
        "fn f() {\n// メモ\n    a()\n        .b();\n    |\n}\n",
    );
    check(
        "php",
        "class A {\n#[Attr]\n    public $a = [\n        1,\n        ];|\n}\n",
        "class A {\n#[Attr]\n    public $a = [\n        1,\n        ];\n    |\n}\n",
    );
    check(
        "c",
        "void f() {\n#ifdef A\n    a = b +\n        c;|\n#endif\n}\n",
        "void f() {\n#ifdef A\n    a = b +\n        c;\n    |\n#endif\n}\n",
    );
}

#[test]
fn a_closure_in_the_chain_does_not_start_a_new_statement() {
    check(
        "php",
        "$a = $q\n    ->where(function ($q) {\n        $q->b();\n    })\n    ->get();|",
        "$a = $q\n    ->where(function ($q) {\n        $q->b();\n    })\n    ->get();\n|",
    );
}

#[test]
fn other_languages_with_semicolons_work_the_same() {
    check(
        "typescript",
        "const a = b\n    .map((x) => x)\n    .join();|",
        "const a = b\n    .map((x) => x)\n    .join();\n|",
    );
    check(
        "java",
        "class A {\n    void f() {\n        list.stream()\n            .toList();|\n    }\n}\n",
        "class A {\n    void f() {\n        list.stream()\n            .toList();\n        \
         |\n    }\n}\n",
    );
}

#[test]
fn the_script_in_html_is_read_as_javascript() {
    check(
        "html",
        "<script>\n  a()\n    .b();|\n</script>\n",
        "<script>\n  a()\n    .b();\n  |\n</script>\n",
    );
}

/// 置き換えた後の本文と、カーソルの位置。
fn line_break_with_cursors(text: &str, cursors: &[usize]) -> Option<(String, Vec<usize>)> {
    let selections: Vec<_> = cursors.iter().map(|&at| at..at).collect();
    let change = line_break("rust", text, &selections)?;
    let new = edited(text, &change);
    let cursors = change.selections.iter().map(|range| range.start).collect();
    Some((new, cursors))
}

#[test]
fn every_cursor_breaks_its_line_only_when_all_of_them_can() {
    let text = "let a = b\n    .c();\nlet d = e\n    .f();\n";
    let first = text.find(".c();").unwrap() + ".c();".len();
    let second = text.find(".f();").unwrap() + ".f();".len();
    let expected = "let a = b\n    .c();\n\nlet d = e\n    .f();\n\n";
    assert_eq!(
        line_break_with_cursors(text, &[first, second]),
        Some((expected.to_owned(), vec![first + 1, second + 2]))
    );

    let unfinished = text.find("= e").unwrap() + "= e".len();
    assert_eq!(line_break_with_cursors(text, &[first, unfinished]), None);
}

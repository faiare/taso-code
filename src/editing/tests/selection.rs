//! 選択範囲の拡張と縮小。

use std::ops::Range;

use crate::editing::selection::{Expansions, Selections, expand};

/// `|` をカーソル、`«` と `»` を選択の両端として読む。
fn parse(marked: &str) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut selections = Vec::new();
    let mut start = 0;
    for ch in marked.chars() {
        match ch {
            '|' => selections.push(text.len()..text.len()),
            '«' => start = text.len(),
            '»' => selections.push(start..text.len()),
            _ => text.push(ch),
        }
    }
    (text, selections)
}

/// 全体になるまで広げ、選んだ文字列を順に返す。必ず広がることも確かめる。
#[track_caller]
fn steps(language: &'static str, marked: &str) -> Vec<String> {
    let (text, mut selections) = parse(marked);
    let mut steps = Vec::new();
    while let Some(wider) = expand(&text, &selections, language) {
        let ([before], [after]) = (&selections[..], &wider[..]) else {
            panic!("選択は 1 つのはず: {wider:?}");
        };
        assert!(
            after.start <= before.start && before.end <= after.end && after.len() > before.len(),
            "広がっていない: {before:?} → {after:?}"
        );
        steps.push(text[after.clone()].to_owned());
        selections = wider;
    }
    let whole = 0..text.len();
    assert_eq!(selections, [whole], "全体で終わっていない");
    steps
}

/// 最初の何段かが `expected` と同じか。
#[track_caller]
fn check(language: &'static str, marked: &str, expected: &[&str]) {
    let steps = steps(language, marked);
    let shown = &steps[..expected.len().min(steps.len())];
    assert_eq!(shown, expected, "入力: {marked:?}、すべて: {steps:#?}");
}

/// 全体までのすべての段が `expected` と同じか。
#[track_caller]
fn check_all(language: &'static str, marked: &str, expected: &[&str]) {
    assert_eq!(steps(language, marked), expected, "入力: {marked:?}");
}

#[test]
fn a_word_grows_to_the_call_the_statement_the_block_and_the_file() {
    check_all(
        "rust",
        "use a;\n\nfn main() {\n    let x = foo.bar(va|lue, 1).baz();\n    done();\n}\n",
        &[
            "value",
            "value, 1",
            "(value, 1)",
            "foo.bar(value, 1)",
            "foo.bar(value, 1).baz()",
            "let x = foo.bar(value, 1).baz();",
            "let x = foo.bar(value, 1).baz();\n    done();",
            "{\n    let x = foo.bar(value, 1).baz();\n    done();\n}",
            "fn main() {\n    let x = foo.bar(value, 1).baz();\n    done();\n}",
            "use a;\n\nfn main() {\n    let x = foo.bar(value, 1).baz();\n    done();\n}\n",
        ],
    );
}

#[test]
fn a_string_is_selected_without_and_then_with_its_quotes() {
    check_all(
        "typescript",
        "f('a |b(', 2);",
        &[
            "b",
            "a b(",
            "'a b('",
            "'a b(', 2",
            "('a b(', 2)",
            "f('a b(', 2)",
            "f('a b(', 2);",
        ],
    );
    check("rust", "f(r#\"a \"|b\"#);", &["b", "a \"b", "r#\"a \"b\"#"]);
    check(
        "php",
        "$a = \"x \\\" y|\";",
        &["y", "x \\\" y", "\"x \\\" y\""],
    );
    check("rust", "f(\"|\");", &["\"\"", "(\"\")"]);
}

#[test]
fn multibyte_text_is_never_split() {
    check_all(
        "typescript",
        "表示('日本|語 😀', 値);\n",
        &[
            "日本語",
            "日本語 😀",
            "'日本語 😀'",
            "'日本語 😀', 値",
            "('日本語 😀', 値)",
            "表示('日本語 😀', 値)",
            "表示('日本語 😀', 値);",
            "表示('日本語 😀', 値);\n",
        ],
    );
    check("text", "あ い|う\n😀", &["いう", "あ いう"]);
    check("text", "あ\n😀| か\n", &["😀 か"]);
}

#[test]
fn an_argument_is_selected_before_all_of_them() {
    check(
        "rust",
        "f(a, b| + c, d);",
        &["b", "b + c", "a, b + c, d", "(a, b + c, d)"],
    );
    // 型引数の途中の `,` では分けない。
    check(
        "rust",
        "fn f(m: Map<K|, V>, n: N) {}",
        &["K", "m: Map<K, V>, n: N"],
    );
}

#[test]
fn a_header_grows_to_the_whole_statement_with_its_block() {
    check(
        "typescript",
        "a();\nif (x|) {\n  b();\n} else {\n  c();\n}\nd();\n",
        &["x", "(x)", "if (x) {\n  b();\n} else {\n  c();\n}"],
    );
    check(
        "typescript",
        "a();\nif (x) {\n  b|();\n} else {\n  c();\n}\nd();\n",
        &[
            "b",
            "b()",
            "b();",
            "{\n  b();\n}",
            "if (x) {\n  b();\n} else {\n  c();\n}",
        ],
    );
}

#[test]
fn a_statement_over_several_lines_is_one_step() {
    check(
        "rust",
        "a();\nlet x = foo\n    .ba|r()\n    .baz();\nb();\n",
        &[
            "bar",
            "bar()",
            ".bar()",
            "let x = foo\n    .bar()\n    .baz();",
        ],
    );
}

#[test]
fn comments_belong_to_the_statement_they_describe() {
    check(
        "rust",
        "a(); // 前\n/// 説明\n#[test]\nfn b|() {}\n\nfn c() {}\n",
        &["b", "b()", "fn b() {}", "/// 説明\n#[test]\nfn b() {}"],
    );
    check(
        "rust",
        "a(); // it's (a| b\nb();\n",
        &[
            "a",
            "it's (a b",
            " it's (a b",
            "// it's (a b",
            "a(); // it's (a b",
        ],
    );
    check(
        "css",
        "a {\n  /* x| y */\n}\n",
        &["x", "x y", " x y ", "/* x y */"],
    );
}

#[test]
fn names_with_marks_are_joined() {
    check(
        "php",
        "$this->na|me = 1;",
        &["name", "$this->name", "$this->name = 1;"],
    );
    check(
        "css",
        "a {\n  font-si|ze: 1px;\n  color: red;\n}\n",
        &[
            "size",
            "font-size",
            "font-size: 1px;",
            "font-size: 1px;\n  color: red;",
        ],
    );
    check(
        "rust",
        "let v = vec![a|, b];",
        &["a", "a, b", "[a, b]", "vec![a, b]"],
    );
    check("rust", "for i in 0..1|0 {}", &["10", "for i in 0..10 {}"]);
}

#[test]
fn broken_brackets_do_not_stop_the_expansion() {
    check_all(
        "rust",
        "fn a() {\n    b(c|\n",
        &["c", "b(c", "fn a() {\n    b(c", "fn a() {\n    b(c\n"],
    );
    check(
        "rust",
        "fn a() {\n    b(c|;\n}\n",
        &["c", "b(c;", "{\n    b(c;\n}"],
    );
    check_all("typescript", "a) b| }", &["b", "a) b }"]);
}

#[test]
fn a_language_without_a_scanner_grows_by_its_indentation() {
    check_all(
        "python",
        "import a\n\ndef f(x):\n    y = 'it s|'  # don't (\n    return y\n\nb = 1\n",
        &[
            "s",
            "it s",
            "'it s'",
            "y = 'it s'  # don't (",
            "y = 'it s'  # don't (\n    return y",
            "def f(x):\n    y = 'it s'  # don't (\n    return y",
            "import a\n\ndef f(x):\n    y = 'it s'  # don't (\n    return y\n\nb = 1",
            "import a\n\ndef f(x):\n    y = 'it s'  # don't (\n    return y\n\nb = 1\n",
        ],
    );
    check(
        "text",
        "I don't think| it's\nb",
        &["think", "I don't think it's"],
    );
    check(
        "yaml",
        "a:\n  b: http://x|/y\n  c: 1\nd: 2\n",
        &[
            "x",
            "b: http://x/y",
            "b: http://x/y\n  c: 1",
            "a:\n  b: http://x/y\n  c: 1",
        ],
    );
}

#[test]
fn embedded_code_is_read_in_its_own_language() {
    let script = "<div>\n  <p>a</p>\n</div>\n<script>\nf(a|); // it's\ng();\n</script>\n";
    check(
        "html",
        script,
        &[
            "a",
            "(a)",
            "f(a)",
            "f(a);",
            "f(a); // it's",
            "f(a); // it's\ng();",
        ],
    );
    check(
        "html",
        "<b>\n  <p>a|</p>\n  <i></i>\n</b>\n<hr>\n",
        &[
            "a",
            "<p>a</p>",
            "<p>a</p>\n  <i></i>",
            "<b>\n  <p>a</p>\n  <i></i>\n</b>",
        ],
    );
}

#[test]
fn an_astro_frontmatter_is_read_as_typescript() {
    check(
        "astro",
        "---\nf(a|); // it's\ng();\n---\n<p>don't</p>\n",
        &[
            "a",
            "(a)",
            "f(a)",
            "f(a);",
            "f(a); // it's",
            "f(a); // it's\ng();",
        ],
    );
}

#[test]
fn a_place_without_a_word_still_grows() {
    check(
        "rust",
        "fn a() {\n    b();\n|\n    c();\n}\n",
        &["b();\n\n    c();", "{\n    b();\n\n    c();\n}"],
    );
    check("rust", "{\n|    a();\n}\n", &["    a();"]);
    check("rust", "f(|);", &["()", "f()", "f();"]);
    // 括弧をまたいだ選択。
    check("rust", "a(b«); c»(d);\ne();\n", &["a(b); c(d);"]);
    assert_eq!(steps("rust", "|"), Vec::<String>::new());
}

#[test]
fn every_selection_grows_and_overlapping_ones_become_one() {
    let (text, cursors) = parse("f(a|, b|);\ng(c|);\n");
    let selected = |ranges: &[Range<usize>]| -> Vec<String> {
        ranges
            .iter()
            .map(|range| text[range.clone()].to_owned())
            .collect()
    };
    let words = expand(&text, &cursors, "rust").unwrap();
    assert_eq!(selected(&words), ["a", "b", "c"]);
    let contents = expand(&text, &words, "rust").unwrap();
    assert_eq!(selected(&contents), ["a, b", "(c)"]);
}

#[test]
fn the_selection_with_the_active_one_stays_first() {
    let (text, mut cursors) = parse("a|b c|d e|f");
    cursors.rotate_left(1);
    let words = expand(&text, &cursors, "text").unwrap();
    assert_eq!(words[0], 3..5);
    let whole = vec![Range { start: 0, end: 8 }];
    assert_eq!(expand(&text, &words, "text"), Some(whole.clone()));
    assert_eq!(expand(&text, &whole, "text"), None);
}

#[test]
fn shrinking_goes_back_until_the_selections_change() {
    let cursor = |at: usize| -> Selections { vec![(at..at, false)] };
    let range = |range: Range<usize>| -> Selections { vec![(range, false)] };
    let mut expansions = Expansions::default();
    expansions.expanded(cursor(1), range(0..3));
    expansions.expanded(range(0..3), range(0..9));

    expansions.selections_changed(&range(0..9));
    assert_eq!(expansions.shrink(), Some(range(0..3)));
    expansions.selections_changed(&range(0..3));
    assert_eq!(expansions.shrink(), Some(cursor(1)));
    assert_eq!(expansions.shrink(), None);

    expansions.expanded(cursor(1), range(0..3));
    expansions.selections_changed(&cursor(2));
    assert_eq!(expansions.shrink(), None);
}

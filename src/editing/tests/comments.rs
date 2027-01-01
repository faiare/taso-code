//! コメントにする・戻す。

use super::{apply, edited, parse};
use crate::editing::comments::{toggle_block, toggle_lines};
use crate::languages::comments::{comment_syntax, language_at, region_at};

fn lines(language: &str, marked: &str) -> Option<String> {
    let (text, selection) = parse(marked);
    toggle_lines(&text, &selection, |_| comment_syntax(language))
        .map(|change| apply(&text, &change))
}

fn block(language: &str, marked: &str) -> Option<String> {
    let (text, selection) = parse(marked);
    toggle_block(&text, &selection, |_| comment_syntax(language))
        .map(|change| apply(&text, &change))
}

#[test]
fn commenting_one_line_moves_the_cursor_to_the_next_line() {
    assert_eq!(
        lines("rust", "fn f() {\n    a|();\n    b();\n}").as_deref(),
        Some("fn f() {\n    // a();\n    b|();\n}")
    );
}

#[test]
fn uncommenting_one_line_also_moves_the_cursor_to_the_next_line() {
    assert_eq!(
        lines("rust", "    // a|b\ncd").as_deref(),
        Some("    ab\ncd|")
    );
}

#[test]
fn commenting_the_last_line_keeps_the_cursor_on_its_character() {
    assert_eq!(lines("rust", "a|b").as_deref(), Some("// a|b"));
    assert_eq!(lines("python", "日|本").as_deref(), Some("# 日|本"));
    assert_eq!(lines("rust", "// a|b").as_deref(), Some("a|b"));
}

#[test]
fn an_empty_text_gets_a_comment_mark() {
    assert_eq!(lines("rust", "|").as_deref(), Some("// |"));
}

#[test]
fn marks_go_to_the_shallowest_indent_and_blank_lines_are_skipped() {
    assert_eq!(
        lines("rust", "|    if x {\n\n        y();|\n    }").as_deref(),
        Some("|    // if x {\n\n    //     y();|\n    }")
    );
}

#[test]
fn a_partly_commented_selection_is_commented_again() {
    assert_eq!(
        lines("rust", "|a\n// b|").as_deref(),
        Some("|// a\n// // b|")
    );
}

#[test]
fn a_fully_commented_selection_is_uncommented_ignoring_blank_lines() {
    assert_eq!(
        lines("rust", "|  // a\n\n  //b|").as_deref(),
        Some("|  a\n\n  b|")
    );
}

#[test]
fn a_selection_ending_at_a_line_start_does_not_comment_that_line() {
    assert_eq!(lines("toml", "|a\nb\n|c").as_deref(), Some("|# a\n# b|\nc"));
}

#[test]
fn languages_without_line_comments_wrap_each_line() {
    assert_eq!(
        lines("css", "|  a: b;\n\n  c: d;|").as_deref(),
        Some("|  /* a: b; */\n\n  /* c: d; */|")
    );
    assert_eq!(
        lines("html", "<p>a</p>|").as_deref(),
        Some("<!-- <p>a</p> -->|")
    );
    assert_eq!(
        lines("blade", "|<p>\n</p>|").as_deref(),
        Some("|{{-- <p> --}}\n{{-- </p> --}}|")
    );
}

#[test]
fn toggling_twice_restores_the_text() {
    let cases = [
        ("rust", "  fn f() {\n\n      g();\n  }\n"),
        ("ruby", "def f\n  g\nend\n"),
        ("python", "if x:\n    y = 'あ'\n"),
        ("css", ".a {\n  color: red;\n}\n"),
        ("html", "<div>\n  <p>日本語</p>\n</div>"),
        ("sql", "select 1\n  from t;\n"),
        ("kotlin", "fun f() {\n    g()\n}\n"),
        ("swift", "func f() {\n    g()\n}\n"),
        ("blade", "<div>\n  {{ $a }}\n</div>"),
    ];
    for (language, original) in cases {
        let syntax = |_| comment_syntax(language);
        let everything = 0..original.len();
        let once = toggle_lines(original, &[everything], syntax).unwrap();
        let commented = edited(original, &once);
        assert_ne!(commented, original, "{language}");
        let twice = toggle_lines(&commented, &once.selections, syntax).unwrap();
        let commented = edited(&commented, &twice);
        assert_eq!(commented, original, "{language}");
    }
}

#[test]
fn a_language_without_comments_is_left_alone() {
    assert_eq!(lines("text", "a|"), None);
    assert_eq!(block("text", "|a|"), None);
    assert_eq!(block("python", "|a|"), None);
}

#[test]
fn a_block_comment_wraps_the_selection_and_is_removed_by_toggling_again() {
    assert_eq!(block("rust", "a |b| c").as_deref(), Some("a |/* b */| c"));
    assert_eq!(block("rust", "a |/* b */| c").as_deref(), Some("a |b| c"));
    assert_eq!(lines("sql", "a|").as_deref(), Some("-- a|"));
    assert_eq!(block("sql", "a |b| c").as_deref(), Some("a |/* b */| c"));
    assert_eq!(
        block("html", "|あ\nい|").as_deref(),
        Some("|<!-- あ\nい -->|")
    );
}

#[test]
fn a_block_comment_without_a_selection_wraps_the_content_of_the_line() {
    assert_eq!(
        block("rust", "  ab|c\nd").as_deref(),
        Some("  /* ab|c */\nd")
    );
    assert_eq!(block("rust", "  /* ab|c */").as_deref(), Some("  ab|c"));
}

#[test]
fn script_and_style_blocks_use_the_comments_of_their_language() {
    let text = "<p></p>\n<script>\n  a();\n</script>\n<style>\n  b {}\n</style>\n<p></p>";
    for language in ["html", "vue", "astro", "svelte", "blade"] {
        let syntax_at = |needle: &str| {
            let offset = text.find(needle).unwrap();
            comment_syntax(language_at(language, text, offset))
        };
        assert_eq!(
            syntax_at("a();"),
            comment_syntax("javascript"),
            "{language}"
        );
        assert_eq!(syntax_at("b {}"), comment_syntax("css"), "{language}");
        assert_eq!(language_at(language, text, 0), language);
        assert_eq!(language_at(language, text, text.len()), language);
    }
}

#[test]
fn script_tags_with_attributes_are_recognized() {
    let text = "<script setup lang=\"ts\">\nconst a = 1\n</script>";
    let offset = text.find("const").unwrap();
    assert_eq!(language_at("vue", text, offset), "typescript");
}

#[test]
fn astro_frontmatter_is_typescript() {
    for head in ["", "\n  \n"] {
        let text = format!("{head}---\nconst a = 1;\n---\n<p>b</p>\n");
        let start = head.len() + "---".len();
        let end = text.find("\n---\n<p>").unwrap();
        for offset in [start, text.find("const").unwrap(), end] {
            assert_eq!(language_at("astro", &text, offset), "typescript");
            assert_eq!(
                region_at("astro", &text, offset),
                ("typescript", start..end),
                "{text:?}: {offset}"
            );
        }
        for offset in [0, end + 1, text.find("<p>").unwrap(), text.len()] {
            assert_eq!(language_at("astro", &text, offset), "astro", "{offset}");
        }
    }
}

#[test]
fn an_unclosed_astro_frontmatter_lasts_to_the_end() {
    let text = "---\nconst a = 1;\n<p>b</p>\n";
    for offset in [text.find("<p>").unwrap(), text.len()] {
        assert_eq!(
            region_at("astro", text, offset),
            ("typescript", 3..text.len())
        );
    }
}

#[test]
fn dashes_inside_the_body_are_not_a_frontmatter() {
    for text in ["<p>a</p>\n---\nb\n---\n", "a ---\nb\n"] {
        let offset = text.find('b').unwrap();
        assert_eq!(
            region_at("astro", text, offset),
            ("astro", 0..text.len()),
            "{text:?}"
        );
    }
    // フロントマターの後の `---` は、本文。
    let text = "---\na\n---\n<p></p>\n---\nb\n";
    assert_eq!(language_at("astro", text, text.find('b').unwrap()), "astro");
    // ほかの言語には、フロントマターがない。
    assert_eq!(language_at("html", "---\na\n---\n", 4), "html");
}

#[test]
fn an_astro_script_after_the_frontmatter_is_typescript() {
    let text = "---\nconst a = 1;\n---\n<script>\n  b();\n</script>\n";
    let start = text.find("<script>").unwrap() + "<script>".len();
    let end = text.find("</script>").unwrap();
    let offset = text.find("b()").unwrap();
    assert_eq!(region_at("astro", text, offset), ("typescript", start..end));
}

#[test]
fn other_languages_ignore_tags_in_their_text() {
    let text = "let s = \"<script>\";\n";
    assert_eq!(language_at("rust", text, text.len()), "rust");
}

#[test]
fn wrapping_the_last_line_keeps_the_cursor_on_its_character() {
    assert_eq!(lines("css", "a|b").as_deref(), Some("/* a|b */"));
}

#[test]
fn unwrapping_the_last_line_keeps_the_cursor_on_its_character() {
    assert_eq!(lines("css", "/* a|b */").as_deref(), Some("a|b"));
}

#[test]
fn tags_in_a_string_of_an_astro_frontmatter_do_not_open_a_block() {
    let text = "---\nconst a = \"<script>\" + \"<style>\";\n---\n<p>x</p>\n";
    let offset = text.find("x</p>").unwrap();
    assert_eq!(language_at("astro", text, offset), "astro");
}

#[test]
fn svelte_markup_is_commented_as_html_and_its_script_as_typescript() {
    let text =
        "<script lang=\"ts\" module>\n  a();\n</script>\n<p>{b}</p>\n<style>\n  c {}\n</style>\n";
    for (needle, language) in [("a();", "typescript"), ("{b}", "svelte"), ("c {}", "css")] {
        let offset = text.find(needle).unwrap();
        assert_eq!(language_at("svelte", text, offset), language, "{needle}");
    }
    assert_eq!(
        lines("svelte", "<p>a|</p>").as_deref(),
        Some("<!-- <p>a|</p> -->")
    );
    // `---` は、フロントマターではない。
    assert_eq!(language_at("svelte", "---\na\n---\n", 4), "svelte");
}

#[test]
fn lua_proto_and_cmake_use_their_own_comments() {
    for (language, line, block_comment) in [
        ("lua", "-- a|", "a |--[[b]]| c"),
        ("proto", "// a|", "a |/* b */| c"),
        ("cmake", "# a|", "a |#[[b]]| c"),
    ] {
        assert_eq!(lines(language, "a|").as_deref(), Some(line), "{language}");
        assert_eq!(lines(language, line).as_deref(), Some("a|"), "{language}");
        // 記号の内側の空白は問わない。
        let wrapped = block(language, "a |b| c").unwrap();
        assert_eq!(
            wrapped.replace(' ', ""),
            block_comment.replace(' ', ""),
            "{language}"
        );
        assert_eq!(
            block(language, &wrapped).as_deref(),
            Some("a |b| c"),
            "{language}"
        );
    }
}

#[test]
fn erb_and_ejs_are_commented_as_html() {
    for language in ["erb", "ejs"] {
        assert_eq!(
            lines(language, "<p>a|</p>").as_deref(),
            Some("<!-- <p>a|</p> -->"),
            "{language}"
        );
        assert_eq!(
            block(language, "|<p></p>|").as_deref(),
            Some("|<!-- <p></p> -->|"),
            "{language}"
        );
    }
}

#[test]
fn script_and_style_blocks_of_templates_use_the_comments_of_their_language() {
    let text = "<p></p>\n<script>\n  a();\n</script>\n<style>\n  b {}\n</style>\n<p></p>";
    for language in ["erb", "ejs"] {
        for (needle, expected) in [("a();", "typescript"), ("b {}", "css"), ("<p>", language)] {
            let offset = text.find(needle).unwrap();
            assert_eq!(language_at(language, text, offset), expected, "{needle}");
        }
        assert_eq!(language_at(language, text, text.len()), language);
    }
}

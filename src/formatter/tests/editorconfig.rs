//! `.editorconfig` の読み取りと、最低限の整形。

use super::write;
use crate::formatter::editorconfig::{Style, style_for, tidy, tidy_parts};

/// `config`（`root = true` を付ける）だけのディレクトリでの、`relative` の決まり。
fn style_of(config: &str, relative: &str) -> Style {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".editorconfig",
        &format!("root = true\n{config}"),
    );
    style_for(&root.path().join(relative))
}

#[track_caller]
fn check_pattern(pattern: &str, matching: &[&str], other: &[&str]) {
    let config = format!("[{pattern}]\nindent_size = 3\n");
    for path in matching {
        assert_eq!(
            style_of(&config, path).indent_size,
            Some(3),
            "[{pattern}] は {path} に一致する"
        );
    }
    for path in other {
        assert_eq!(
            style_of(&config, path).indent_size,
            None,
            "[{pattern}] は {path} に一致しない"
        );
    }
}

#[test]
fn every_property_is_read_ignoring_case_and_comments() {
    let style = style_of(
        "# コメント\n; コメント\n\n[*]\nIndent_Style = TAB\nindent_size=2\ntab_width = 8\n\
         trim_trailing_whitespace = false\ninsert_final_newline = True\n",
        "a.rs",
    );
    assert_eq!(
        style,
        Style {
            hard_tabs: Some(true),
            indent_size: Some(2),
            tab_width: Some(8),
            trim_trailing_whitespace: Some(false),
            insert_final_newline: Some(true),
        }
    );
}

#[test]
fn unwritten_and_invalid_values_are_none() {
    assert_eq!(style_of("", "a.rs"), Style::default());
    assert_eq!(
        style_of(
            "[*]\nindent_style = x\nindent_size = many\ninsert_final_newline = yes\n",
            "a.rs"
        ),
        Style::default()
    );
}

#[test]
fn the_width_prefers_the_indent_size_then_the_tab_width() {
    assert_eq!(
        style_of("[*]\nindent_size = 2\ntab_width = 8", "a").width(4),
        2
    );
    assert_eq!(style_of("[*]\ntab_width = 8", "a").width(4), 8);
    assert_eq!(style_of("", "a").width(4), 4);
}

#[test]
fn a_later_section_wins() {
    let style = style_of(
        "[*]\nindent_size = 2\ntab_width = 2\n[*.rs]\nindent_size = 4\n",
        "a.rs",
    );
    assert_eq!(style.indent_size, Some(4));
    assert_eq!(style.tab_width, Some(2));
}

#[test]
fn a_closer_file_wins_and_inherits_the_rest() {
    let root = tempfile::tempdir().unwrap();
    write(
        root.path(),
        ".editorconfig",
        "root = true\n[*]\nindent_size = 2\ntab_width = 2\n",
    );
    write(root.path(), "sub/.editorconfig", "[*]\nindent_size = 4\n");
    let style = style_for(&root.path().join("sub/deeper/a.rs"));
    assert_eq!(style.indent_size, Some(4));
    assert_eq!(style.tab_width, Some(2));
}

#[test]
fn the_search_stops_at_the_root_file() {
    let outer = tempfile::tempdir().unwrap();
    write(outer.path(), ".editorconfig", "[*]\ntab_width = 8\n");
    write(
        outer.path(),
        "project/.editorconfig",
        "root = true\n[*]\nindent_size = 2\n",
    );
    let style = style_for(&outer.path().join("project/a.rs"));
    assert_eq!(style.indent_size, Some(2));
    assert_eq!(style.tab_width, None);
}

#[test]
fn sections_are_relative_to_the_directory_of_their_file() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), ".editorconfig", "root = true\n");
    write(
        root.path(),
        "sub/.editorconfig",
        "[lib/*.rs]\nindent_size = 3\n",
    );
    assert_eq!(
        style_for(&root.path().join("sub/lib/a.rs")).indent_size,
        Some(3)
    );
    assert_eq!(style_for(&root.path().join("lib/a.rs")).indent_size, None);
}

#[test]
fn a_pattern_without_a_slash_matches_at_any_depth() {
    check_pattern("*.rs", &["a.rs", "x/y/a.rs"], &["a.ts", "a.rs/b"]);
    check_pattern("*", &["a", "x/y/日本語.txt"], &[]);
    check_pattern("Makefile", &["Makefile", "x/Makefile"], &["Makefile.am"]);
}

#[test]
fn a_single_star_does_not_cross_directories_but_a_double_star_does() {
    check_pattern("src/*.rs", &["src/a.rs"], &["src/x/a.rs", "x/src/a.rs"]);
    check_pattern("src/**.rs", &["src/a.rs", "src/x/y/a.rs"], &["lib/a.rs"]);
    check_pattern("src/**/*.rs", &["src/a.rs", "src/x/y/a.rs"], &["a.rs"]);
}

#[test]
fn a_question_mark_matches_exactly_one_character() {
    check_pattern("?.rs", &["a.rs", "あ.rs"], &[".rs", "ab.rs"]);
}

#[test]
fn brackets_match_one_of_or_none_of_the_characters() {
    check_pattern("[abc].rs", &["a.rs", "c.rs"], &["d.rs", "ab.rs"]);
    check_pattern("[!abc].rs", &["d.rs"], &["a.rs"]);
}

#[test]
fn braces_list_alternatives_or_a_number_range() {
    check_pattern("*.{js,ts}", &["a.js", "x/a.ts"], &["a.rs", "a.{js,ts}"]);
    check_pattern("{a,b{c,d}}.rs", &["a.rs", "bc.rs", "bd.rs"], &["b.rs"]);
    check_pattern("f{1..3}.txt", &["f1.txt", "f3.txt"], &["f0.txt", "f4.txt"]);
}

fn style(hard_tabs: Option<bool>, indent_size: Option<usize>) -> Style {
    Style {
        hard_tabs,
        indent_size,
        ..Style::default()
    }
}

#[test]
fn trailing_whitespace_is_trimmed_and_the_final_newline_added() {
    assert_eq!(
        tidy("a  \n\t\n日本 \t\nb ", &Style::default(), "rust"),
        "a\n\n日本\nb\n"
    );
}

#[test]
fn an_empty_text_stays_empty() {
    assert_eq!(tidy("", &Style::default(), "rust"), "");
}

#[test]
fn line_endings_are_kept() {
    assert_eq!(tidy("a \r\nb\r\n", &Style::default(), "rust"), "a\r\nb\r\n");
}

#[test]
fn markdown_keeps_trailing_spaces_unless_told_to_trim() {
    assert_eq!(tidy("a  \nb", &Style::default(), "markdown"), "a  \nb\n");
    let trim = Style {
        trim_trailing_whitespace: Some(true),
        ..Style::default()
    };
    assert_eq!(tidy("a  \nb\n", &trim, "markdown"), "a\nb\n");
}

#[test]
fn trimming_and_the_final_newline_can_be_turned_off() {
    let off = Style {
        trim_trailing_whitespace: Some(false),
        insert_final_newline: Some(false),
        ..Style::default()
    };
    assert_eq!(tidy("a  \nb ", &off, "rust"), "a  \nb ");
}

#[test]
fn indentation_is_left_alone_without_an_indent_style() {
    assert_eq!(
        tidy("\ta\n  b\n", &style(None, Some(4)), "rust"),
        "\ta\n  b\n"
    );
}

#[test]
fn tabs_are_converted_to_spaces_only_in_the_indentation() {
    assert_eq!(
        tidy("\t\ta\tb\n", &style(Some(false), Some(2)), "rust"),
        "    a\tb\n"
    );
    let wide = Style {
        tab_width: Some(8),
        ..style(Some(false), Some(4))
    };
    assert_eq!(tidy("\ta\n", &wide, "rust"), "        a\n");
}

#[test]
fn spaces_are_converted_to_tabs_keeping_the_remainder() {
    assert_eq!(
        tidy(
            "        a\n      b  c\n",
            &style(Some(true), Some(4)),
            "rust"
        ),
        "\t\ta\n\t  b  c\n"
    );
}

#[test]
fn makefile_indentation_is_never_converted() {
    assert_eq!(
        tidy("a:\n\techo  \n", &style(Some(false), Some(4)), "make"),
        "a:\n\techo\n"
    );
}

#[test]
fn tidying_parts_leaves_the_other_lines() {
    let style = Style {
        hard_tabs: Some(false),
        indent_size: Some(2),
        ..Style::default()
    };
    let text = "\ta  \n\tb  \n\tc  \n\td  ";
    let second = 6..7;
    assert_eq!(
        tidy_parts(text, &[second], &style, "text"),
        "\ta  \n  b\n\tc  \n\td  "
    );
    // 最後の改行は、最後の行を選んだときだけ足す。
    assert_eq!(
        tidy_parts(text, &[1..2, 16..17], &style, "text"),
        "  a\n\tb  \n\tc  \n  d\n"
    );
}

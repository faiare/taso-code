//! スニペットの展開のテスト。

use super::expand;

/// 展開した本文の、カーソルの位置に `‸` を入れたもの。
fn expanded(snippet: &str) -> String {
    let expanded = expand(snippet);
    let mut text = expanded.text;
    text.insert(expanded.cursor, '‸');
    text
}

#[test]
fn a_stop_without_a_placeholder_is_removed() {
    assert_eq!(expanded("a($1)"), "a(‸)");
    assert_eq!(expanded("a(${1})"), "a(‸)");
}

#[test]
fn a_placeholder_is_kept_with_the_cursor_after_it() {
    assert_eq!(expanded("a(${1:name});"), "a(name‸);");
}

#[test]
fn the_first_choice_is_kept_with_the_cursor_after_it() {
    assert_eq!(expanded("a(${1|one,two|});"), "a(one‸);");
}

#[test]
fn placeholders_can_be_nested() {
    assert_eq!(expanded("${1:a(${2:b})};"), "a(b)‸;");
    assert_eq!(expanded("${2:a(${1:b})};"), "a(b‸);");
}

#[test]
fn the_cursor_is_at_the_smallest_number_wherever_it_is_written() {
    assert_eq!(expanded("$3 $1 $2"), " ‸ ");
    assert_eq!(expanded("${10:a} ${9:b}"), "a b‸");
}

#[test]
fn the_final_stop_comes_after_the_numbered_ones() {
    assert_eq!(expanded("a$0b$1c"), "ab‸c");
    assert_eq!(expanded("a$0b"), "a‸b");
}

#[test]
fn the_cursor_is_at_the_end_without_any_stop() {
    assert_eq!(expanded("plain text"), "plain text‸");
    assert_eq!(expanded(""), "‸");
}

#[test]
fn escaped_characters_lose_their_backslash() {
    assert_eq!(expanded(r"\$1 \} \\ $0;"), r"$1 } \ ‸;");
    assert_eq!(expanded(r"${1:a\}b}"), "a}b‸");
}

#[test]
fn other_backslashes_are_kept() {
    assert_eq!(expanded(r"\App\User \, \|"), r"\App\User \, \|‸");
    assert_eq!(expanded("end\\"), "end\\‸");
}

#[test]
fn commas_and_bars_can_be_escaped_in_a_choice() {
    assert_eq!(expanded(r"${1|a\,b\|c,d|};"), "a,b|c‸;");
}

#[test]
fn variables_transforms_and_lone_dollars_are_left_as_written() {
    for written in ["$name", "${name}", "${1/a/b/}", "$", "a $ b", "${", "$$"] {
        assert_eq!(expanded(written), format!("{written}‸"), "{written}");
    }
}

#[test]
fn unclosed_snippets_do_not_panic() {
    for snippet in ["${1:abc", "${1|a,b", "${1:${2:値", "${1", "${1|a|", "\\"] {
        let result = expand(snippet);
        assert!(
            result.text.is_char_boundary(result.cursor),
            "{snippet}: {result:?}"
        );
    }
}

#[test]
fn the_cursor_is_a_byte_position_after_multibyte_characters() {
    let result = expand("値は${1:仮の値}です$0");
    assert_eq!(result.text, "値は仮の値です");
    assert_eq!(result.cursor, "値は仮の値".len());
}

#[test]
fn snippets_of_real_servers_are_expanded() {
    for (snippet, expected) in [
        ("align-items: $0;", "align-items: ‸;"),
        (
            "rgb(${1:red}, ${2:green}, ${3:blue})",
            "rgb(red‸, green, blue)",
        ),
        ("accesskey=\"$1\"", "accesskey=\"‸\""),
        ("\"\\$schema\": $1", "\"$schema\": ‸"),
        (
            "@for \\$${1:var} from ${2:start} ${3|to,through|} ${4:end} {\n\t$0\n}",
            "@for $var‸ from start to end {\n\t\n}",
        ),
        ("$0</div>", "‸</div>"),
        (
            "color-mix(in ${1|srgb,lab|}, ${3:color})",
            "color-mix(in srgb‸, color)",
        ),
    ] {
        assert_eq!(expanded(snippet), expected, "{snippet}");
    }
}

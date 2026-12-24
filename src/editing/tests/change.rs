//! `TextChange::between`。

use super::{TextChange, apply, parse};

fn between(old: &str, new: &str) -> String {
    let (old, cursor) = parse(old);
    let change = TextChange::between(&old, new, cursor[0].start).expect("変わるはず");
    apply(&old, &change)
}

#[test]
fn identical_texts_produce_no_change() {
    assert_eq!(TextChange::between("", "", 0), None);
    assert_eq!(TextChange::between("日本語\n", "日本語\n", 3), None);
}

#[test]
fn only_the_differing_part_is_replaced() {
    let change = TextChange::between("abc", "abXc", 0).unwrap();
    assert_eq!(change.edits[0].range, 2..2);
    assert_eq!(change.edits[0].text, "X");
}

#[test]
fn a_cursor_before_the_change_stays_put() {
    assert_eq!(between("a|b=1;", "ab = 1;"), "a|b = 1;");
}

#[test]
fn a_cursor_after_the_change_follows_its_character() {
    assert_eq!(between("a=1;\nfo|o", "a = 1;\nfoo"), "a = 1;\nfo|o");
}

#[test]
fn a_cursor_inside_the_change_keeps_the_number_of_non_blank_characters_before_it() {
    assert_eq!(
        between("x={a:1,b|:2}", "x = { a: 1, b: 2 }"),
        "x = { a: 1, b|: 2 }"
    );
}

#[test]
fn multi_byte_characters_are_not_split() {
    assert_eq!(
        between("あ=\"い|う\"", "あ = \"い|う\"".replace('|', "").as_str()),
        "あ = \"い|う\""
    );
    // 先頭のバイトが同じ別の文字。
    assert_eq!(between("あ|", "い"), "い|");
}

#[test]
fn repeated_characters_do_not_make_the_prefix_and_suffix_overlap() {
    assert_eq!(between("aaa|", "aa"), "aa|");
    assert_eq!(between("aa|", "aaa"), "aa|a");
}

#[test]
fn an_empty_text_can_be_filled_and_a_text_can_be_emptied() {
    assert_eq!(between("|", "a\n"), "|a\n");
    assert_eq!(between("abc|", ""), "|");
}

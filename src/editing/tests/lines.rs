//! 行の複製・削除・移動・連結と、新しい行、大文字と小文字の切り替え。

use super::{apply, edited, parse};
use crate::editing::lines::{
    Direction, delete, duplicate, join, open_above, open_below, shift, toggle_case,
};

fn duplicated(marked: &str) -> String {
    let (text, selection) = parse(marked);
    apply(&text, &duplicate(&text, &selection).unwrap())
}

fn deleted(marked: &str) -> String {
    let (text, selection) = parse(marked);
    apply(&text, &delete(&text, &selection).unwrap())
}

fn shifted(marked: &str, direction: Direction) -> Option<String> {
    let (text, selection) = parse(marked);
    shift(&text, &selection, direction).map(|change| apply(&text, &change))
}

fn up(marked: &str) -> Option<String> {
    shifted(marked, Direction::Up)
}

fn down(marked: &str) -> Option<String> {
    shifted(marked, Direction::Down)
}

fn joined(marked: &str) -> Option<String> {
    let (text, selection) = parse(marked);
    join(&text, &selection).map(|change| apply(&text, &change))
}

fn below(marked: &str) -> String {
    let (text, selection) = parse(marked);
    apply(
        &text,
        &open_below(&text, &[selection[0].start], "    ").unwrap(),
    )
}

fn above(marked: &str) -> String {
    let (text, selection) = parse(marked);
    apply(&text, &open_above(&text, &[selection[0].start]).unwrap())
}

fn toggled(marked: &str) -> Option<String> {
    let (text, selection) = parse(marked);
    toggle_case(&text, &selection).map(|change| apply(&text, &change))
}

#[test]
fn duplicating_without_a_selection_copies_the_line_below_and_keeps_the_column() {
    assert_eq!(duplicated("ab|c\nd\n"), "abc\nab|c\nd\n");
}

#[test]
fn duplicating_works_on_the_last_line_without_a_newline_and_on_an_empty_text() {
    assert_eq!(duplicated("x\nab|"), "x\nab\nab|");
    assert_eq!(duplicated("|"), "\n|");
}

#[test]
fn duplicating_keeps_the_column_among_multi_byte_characters() {
    assert_eq!(duplicated("あ|い\n"), "あい\nあ|い\n");
}

#[test]
fn duplicating_a_selection_puts_the_copy_right_after_it_and_selects_the_copy() {
    assert_eq!(duplicated("a|bc|d"), "abc|bc|d");
    assert_eq!(duplicated("|あ\nい|\nう"), "あ\nい|あ\nい|\nう");
}

#[test]
fn deleting_a_line_moves_the_cursor_to_the_same_column_of_the_next_line() {
    assert_eq!(deleted("a\nb|c\ndef\n"), "a\nd|ef\n");
}

#[test]
fn deleting_counts_the_column_in_characters() {
    assert_eq!(deleted("あいう|え\nかきくけこ"), "かきく|けこ");
}

#[test]
fn deleting_stops_at_the_end_of_a_shorter_next_line() {
    assert_eq!(deleted("abcd|\nx\n"), "x|\n");
}

#[test]
fn deleting_the_last_line_moves_the_cursor_to_the_previous_line() {
    assert_eq!(deleted("abc\nde|f"), "ab|c");
    assert_eq!(deleted("a\n|"), "|a");
}

#[test]
fn deleting_in_an_empty_or_single_line_text_leaves_it_empty() {
    assert_eq!(deleted("|"), "|");
    assert_eq!(deleted("ab|c"), "|");
}

#[test]
fn deleting_a_selection_removes_every_line_it_touches() {
    assert_eq!(deleted("a\nb|b\ncc\nd|d\nee\n"), "a\ne|e\n");
}

#[test]
fn deleting_a_selection_that_ends_at_a_line_start_keeps_that_line() {
    // カーソル（選択の終わり）は行頭にあるので、次の行でも行頭。
    assert_eq!(deleted("a\n|b\nc\n|d"), "a\n|d");
}

#[test]
fn shifting_moves_the_line_and_the_cursor_with_it() {
    assert_eq!(up("a\nb|b\nc").as_deref(), Some("b|b\na\nc"));
    assert_eq!(down("a\nb|b\nc").as_deref(), Some("a\nc\nb|b"));
    assert_eq!(up("あ\nい|う").as_deref(), Some("い|う\nあ"));
}

#[test]
fn shifting_past_either_end_does_nothing() {
    assert_eq!(up("a|\nb"), None);
    assert_eq!(down("a\nb|"), None);
    assert_eq!(up("|"), None);
    assert_eq!(down("|"), None);
}

#[test]
fn shifting_a_selection_keeps_it_on_the_moved_lines() {
    assert_eq!(up("x\n|ab\ncd|\ny").as_deref(), Some("|ab\ncd|\nx\ny"));
    assert_eq!(down("x\n|ab\ncd|\ny").as_deref(), Some("x\ny\n|ab\ncd|"));
}

#[test]
fn shifting_a_selection_that_ends_at_a_line_start_leaves_that_line_in_place() {
    assert_eq!(down("|a\n|b\nc").as_deref(), Some("b\n|a\n|c"));
    assert_eq!(up("x\n|a\n|b").as_deref(), Some("|a\n|x\nb"));
    assert_eq!(down("|a\n|b").as_deref(), Some("b\n|a|"));
}

#[test]
fn joining_replaces_the_line_break_and_indent_with_one_space() {
    assert_eq!(joined("a|  \n    b\nc").as_deref(), Some("a| b\nc"));
    assert_eq!(joined("あ|\n  い").as_deref(), Some("あ| い"));
}

#[test]
fn joining_a_selection_joins_all_of_its_lines() {
    let (text, selection) = parse("|a\n  b\n  c|\nd");
    let change = join(&text, &selection).unwrap();
    assert_eq!(edited(&text, &change), "a b c\nd");
}

#[test]
fn joining_an_empty_next_line_adds_no_space() {
    assert_eq!(joined("a|\n\nb").as_deref(), Some("a|\nb"));
}

#[test]
fn joining_without_a_following_line_does_nothing() {
    assert_eq!(joined("a|"), None);
    assert_eq!(joined("x\na|"), None);
    assert_eq!(joined("|"), None);
}

#[test]
fn a_new_line_below_keeps_the_indent_wherever_the_cursor_is() {
    assert_eq!(below("    ab|c\nx"), "    abc\n    |\nx");
    assert_eq!(below("  日|本"), "  日本\n  |");
    assert_eq!(below("|"), "\n|");
}

#[test]
fn a_new_line_below_an_opening_bracket_is_indented_once_more() {
    assert_eq!(below("fn| f() {\n}"), "fn f() {\n    |\n}");
    assert_eq!(below("  let a = [|"), "  let a = [\n      |");
    assert_eq!(below("  call(| "), "  call( \n      |");
}

#[test]
fn a_new_line_above_takes_the_indent_of_the_current_line() {
    assert_eq!(above("a\n    b|c"), "a\n    |\n    bc");
    assert_eq!(above("日本|語"), "|\n日本語");
    assert_eq!(above("|"), "|\n");
}

#[test]
fn toggling_case_without_a_selection_changes_the_word_at_the_cursor() {
    assert_eq!(toggled("he|llo world").as_deref(), Some("HE|LLO world"));
    assert_eq!(toggled("a my_va|r b").as_deref(), Some("a MY_VA|R b"));
    assert_eq!(toggled("abc|").as_deref(), Some("ABC|"));
    assert_eq!(toggled("é|a").as_deref(), Some("É|A"));
}

#[test]
fn toggling_case_uppercases_mixed_case_and_lowercases_all_uppercase() {
    assert_eq!(toggled("|Hello World|").as_deref(), Some("|HELLO WORLD|"));
    assert_eq!(toggled("|HELLO WORLD|").as_deref(), Some("|hello world|"));
}

#[test]
fn toggling_case_without_letters_does_nothing() {
    assert_eq!(toggled("|"), None);
    assert_eq!(toggled("12|3"), None);
    assert_eq!(toggled("日|本語"), None);
    assert_eq!(toggled("a + |+ b"), None);
}

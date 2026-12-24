//! 選択範囲だけの整形（`editing::reformat`）。

use std::ops::Range;

use super::{TextChange, apply, parse};
use crate::editing::reformat::{stays_near, targets, whole_lines};

/// 選択 `|…|` を保って `new` にした後のテキスト。
fn keep(old: &str, new: &str) -> String {
    let (old, selection) = parse(old);
    let change = TextChange::keeping_selections(&old, new, &selection).expect("変わるはず");
    apply(&old, &change)
}

/// `old` の `|…|` を整形して `new` になったのを、認めるか。
fn near(old: &str, new: &str, language: &'static str) -> bool {
    let (old, selection) = parse(old);
    stays_near(&old, new, &targets(&old, &selection), language)
}

fn found(text: &str, selections: &[Range<usize>]) -> Vec<String> {
    targets(text, selections)
        .into_iter()
        .map(|range| text[range].to_owned())
        .collect()
}

#[test]
fn targets_drop_cursors_and_surrounding_blanks() {
    assert_eq!(found("a\n\n  b\nc", &[1..7, 0..0, 1..3]), ["b"]);
    let blank = 1..3;
    assert_eq!(targets("a  \n", &[blank]).len(), 0);
}

#[test]
fn targets_on_the_same_line_are_joined_and_put_in_order() {
    let text = "a b c\nd\ne";
    assert_eq!(found(text, &[8..9, 4..5, 0..1]), ["a b c", "e"]);
    assert_eq!(found(text, &[6..7, 4..5]), ["c", "d"]);
}

#[test]
fn whole_lines_include_the_last_newline() {
    assert_eq!(whole_lines("a\nbb\nc", &(3..4)), 2..5);
    assert_eq!(whole_lines("a\nbb", &(3..4)), 2..4);
}

#[test]
fn an_unchanged_text_is_near() {
    assert!(near("a\n|b|\n", "a\nb\n", "typescript"));
}

#[test]
fn the_rest_of_the_statement_may_change() {
    assert!(near(
        "x( 1 )\n\nfoo({\n  |a:1|,\n  b:2 })\n\ny( 1 )\n",
        "x( 1 )\n\nfoo({\n  a: 1,\n  b: 2,\n});\n\ny( 1 )\n",
        "typescript"
    ));
}

#[test]
fn a_change_beyond_a_blank_line_is_far() {
    let old = "x( 1 )\n\n|y( 1 )|\n\nz( 1 )\n";
    assert!(near(old, "x( 1 )\n\ny(1)\n\nz( 1 )\n", "typescript"));
    assert!(!near(old, "x(1)\n\ny(1)\n\nz( 1 )\n", "typescript"));
    assert!(!near(old, "x( 1 )\n\ny(1)\n\nz(1)\n", "typescript"));
}

#[test]
fn a_block_opened_or_closed_in_the_selection_may_change() {
    let new = "a( 1 );\n\nif (x) {\n  b(1);\n\n  c(1);\n}\n";
    for old in [
        "a( 1 );\n\n|if (x) {|\nb( 1 );\n\nc( 1 );\n}\n",
        "a( 1 );\n\nif (x) {\nb( 1 );\n\nc( 1 );\n|}|\n",
    ] {
        assert!(near(old, new, "typescript"), "{old}");
    }
    // ブロックの中だけの選択では、空行の先は別の文。
    let inside = "a( 1 );\n\nif (x) {\n|b( 1 );|\n\nc( 1 );\n}\n";
    assert!(!near(inside, new, "typescript"));
}

#[test]
fn the_indented_block_below_a_python_header_may_change() {
    let old = "|if x:|\n  a( 1 )\n\n  b( 1 )\n\nc( 1 )\n";
    assert!(near(
        old,
        "if x:\n    a(1)\n\n    b(1)\n\nc( 1 )\n",
        "python"
    ));
    assert!(!near(
        old,
        "if x:\n    a(1)\n\n    b(1)\n\nc(1)\n",
        "python"
    ));
}

#[test]
fn blank_lines_may_be_added_around_the_selection() {
    assert!(near(
        "|def f( a ): pass|\n\nz=3\n",
        "def f(a): pass\n\n\nz=3\n",
        "python"
    ));
}

#[test]
fn a_selection_follows_the_same_code() {
    assert_eq!(
        keep("a=1\nx=[1,|22|,3]\nb=1\n", "a=1\nx = [1, 22, 3]\nb=1\n"),
        "a=1\nx = [1, |22|, 3]\nb=1\n"
    );
}

#[test]
fn a_selection_of_whole_lines_stays_on_whole_lines() {
    assert_eq!(
        keep(
            "a\n|if x {\nb( 1 )\n}\n|c\n",
            "a\nif (x) {\n    b(1);\n}\nc\n"
        ),
        "a\n|if (x) {\n    b(1);\n}\n|c\n"
    );
    assert_eq!(
        keep("|f(){return 1}\n|g", "f() {\n  return 1;\n}\ng"),
        "|f() {\n  return 1;\n}\n|g"
    );
}

#[test]
fn a_selection_below_the_change_moves_with_its_text() {
    let text = "a=1\n日本語\nb=2\n";
    let change =
        TextChange::keeping_selections(text, "a = 1\n日本語\nb = 2\n", &[0..3, 4..13, 17..17])
            .unwrap();
    assert_eq!(change.selections, [0..5, 6..15, 21..21]);
    assert_eq!(change.edits.len(), 1);
}

#[test]
fn an_unchanged_text_has_no_change() {
    let selection = 0..1;
    assert_eq!(TextChange::keeping_selections("a", "a", &[selection]), None);
}

//! 複数のカーソルでの編集操作。

use std::ops::Range;

use super::{TextChange, edited};
use crate::editing::comments::{toggle_block, toggle_lines};
use crate::editing::lines::{
    Direction, delete, duplicate, join, open_above, open_below, shift, toggle_case,
};
use crate::editing::statement::complete;
use crate::languages::comments::{comment_syntax, language_at};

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

/// 変更した後のテキストに、選択の印を付ける。エディタと同じく、同じ所のカーソルは 1 つにする。
fn mark(text: &str, change: &TextChange) -> String {
    let mut new = edited(text, change);
    let mut selections = change.selections.clone();
    selections.sort_by_key(|range| (range.start, range.end));
    selections.dedup();
    for pair in selections.windows(2) {
        assert!(
            pair[0].end <= pair[1].start,
            "選択が重なっている: {change:?}"
        );
    }
    for Range { start, end } in selections.into_iter().rev() {
        if start == end {
            new.insert(start, '|');
        } else {
            new.insert(end, '»');
            new.insert(start, '«');
        }
    }
    new
}

/// カーソルをどの順に渡しても、結果が同じことも確かめる。
#[track_caller]
fn check(
    operation: impl Fn(&str, &[Range<usize>]) -> Option<TextChange>,
    before: &str,
    after: Option<&str>,
) {
    let (text, mut selections) = parse(before);
    for _ in 0..selections.len() {
        let change = operation(&text, &selections);
        assert_eq!(
            change.map(|change| mark(&text, &change)).as_deref(),
            after,
            "入力: {before:?} {selections:?}"
        );
        selections.rotate_left(1);
    }
}

fn cursors(selections: &[Range<usize>]) -> Vec<usize> {
    selections.iter().map(|range| range.end).collect()
}

fn up(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    shift(text, selections, Direction::Up)
}

fn down(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    shift(text, selections, Direction::Down)
}

fn below(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    open_below(text, &cursors(selections), "    ")
}

fn above(text: &str, selections: &[Range<usize>]) -> Option<TextChange> {
    open_above(text, &cursors(selections))
}

fn comment(language: &'static str) -> impl Fn(&str, &[Range<usize>]) -> Option<TextChange> {
    move |text, selections| {
        toggle_lines(text, selections, |offset| {
            comment_syntax(language_at(language, text, offset))
        })
    }
}

fn block(language: &'static str) -> impl Fn(&str, &[Range<usize>]) -> Option<TextChange> {
    move |text, selections| {
        toggle_block(text, selections, |offset| {
            comment_syntax(language_at(language, text, offset))
        })
    }
}

fn statement(language: &'static str) -> impl Fn(&str, &[Range<usize>]) -> Option<TextChange> {
    move |text, selections| {
        complete(
            text,
            &cursors(selections),
            |offset| language_at(language, text, offset),
            "    ",
        )
    }
}

#[test]
fn every_cursor_duplicates_its_own_line() {
    check(duplicate, "a|b\nc\nあ|い", Some("ab\na|b\nc\nあい\nあ|い"));
    check(duplicate, "a|\nb|\n", Some("a\na|\nb\nb|\n"));
}

#[test]
fn cursors_on_one_line_duplicate_it_once_and_both_move_to_the_copy() {
    check(duplicate, "a|b|c\nd", Some("abc\na|b|c\nd"));
}

#[test]
fn selections_and_cursors_are_duplicated_side_by_side() {
    check(duplicate, "«ab» «cd»", Some("ab«ab» cd«cd»"));
    check(duplicate, "«ab»c\nd|", Some("ab«ab»c\nd\nd|"));
    // 選択と行の複製が、同じ位置に入る。
    check(duplicate, "a|b«cd»\n", Some("abcd«cd»\na|bcd\n"));
}

#[test]
fn every_cursor_deletes_its_own_line() {
    check(delete, "a|a\nbb\nc|c\ndd\n", Some("b|b\nd|d\n"));
    check(delete, "a|\nb\nc|", Some("b|"));
}

#[test]
fn cursors_on_one_line_or_on_adjacent_lines_delete_each_line_once() {
    check(delete, "|a|a\nbbb\n", Some("|b|bb\n"));
    check(delete, "|aa\nb|b\nccc\nd", Some("|c|cc\nd"));
    check(delete, "a|\nb|", Some("|"));
    check(delete, "«a\nb»b\nc|c\ndd", Some("d|d"));
}

#[test]
fn separate_lines_move_together_with_their_cursors() {
    check(up, "a\nb|\nc\n|d\ne", Some("b|\na\n|d\nc\ne"));
    check(down, "a|\nb\n«c»\nd", Some("b\na|\nd\n«c»"));
}

#[test]
fn adjacent_lines_move_as_one_block() {
    check(up, "x\na|\nb|\ny", Some("a|\nb|\nx\ny"));
    check(down, "x\na|\n|b\ny", Some("x\ny\na|\n|b"));
    check(down, "|a|b\nc", Some("c\n|a|b"));
}

#[test]
fn a_line_at_the_edge_stays_while_the_others_move() {
    check(up, "a|\nb\nc|", Some("a|\nc|\nb"));
    check(down, "a|\nb\nc|", Some("b\na|\nc|"));
    check(up, "a|\nb|\nc", None);
}

#[test]
fn every_cursor_joins_its_own_line_with_the_next_one() {
    check(join, "a|\n  b\nc|\n  d\ne", Some("a| b\nc| d\ne"));
}

#[test]
fn cursors_on_one_line_or_on_adjacent_lines_join_each_line_once() {
    check(join, "|a|a\nb\nc", Some("aa| b\nc"));
    check(join, "a|\nb|\nc\nd", Some("a| b| c\nd"));
    // 最後の行には、つなぐ次の行がない。
    check(join, "a|\nb|", Some("a| b"));
    check(join, "a|\nb\n|", Some("a| b\n|"));
}

#[test]
fn every_cursor_opens_a_new_line_once_per_line() {
    check(below, "a|\n  b|{\nc", Some("a\n|\n  b{\n      |\nc"));
    check(below, "|a|a\nb", Some("aa\n|\nb"));
    check(above, "a|\n  b|\nc", Some("|\na\n  |\n  b\nc"));
    check(above, "|a|a\nb", Some("|\naa\nb"));
}

#[test]
fn the_case_is_decided_by_all_the_words_together() {
    check(toggle_case, "a|b CD| «Ef»", Some("A|B CD| «EF»"));
    check(toggle_case, "A|B CD| «EF»", Some("a|b cd| «ef»"));
}

#[test]
fn cursors_in_one_word_toggle_it_once() {
    check(toggle_case, "a|b|c é|a", Some("A|B|C É|A"));
    check(toggle_case, "a|b«cd»", Some("A|B«CD»"));
    check(toggle_case, "+| 1|", None);
}

#[test]
fn a_cursor_without_a_word_follows_its_place() {
    // 大文字にすると長さが変わる字の後ろ。
    check(toggle_case, "ßa| + |+", Some("SS|A + |+"));
}

#[test]
fn separate_lines_are_commented_and_every_cursor_goes_down() {
    check(
        comment("rust"),
        "a|b\ncd\n  e|f\n  gh",
        Some("// ab\nc|d\n  // ef\n  g|h"),
    );
}

#[test]
fn a_cursor_going_down_to_a_commented_line_keeps_its_character() {
    check(comment("rust"), "a|b\nc|d\nef", Some("// ab\n// c|d\ne|f"));
    check(comment("rust"), "a|b\ncd|", Some("// ab\n// c|d|"));
}

#[test]
fn comments_are_removed_only_when_every_line_has_one() {
    check(
        comment("rust"),
        "// a|\nx\nb|\n",
        Some("// // a\nx|\n// b\n|"),
    );
    check(
        comment("rust"),
        "«// a»\nx\n«// b»\n",
        Some("«a»\nx\n«b»\n"),
    );
    // 空の行は、判断にも付け外しにも数えない。
    check(comment("rust"), "«// a»\nx\n|\ny", Some("«a»\nx\n\n|y"));
}

#[test]
fn adjacent_lines_share_the_column_of_their_marks() {
    check(
        comment("rust"),
        "«  a»\n«    b»\nx\n«    c»",
        Some("«  // a»\n«  //   b»\nx\n«    // c»"),
    );
}

#[test]
fn cursors_on_one_line_comment_it_once() {
    check(comment("rust"), "a|b|c\nxyz", Some("// abc\nx|y|z"));
    check(comment("rust"), "«ab» «cd»\nx", Some("// «ab» «cd»\nx"));
}

#[test]
fn each_line_is_commented_in_the_language_of_its_place() {
    check(
        comment("html"),
        "«<p>»\n<script>\n«a()»\n</script>",
        Some("«<!-- <p> -->»\n<script>\n«// a()»\n</script>"),
    );
    check(
        comment("html"),
        "«<!-- <p> -->»\n<script>\n«// a()»\n</script>",
        Some("«<p>»\n<script>\n«a()»\n</script>"),
    );
}

#[test]
fn languages_without_comments_are_left_alone_at_every_cursor() {
    check(comment("text"), "a|\nb|", None);
    check(block("text"), "«a»\n«b»", None);
}

#[test]
fn every_selection_gets_its_own_block_comment() {
    check(
        block("rust"),
        "«a» + «b»\n  c|d",
        Some("«/* a */» + «/* b */»\n  /* c|d */"),
    );
    check(
        block("rust"),
        "«/* a */» + «/* b */»\n  /* c|d */",
        Some("«a» + «b»\n  c|d"),
    );
}

#[test]
fn block_comments_of_cursors_on_one_line_are_not_nested() {
    check(block("rust"), "a|b|c\n|", Some("/* a|b|c */\n|"));
    check(block("rust"), "a|b «cd»", Some("/* a|b «cd» */"));
}

#[test]
fn every_statement_is_completed_with_its_own_indent() {
    check(
        statement("rust"),
        "    foo(1|\nx\nif a|\n",
        Some("    foo(1);\n    |\nx\nif a {\n    |\n}\n"),
    );
    check(
        statement("rust"),
        "let a = 1|\nlet b = 2|\n",
        Some("let a = 1;\n|\nlet b = 2;\n|\n"),
    );
}

#[test]
fn cursors_on_one_line_complete_it_once() {
    check(statement("rust"), "l|et a = 1|\n", Some("let a = 1;\n|\n"));
}

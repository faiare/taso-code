//! 補完の候補の並べ方・置き換える範囲・色を付けるところのテスト。

use std::ops::Range as ByteRange;

use gpui_kit::component::input::Rope;
use lsp_types::{
    CompletionItem, CompletionTextEdit, InsertTextFormat, InsertTextMode, Position, Range, TextEdit,
};

use super::{arrange, highlight, in_server_order, with_edit, without_snippet};

fn item(label: &str) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        ..Default::default()
    }
}

fn items(labels: &[&str]) -> Vec<CompletionItem> {
    labels.iter().map(|label| item(label)).collect()
}

fn labels(items: Vec<CompletionItem>) -> Vec<String> {
    items.into_iter().map(|item| item.label).collect()
}

fn sorted(label: &str, sort_text: &str) -> CompletionItem {
    CompletionItem {
        sort_text: Some(sort_text.into()),
        ..item(label)
    }
}

/// `line` 行目の `from` 列目から `to` 列目までを `new_text` にする編集。
fn edit(line: u32, from: u32, to: u32, new_text: &str) -> CompletionTextEdit {
    CompletionTextEdit::Edit(TextEdit::new(
        Range::new(Position::new(line, from), Position::new(line, to)),
        new_text.into(),
    ))
}

/// `typed` の末尾にカーソルがあるときの、`labels` の絞り込みの結果。
fn arranged(typed: &str, names: &[&str]) -> Vec<String> {
    labels(arrange(items(names), &Rope::from(typed), typed.len()))
}

/// `typed` の末尾にカーソルがあるときに、`item` に付く編集。
fn edit_of(typed: &str, item: CompletionItem) -> Option<CompletionTextEdit> {
    with_edit(item, &Rope::from(typed), typed.len()).text_edit
}

// ---- サーバーの順 ----

#[test]
fn items_are_sorted_by_sort_text_when_all_of_them_have_one() {
    let ordered = in_server_order(vec![sorted("c", "2"), sorted("a", "3"), sorted("b", "1")]);
    assert_eq!(labels(ordered), ["b", "c", "a"]);
}

#[test]
fn items_of_the_same_sort_text_keep_their_order() {
    let ordered = in_server_order(vec![sorted("z", "1"), sorted("x", "0"), sorted("a", "1")]);
    assert_eq!(labels(ordered), ["x", "z", "a"]);
}

#[test]
fn the_order_is_kept_when_any_item_has_no_sort_text() {
    let ordered = in_server_order(vec![sorted("c", "2"), item("a"), sorted("b", "1")]);
    assert_eq!(labels(ordered), ["c", "a", "b"]);
}

// ---- 置き換える範囲 ----

#[test]
fn an_item_with_an_edit_is_left_as_it_is() {
    let given = CompletionItem {
        text_edit: Some(edit(0, 0, 1, "other")),
        insert_text: Some("ignored".into()),
        ..item("foo")
    };
    assert_eq!(edit_of("fo", given.clone()), given.text_edit);
}

#[test]
fn the_typed_word_is_replaced_by_the_label() {
    assert_eq!(edit_of("x = fo", item("foo")), Some(edit(0, 4, 6, "foo")));
    assert_eq!(
        edit_of("get_na", item("get_name")),
        Some(edit(0, 0, 6, "get_name"))
    );
}

#[test]
fn the_insert_text_is_used_rather_than_the_label() {
    let given = CompletionItem {
        insert_text: Some("foo_bar".into()),
        ..item("foo_bar(…)")
    };
    assert_eq!(edit_of("fo", given), Some(edit(0, 0, 2, "foo_bar")));
}

#[test]
fn the_text_after_the_cursor_is_not_replaced() {
    let text = Rope::from("foxx");
    let given = with_edit(item("foo"), &text, 2);
    assert_eq!(given.text_edit, Some(edit(0, 0, 2, "foo")));
}

#[test]
fn nothing_is_replaced_when_no_word_is_typed() {
    assert_eq!(edit_of("a->", item("name")), Some(edit(0, 3, 3, "name")));
}

#[test]
fn the_dot_before_the_word_is_kept_for_a_plain_name() {
    assert_eq!(edit_of("a.fo", item("foo")), Some(edit(0, 2, 4, "foo")));
}

#[test]
fn a_typed_sigil_is_replaced_together_with_the_word() {
    assert_eq!(
        edit_of("echo $us", item("$user")),
        Some(edit(0, 5, 8, "$user"))
    );
    // 語を打つ前の `$` だけでも、重ねない。
    assert_eq!(
        edit_of("echo $", item("$user")),
        Some(edit(0, 5, 6, "$user"))
    );
}

#[test]
fn the_longer_matching_part_before_the_cursor_is_replaced() {
    assert_eq!(
        edit_of("config('admin.us", item("admin.users")),
        Some(edit(0, 8, 16, "admin.users"))
    );
    // 大文字小文字は区別しない。
    assert_eq!(
        edit_of("config('Admin.us", item("admin.users")),
        Some(edit(0, 8, 16, "admin.users"))
    );
}

#[test]
fn the_columns_count_characters_and_the_offset_counts_bytes() {
    assert_eq!(
        edit_of("一行目\nあい fo", item("foo")),
        Some(edit(1, 3, 5, "foo"))
    );
}

#[test]
fn a_match_does_not_reach_into_the_previous_line() {
    assert_eq!(
        edit_of("admin.\nus", item("admin.users")),
        Some(edit(1, 0, 2, "admin.users"))
    );
}

// ---- 絞り込みと順 ----

#[test]
fn matches_are_ordered_by_case_sensitive_prefix_then_prefix_then_scattered() {
    assert_eq!(
        arranged("na", &["get_name", "Name", "banana", "name"]),
        ["name", "Name", "get_name"]
    );
}

#[test]
fn matches_of_the_same_kind_keep_their_order() {
    assert_eq!(
        arranged("fo", &["Fox", "fz", "foz", "FOO", "foa"]),
        ["foz", "foa", "Fox", "FOO"]
    );
}

#[test]
fn names_that_need_an_import_come_after_the_ones_in_scope() {
    assert_eq!(
        arranged("ve", &["vector(use a::vector)", "vec!", "a_ve", "Vec"]),
        ["vec!", "vector(use a::vector)", "Vec", "a_ve"]
    );
}

#[test]
fn names_that_ty_would_import_come_after_the_ones_in_scope() {
    assert_eq!(
        arranged("arg", &["argparse (import argparse)", "argv"]),
        ["argv", "argparse (import argparse)"]
    );
}

#[test]
fn scattered_characters_may_start_at_any_word_of_the_name() {
    // 先頭、英数字でない文字の後、`fooBar` の `B`。
    assert_eq!(arranged("gnm", &["getName"]), ["getName"]);
    assert_eq!(arranged("nm", &["get-name"]), ["get-name"]);
    assert_eq!(arranged("nm", &["getName"]), ["getName"]);
    // 語の途中からは始められない。順の違うものも合わない。
    assert_eq!(arranged("am", &["name"]), [] as [&str; 0]);
    assert_eq!(arranged("mg", &["getName"]), [] as [&str; 0]);
}

#[test]
fn all_items_are_kept_in_order_when_no_word_is_typed() {
    assert_eq!(arranged("a->", &["zeta", "Alpha"]), ["zeta", "Alpha"]);
    assert_eq!(arranged("", &["b", "a"]), ["b", "a"]);
}

#[test]
fn the_filter_text_is_compared_instead_of_the_label() {
    let filtered = |label: &str, filter: &str| CompletionItem {
        filter_text: Some(filter.into()),
        ..item(label)
    };
    let text = Rope::from("na");
    let found = arrange(
        vec![filtered("->name", "name"), filtered("nab", "other")],
        &text,
        2,
    );
    assert_eq!(labels(found), ["->name"]);
}

#[test]
fn the_text_replaced_by_the_range_also_counts_as_typed() {
    // `align-it` を置き換える範囲があれば、前方一致になり、受け取った順で先に並ぶ。
    let ranged = CompletionItem {
        text_edit: Some(edit(0, 0, 8, "align-items")),
        ..item("align-items")
    };
    let text = Rope::from("align-it");
    let found = arrange(vec![ranged, item("iteration")], &text, 8);
    assert_eq!(labels(found), ["align-items", "iteration"]);
}

#[test]
fn the_word_still_counts_when_the_range_covers_more_than_the_label() {
    let ranged = CompletionItem {
        text_edit: Some(edit(0, 0, 6, "App\\User")),
        ..item("User")
    };
    let text = Rope::from("App\\Us");
    let found = arrange(vec![ranged], &text, text.len());
    assert_eq!(labels(found), ["User"]);
}

// ---- 色を付けるところ ----

fn highlighted(query: &str, label: &str) -> Vec<ByteRange<usize>> {
    highlight(query, &item(label))
}

/// 期待する範囲の並び。
fn ranges<const N: usize>(bounds: [(usize, usize); N]) -> Vec<ByteRange<usize>> {
    bounds.into_iter().map(|(start, end)| start..end).collect()
}

#[test]
fn adjacent_matched_characters_are_painted_as_one_range() {
    assert_eq!(highlighted("foo", "foobar"), ranges([(0, 3)]));
    assert_eq!(highlighted("gn", "getName"), ranges([(0, 1), (3, 4)]));
}

#[test]
fn a_leading_character_that_is_not_part_of_a_word_is_ignored() {
    assert_eq!(highlighted(".fo", "foo"), ranges([(0, 2)]));
    assert_eq!(highlighted("->na", "name"), ranges([(0, 2)]));
}

#[test]
fn a_word_before_the_dot_typed_with_the_menu_open_is_ignored() {
    assert_eq!(highlighted("Console.Wri", "Write"), ranges([(0, 3)]));
    assert_eq!(highlighted("Console.", "Write"), ranges([]));
    // 語でない文字を含む名前。
    assert_eq!(highlighted("align-it", "align-items"), ranges([(0, 8)]));
}

#[test]
fn the_painted_ranges_are_byte_ranges_of_the_label() {
    assert_eq!(highlighted("na", "値_name"), ranges([(4, 6)]));
}

#[test]
fn nothing_is_painted_when_the_label_does_not_match() {
    assert_eq!(highlighted("xyz", "foo"), ranges([]));
    assert_eq!(highlighted("", "foo"), ranges([]));
}

// ---- スニペット ----

/// 1 行目の `from` 列目から `to` 列目までを `snippet` にする候補。
fn snippet_item(from: u32, to: u32, snippet: &str) -> CompletionItem {
    CompletionItem {
        insert_text_format: Some(InsertTextFormat::SNIPPET),
        text_edit: Some(edit(0, from, to, snippet)),
        ..item("snippet")
    }
}

/// 1 行目の `column` 列目への挿入。
fn insertion(column: u32, new_text: &str) -> TextEdit {
    let at = Position::new(0, column);
    TextEdit::new(Range::new(at, at), new_text.into())
}

#[test]
fn an_item_that_is_not_a_snippet_is_left_as_it_is() {
    for format in [None, Some(InsertTextFormat::PLAIN_TEXT)] {
        let given = CompletionItem {
            insert_text_format: format,
            ..snippet_item(0, 0, "a($0)")
        };
        assert_eq!(without_snippet(given.clone(), &Rope::from("")), given);
    }
}

#[test]
fn the_text_after_the_cursor_is_inserted_at_the_end_of_the_replaced_range() {
    let text = Rope::from("align-it");
    let given = without_snippet(snippet_item(0, 8, "align-items: $0;"), &text);
    assert_eq!(given.text_edit, Some(edit(0, 0, 8, "align-items: ")));
    assert_eq!(given.additional_text_edits, Some(vec![insertion(8, ";")]));
    assert_eq!(given.insert_text_format, None);
}

#[test]
fn nothing_is_added_when_nothing_follows_the_cursor() {
    let text = Rope::from("co");
    let given = without_snippet(snippet_item(0, 2, "color: $0"), &text);
    assert_eq!(given.text_edit, Some(edit(0, 0, 2, "color: ")));
    assert_eq!(given.additional_text_edits, None);
    assert_eq!(given.insert_text_format, None);
}

#[test]
fn the_additional_edits_of_the_server_are_kept() {
    let text = Rope::from("x va");
    let given = without_snippet(
        CompletionItem {
            additional_text_edits: Some(vec![insertion(0, "import;")]),
            ..snippet_item(2, 4, "var($1)")
        },
        &text,
    );
    assert_eq!(
        given.additional_text_edits,
        Some(vec![insertion(0, "import;"), insertion(4, ")")])
    );
}

#[test]
fn the_previous_character_is_replaced_too_when_the_range_is_empty() {
    let text = Rope::from("a { color: ");
    let given = without_snippet(snippet_item(11, 11, "var($1)"), &text);
    assert_eq!(given.text_edit, Some(edit(0, 10, 11, " var(")));
    assert_eq!(given.additional_text_edits, Some(vec![insertion(11, ")")]));
}

#[test]
fn a_multibyte_previous_character_is_replaced_as_one_character() {
    let text = Rope::from("あ値");
    let given = without_snippet(snippet_item(2, 2, "var($1)"), &text);
    assert_eq!(given.text_edit, Some(edit(0, 1, 2, "値var(")));
    assert_eq!(given.additional_text_edits, Some(vec![insertion(2, ")")]));
}

#[test]
fn the_line_break_is_the_previous_character_at_the_start_of_a_line() {
    let text = Rope::from("a\n");
    let at = Position::new(1, 0);
    let given = without_snippet(
        CompletionItem {
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                Range::new(at, at),
                "var($1)".into(),
            ))),
            ..snippet_item(0, 0, "")
        },
        &text,
    );
    assert_eq!(
        given.text_edit,
        Some(CompletionTextEdit::Edit(TextEdit::new(
            Range::new(Position::new(0, 1), at),
            "\nvar(".into(),
        )))
    );
    assert_eq!(
        given.additional_text_edits,
        Some(vec![TextEdit::new(Range::new(at, at), ")".into())])
    );
}

#[test]
fn an_empty_range_is_not_widened_when_nothing_follows_the_cursor() {
    let text = Rope::from("a { color: ");
    let given = without_snippet(snippet_item(11, 11, "${1:red}"), &text);
    assert_eq!(given.text_edit, Some(edit(0, 11, 11, "red")));
    assert_eq!(given.additional_text_edits, None);
}

#[test]
fn the_whole_text_is_inserted_at_the_start_of_the_file() {
    let given = without_snippet(snippet_item(0, 0, "var($1)"), &Rope::from(""));
    assert_eq!(given.text_edit, Some(edit(0, 0, 0, "var()")));
    assert_eq!(given.additional_text_edits, None);
    assert_eq!(given.insert_text_format, None);
}

#[test]
fn the_later_lines_of_a_snippet_follow_the_indent_of_the_line() {
    let text = Rope::from("  ov");
    let given = without_snippet(snippet_item(2, 4, "over() {\n    $0\n}"), &text);
    assert_eq!(given.text_edit, Some(edit(0, 2, 4, "over() {\n      ")));
    assert_eq!(
        given.additional_text_edits,
        Some(vec![insertion(4, "\n  }")])
    );

    let as_is = CompletionItem {
        insert_text_mode: Some(InsertTextMode::AS_IS),
        ..snippet_item(2, 4, "a\nb")
    };
    let given = without_snippet(as_is, &text);
    assert_eq!(given.text_edit, Some(edit(0, 2, 4, "a\nb")));
}

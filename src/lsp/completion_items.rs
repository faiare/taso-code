//! 補完の候補を、打ちかけの語に合うものに絞り、もっともらしい順に並べる。
//!
//! エディタは受け取った候補をそのまま出すが、言語サーバーの多くは、エディタが絞り込むものとして
//! その場で使える名前をすべて返す。位置はどれもエディタのもの（列は文字で数える）。

use std::ops::Range as ByteRange;

use gpui_kit::component::input::{Rope, RopeExt as _, highlight_characters};
use lsp_types::{
    CompletionItem, CompletionTextEdit, InsertTextFormat, InsertTextMode, Range, TextEdit,
};

use super::snippet::{self, Expanded};

/// 打ちかけの語との合い方。よいものほど小さい。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Prefix,
    PrefixIgnoringCase,
    /// 語の始まりから、文字を順に含む（`gn` と `getName`）。
    Scattered,
}

pub fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// `offset` の前にある、打ちかけの語。
pub fn word_before(text: &Rope, offset: usize) -> String {
    let line = line_before(text, offset);
    line[word_start(&line)..].to_owned()
}

/// `offset` のある行の、`offset` より前。
fn line_before(text: &Rope, offset: usize) -> String {
    let start = text.line_start_offset(text.offset_to_point(offset).row);
    text.slice(start..offset).to_string()
}

fn word_start(line: &str) -> usize {
    line.trim_end_matches(is_word).len()
}

/// サーバーの勧める順（`sortText`）に並べる。順を言わない候補があれば、受け取った順のままにする。
pub fn in_server_order(mut items: Vec<CompletionItem>) -> Vec<CompletionItem> {
    if items.iter().all(|item| item.sort_text.is_some()) {
        items.sort_by(|a, b| a.sort_text.cmp(&b.sort_text));
    }
    items
}

/// 置き換える範囲のない候補に、打ちかけの語を置き換える範囲を付ける。部品に任せると、
/// `insertText` を語の後ろに足し、`.` の後の語では `.` まで置き換えてしまう。
pub fn with_edit(mut item: CompletionItem, text: &Rope, offset: usize) -> CompletionItem {
    if item.text_edit.is_none() {
        let new_text = item.insert_text.as_ref().unwrap_or(&item.label).clone();
        let line = line_before(text, offset);
        let typed = line.len() - replaced_from(&line, &new_text);
        item.text_edit = Some(CompletionTextEdit::Edit(TextEdit::new(
            Range::new(
                text.offset_to_position(offset - typed),
                text.offset_to_position(offset),
            ),
            new_text,
        )));
    }
    item
}

/// スニペットの候補（範囲は [`with_edit`] で付けておく）を、平文の候補に直す。
///
/// エディタは確定すると、入れた文字の直後にカーソルを置く。入力する場所より後ろを別の編集に分けて、
/// カーソルがそこに来るようにする（`align-items: $0;` なら `;` の前）。
pub fn without_snippet(mut item: CompletionItem, text: &Rope) -> CompletionItem {
    if item.insert_text_format != Some(InsertTextFormat::SNIPPET) {
        return item;
    }
    let (new_text, range) = match item.text_edit.as_mut() {
        Some(CompletionTextEdit::Edit(edit)) => (&mut edit.new_text, &mut edit.range),
        Some(CompletionTextEdit::InsertAndReplace(edit)) => (&mut edit.new_text, &mut edit.replace),
        None => return item,
    };
    let snippet = if item.insert_text_mode == Some(InsertTextMode::AS_IS) {
        std::mem::take(new_text)
    } else {
        // 2 行目からは、入れる行の字下げに揃える。
        let line = line_before(text, text.position_to_offset(&range.start));
        let indent = &line[..line.len() - line.trim_start().len()];
        new_text.replace('\n', &format!("\n{indent}"))
    };
    let Expanded {
        text: mut head,
        cursor,
    } = snippet::expand(&snippet);
    let mut tail = head.split_off(cursor);
    if !tail.is_empty() && range.start == range.end {
        // 何も置き換えないと、同じ位置に足す `tail` が前に入ってしまうので、前の 1 文字を含める。
        let offset = text.position_to_offset(&range.start);
        if let Some(before) = text.chars_at(offset).reversed().next() {
            range.start = text.offset_to_position(offset - before.len_utf8());
            head.insert(0, before);
        } else {
            head.push_str(&tail);
            tail.clear();
        }
    }
    *new_text = head;
    if !tail.is_empty() {
        let after = TextEdit::new(Range::new(range.end, range.end), tail);
        item.additional_text_edits
            .get_or_insert_default()
            .push(after);
    }
    item.insert_text_format = None;
    item
}

/// `new_text` で置き換え始める、`line` の中の位置。`$user` や `admin.users` のように語でない文字を
/// 含む候補は、その文字も打ってあれば、そこから置き換える。
fn replaced_from(line: &str, new_text: &str) -> usize {
    let word = word_start(line);
    let longest = new_text.chars().count();
    line.char_indices()
        .map(|(start, _)| start)
        .rev()
        .take(longest)
        .filter(|start| *start < word && starts_with_ignoring_case(new_text, &line[*start..]))
        .min()
        .unwrap_or(word)
}

/// 確定すると `use` や `import` を足す候補か。rust-analyzer と ty は、すぐに使える名前より先に勧めることがある。
fn is_imported(item: &CompletionItem) -> bool {
    item.label.contains("(use ") || item.label.contains("(import ")
}

/// 打ちかけの語に合う候補だけを、合い方のよい順に並べる。同じ合い方なら、`use` の要らないものを
/// 先にし、ほかは受け取った順のまま。
pub fn arrange(items: Vec<CompletionItem>, text: &Rope, offset: usize) -> Vec<CompletionItem> {
    let word = word_before(text, offset);
    let mut found: Vec<((Fit, bool), CompletionItem)> = items
        .into_iter()
        .filter_map(|item| {
            let name = item.filter_text.as_ref().unwrap_or(&item.label);
            // 語の数え方は言語で違う（CSS の `align-items`）ので、サーバーの言う範囲でも比べる。
            let replaced = replaced_text(&item, text, offset);
            let fits = [Some(word.as_str()), replaced.as_deref()];
            let best = fits
                .into_iter()
                .flatten()
                .filter_map(|typed| fit(typed, name));
            Some(((best.min()?, is_imported(&item)), item))
        })
        .collect();
    found.sort_by_key(|(order, _)| *order);
    found.into_iter().map(|(_, item)| item).collect()
}

/// `item` を確定すると置き換わる部分のうち、`offset` より前。
fn replaced_text(item: &CompletionItem, text: &Rope, offset: usize) -> Option<String> {
    let start = match item.text_edit.as_ref()? {
        CompletionTextEdit::Edit(edit) => edit.range.start,
        CompletionTextEdit::InsertAndReplace(edit) => edit.insert.start,
    };
    let start = text.position_to_offset(&start);
    (start <= offset).then(|| text.slice(start..offset).to_string())
}

/// 打ちかけの語 `typed` に、`name` の候補が合うか。[`arrange`] に渡す前に、候補を減らすのに使う。
pub fn fits(typed: &str, name: &str) -> bool {
    fit(typed, name).is_some()
}

fn fit(typed: &str, name: &str) -> Option<Fit> {
    if name.starts_with(typed) {
        Some(Fit::Prefix)
    } else if starts_with_ignoring_case(name, typed) {
        Some(Fit::PrefixIgnoringCase)
    } else {
        is_scattered(typed, name).then_some(Fit::Scattered)
    }
}

fn starts_with_ignoring_case(text: &str, prefix: &str) -> bool {
    let mut text = text.chars();
    prefix
        .chars()
        .all(|wanted| text.next().is_some_and(|ch| same(ch, wanted)))
}

fn same(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// `name` の語の始まりのどれかから、`typed` の文字を順に含むか。
fn is_scattered(typed: &str, name: &str) -> bool {
    let mut typed = typed.chars();
    let Some(first) = typed.next() else {
        return true;
    };
    let name: Vec<char> = name.chars().collect();
    // 最も前の始まりで合わなければ、後ろの始まりでも合わない。
    let Some(start) = (0..name.len()).find(|&ix| same(name[ix], first) && starts_word(&name, ix))
    else {
        return false;
    };
    let mut rest = name[start + 1..].iter();
    typed.all(|wanted| rest.any(|ch| same(*ch, wanted)))
}

fn starts_word(name: &[char], ix: usize) -> bool {
    ix == 0
        || !name[ix - 1].is_alphanumeric()
        || (name[ix].is_uppercase() && name[ix - 1].is_lowercase())
}

/// 候補の名前のうち、打った文字に合うところ。`query` は補完を始めた所からなので、`.` などや、一覧を
/// 開いたまま打った前の語（`Console.Wri`）を含むことがある。
pub fn highlight(query: &str, item: &CompletionItem) -> Vec<ByteRange<usize>> {
    let whole = highlight_characters(query.trim_start_matches(|ch| !is_word(ch)), item);
    if whole.is_empty() {
        highlight_characters(&query[word_start(query)..], item)
    } else {
        whole
    }
}

#[cfg(test)]
mod tests;

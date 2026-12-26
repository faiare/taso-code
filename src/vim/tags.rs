//! HTML や JSX のタグで囲んだ所（`it`・`at`）。

use std::ops::Range;

/// 開くタグから閉じるタグまで。
#[derive(Debug, PartialEq, Eq)]
pub struct Element {
    pub outer: Range<usize>,
    pub inner: Range<usize>,
}

struct Tag<'a> {
    name: &'a str,
    range: Range<usize>,
    closes: bool,
    is_empty: bool,
}

/// `selected` を含む要素。内側から順。
pub fn around(text: &str, selected: &Range<usize>) -> Vec<Element> {
    let mut open: Vec<Tag> = Vec::new();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(tag) = next_tag(text, at) {
        at = tag.range.end;
        if tag.is_empty {
            continue;
        }
        if !tag.closes {
            open.push(tag);
            continue;
        }
        // 閉じないタグ（`<br>` など）は、外側が閉じるときに捨てる。
        let Some(ix) = open.iter().rposition(|open| open.name == tag.name) else {
            continue;
        };
        let start = open[ix].range.clone();
        open.truncate(ix);
        if start.start <= selected.start && selected.end <= tag.range.end {
            found.push(Element {
                outer: start.start..tag.range.end,
                inner: start.end..tag.range.start,
            });
        }
        if open.is_empty() && at >= selected.end {
            break;
        }
    }
    found
}

fn next_tag(text: &str, from: usize) -> Option<Tag<'_>> {
    let mut at = from;
    loop {
        at += text[at..].find('<')?;
        let rest = &text[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            at += 4 + comment.find("-->")? + 3;
            continue;
        }
        let closes = rest.starts_with('/');
        let name_start = at + 1 + usize::from(closes);
        let after = &text[name_start..];
        // `<>` は、JSX の名前のないタグ。
        let is_name = |char: char| char.is_alphanumeric() || "-_:.".contains(char);
        let len = after.find(|char| !is_name(char)).unwrap_or(after.len());
        let starts_name = after.starts_with(char::is_alphabetic) || after.starts_with('>');
        let end = starts_name
            .then(|| tag_end(text, name_start + len))
            .flatten();
        let Some(end) = end else {
            at += 1;
            continue;
        };
        return Some(Tag {
            name: &after[..len],
            range: at..end,
            closes,
            is_empty: !closes && text[..end].ends_with("/>"),
        });
    }
}

/// 属性の引用符と `{}` の中を飛ばした、`>` の後ろ。
fn tag_end(text: &str, from: usize) -> Option<usize> {
    let mut quote = None;
    let mut depth = 0_usize;
    for (ix, char) in text[from..].char_indices() {
        match (quote, char) {
            (Some(open), char) if open == char => quote = None,
            (None, '"' | '\'' | '`') => quote = Some(char),
            (None, '{') => depth += 1,
            (None, '}') => depth = depth.saturating_sub(1),
            (None, '>') if depth == 0 => return Some(from + ix + 1),
            // 比較の `<` や型の引数を、タグと取り違えていた。
            (None, '<' | ';') if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

//! 書き換えた本文を部品に渡す前の、最後の守り。
//!
//! 部品は、構文木も HTML の要素も再帰でたどり、深さを限らない。深い本文ではスタックがあふれ、アプリごと
//! 落ちる（`catch_unwind` では止まらない）。書き換え方の漏れがあっても止まるよう、部品と同じ設定で解析し直し、
//! 知っている形だけでできていて、浅いことを確かめる。確かめる側は再帰しない。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::LazyLock;

use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions};
use regex::Regex;

/// 深さの上限。構文木の深さと、その中の HTML の入れ子の合計。一覧は 1 段で 2 つ深くなる。
/// 最適化しないビルドの部品は、512 KB のスタックで 40 段ほどまで解析できる。
pub const MAX_DEPTH: usize = 32;

/// 1 行に並ぶ、引用と一覧の印の数の上限。解析の時間が、この数の 2 乗で延びる。
const MAX_MARKERS: usize = 50;

/// 部品に渡してよいタグ。
pub const TAGS: [&str; 45] = [
    "a",
    "b",
    "blockquote",
    "br",
    "caption",
    "center",
    "code",
    "dd",
    "del",
    "details",
    "div",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "th",
    "thead",
    "tr",
    "ul",
    "var",
];

/// `<` で始まってよいもの。[`super::references`] が書くタグの形だけを通す。
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^(?:<!---->|<(?P<close>/?)(?P<name>[a-z][a-z0-9]*)(?: (?:href|align)="[^"<]*")*>)"#,
    )
    .expect("the pattern is valid")
});

/// 構文木。深い木をそのまま捨てると、再帰でスタックがあふれるので、平らにしてから捨てる。
pub struct Tree(Node);

impl Tree {
    /// 部品と同じ規則で解析する。`math` は、`$…$` を数式とみるか。部品はみる。
    pub fn parse(source: &str, math: bool) -> Option<Self> {
        let options = ParseOptions {
            constructs: Constructs {
                math_text: math,
                math_flow: math,
                ..Constructs::gfm()
            },
            ..ParseOptions::gfm()
        };
        // この版のパーサーは、入力によっては panic する（wooorm/markdown-rs#275）。
        catch_unwind(AssertUnwindSafe(|| markdown::to_mdast(source, &options)))
            .ok()?
            .ok()
            .map(Self)
    }

    pub fn root(&self) -> &Node {
        &self.0
    }

    /// どの節も、上限より深くないか。
    pub fn is_shallow(&self) -> bool {
        let mut rest = vec![(&self.0, 1)];
        while let Some((node, depth)) = rest.pop() {
            if depth > MAX_DEPTH {
                return false;
            }
            rest.extend(
                node.children()
                    .into_iter()
                    .flatten()
                    .map(|child| (child, depth + 1)),
            );
        }
        true
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let mut rest = self.0.children_mut().map_or_else(Vec::new, std::mem::take);
        while let Some(mut node) = rest.pop() {
            if let Some(children) = node.children_mut() {
                rest.append(children);
            }
        }
    }
}

/// 解析に時間のかかりすぎる行がないか。
pub fn is_quick(source: &str) -> bool {
    source.lines().all(|line| markers(line) <= MAX_MARKERS)
}

/// 行の始めに並ぶ、引用と一覧の印の数。
fn markers(line: &str) -> usize {
    line.split_whitespace()
        .take_while(|word| {
            word.starts_with('>')
                || matches!(*word, "-" | "*" | "+")
                || word
                    .strip_suffix(['.', ')'])
                    .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
        })
        .map(|word| word.matches('>').count().max(1))
        .sum()
}

/// `text` を部品に渡してよいか。
pub fn is_safe(text: &str) -> bool {
    Tree::parse(text, true).is_some_and(|tree| is_safe_tree(tree.root()))
}

fn is_safe_tree(root: &Node) -> bool {
    let mut rest = vec![(root, 1)];
    while let Some((node, depth)) = rest.pop() {
        if depth > MAX_DEPTH {
            return false;
        }
        match node {
            // 部品は、数式の中を後から読み直す。画像は、リンクに書き換えてあるはず。
            Node::Math(_) | Node::InlineMath(_) | Node::Image(_) | Node::ImageReference(_) => {
                return false;
            }
            Node::Html(html) => {
                let Some(tags) = tags(&html.value) else {
                    return false;
                };
                if depth + html_depth(&tags) > MAX_DEPTH {
                    return false;
                }
            }
            _ => {}
        }
        let is_flow = matches!(
            node,
            Node::Root(_) | Node::Blockquote(_) | Node::ListItem(_) | Node::FootnoteDefinition(_)
        );
        // 文の中のタグは 1 つずつ別の節で届き、部品は、開くものと閉じるものを組にして中へ降りる。
        let mut open: Vec<&str> = Vec::new();
        for child in node.children().into_iter().flatten() {
            if let Node::Html(html) = child
                && !is_flow
            {
                for tag in tags(&html.value).into_iter().flatten() {
                    if !tag.closes && !is_void(tag.name) && !may_stay_open(tag.name) {
                        open.push(tag.name);
                    } else if tag.closes
                        && let Some(ix) = open.iter().rposition(|name| *name == tag.name)
                    {
                        open.remove(ix);
                    }
                }
            }
            rest.push((child, depth + 1 + open.len()));
        }
    }
    true
}

#[derive(Clone, Copy)]
pub struct Tag<'a> {
    pub name: &'a str,
    pub closes: bool,
}

/// `html` のタグ。知らないタグや、知らない形があれば `None`。
fn tags(html: &str) -> Option<Vec<Tag<'_>>> {
    let mut tags = Vec::new();
    let mut rest = html;
    while let Some(ix) = rest.find('<') {
        rest = &rest[ix..];
        let found = TAG.captures(rest)?;
        if let Some(name) = found.name("name") {
            let name = name.as_str();
            if !TAGS.contains(&name) {
                return None;
            }
            tags.push(Tag {
                name,
                closes: !found["close"].is_empty(),
            });
        }
        rest = &rest[found[0].len()..];
    }
    Some(tags)
}

fn is_void(name: &str) -> bool {
    matches!(name, "br" | "hr")
}

/// 閉じるタグを省けるもの。
fn may_stay_open(name: &str) -> bool {
    matches!(
        name,
        "dd" | "dt" | "li" | "p" | "tbody" | "td" | "th" | "thead" | "tr"
    )
}

/// `tags` が作る要素の入れ子の、多めの見積もり。
///
/// HTML のパーサーは、対の合わない閉じるタグを、文脈によって無視する（`<kbd><div></kbd>` や、
/// `<li><dd><li><dd>` の `<li>`）。閉じたとみなすのは、必ず閉じると言えるときだけにする。
pub fn html_depth(tags: &[Tag]) -> usize {
    let mut open: Vec<&str> = Vec::new();
    let mut tables = 0;
    let mut deepest = 0;
    for tag in tags {
        if is_void(tag.name) {
            continue;
        }
        if tag.closes {
            let left = open
                .iter()
                .rposition(|name| !is_closed_by_end(name, tag.name));
            if let Some(ix) = left
                && open[ix] == tag.name
            {
                open.truncate(ix);
                tables = open.iter().filter(|name| **name == "table").count();
            }
            continue;
        }
        while open
            .last()
            .is_some_and(|name| is_closed_by_start(name, tag.name))
        {
            open.pop();
        }
        open.push(tag.name);
        tables += usize::from(tag.name == "table");
        // 表には、書いていない `tbody` と `tr` が補われる。
        deepest = deepest.max(open.len() + tables * 2);
    }
    deepest
}

/// いちばん内側の `open` が、`<next>` で閉じるか。
fn is_closed_by_start(open: &str, next: &str) -> bool {
    match open {
        "p" => next == "p",
        "li" => next == "li",
        "dd" | "dt" => matches!(next, "dd" | "dt"),
        "td" | "th" => matches!(next, "td" | "th" | "tr" | "tbody" | "thead"),
        "tr" => matches!(next, "tr" | "tbody" | "thead"),
        "tbody" | "thead" => matches!(next, "tbody" | "thead"),
        _ => false,
    }
}

/// いちばん内側の `open` が、`</outer>` で一緒に閉じるか。
fn is_closed_by_end(open: &str, outer: &str) -> bool {
    match open {
        "li" => matches!(outer, "ul" | "ol"),
        "dd" | "dt" => outer == "dl",
        "td" | "th" => matches!(outer, "tr" | "tbody" | "thead" | "table"),
        "tr" => matches!(outer, "tbody" | "thead" | "table"),
        "tbody" | "thead" => outer == "table",
        "p" => matches!(
            outer,
            "blockquote" | "center" | "dd" | "details" | "div" | "li" | "td" | "th"
        ),
        _ => false,
    }
}

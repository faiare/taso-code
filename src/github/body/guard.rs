//! 書き換えた本文を部品に渡す前の、最後の守り。
//!
//! 部品は、構文木も HTML の要素も再帰でたどり、深さを限らない。深い本文ではスタックがあふれ、アプリごと
//! 落ちる（`catch_unwind` では止まらない）。書き換え方の漏れがあっても止まるよう、部品と同じ設定で解析し直し、
//! 知っている形だけでできていて、浅いことを確かめる。HTML は、部品のパーサーが組み替えない形（[`nesting`](super::nesting)）
//! だけを通すので、深さは数えたとおりになる。確かめる側は再帰しない。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::LazyLock;

use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions};
use regex::Regex;

use super::nesting::Nesting;
use super::references::{has_hidden_in_body, hidden_references};

/// 深さの上限。構文木の深さと、その中の HTML の入れ子の合計。一覧は 1 段で 2 つ深くなる。
/// 最適化しないビルドの部品は、512 KB のスタックで 40 段ほどまで解析できる。
pub const MAX_DEPTH: usize = 32;

/// 文の中のタグの深さ。部品は 1 つずつ別に解析するので、`table` でもこれを超えない。
const INLINE_TAG_DEPTH: usize = 1;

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
    let mut rest = vec![(root, 1, true)];
    while let Some((node, depth, is_block)) = rest.pop() {
        if depth > MAX_DEPTH {
            return false;
        }
        match node {
            // 部品は、数式の中を後から読み直す。画像は、リンクに書き換えてあるはず。
            Node::Math(_) | Node::InlineMath(_) | Node::Image(_) | Node::ImageReference(_) => {
                return false;
            }
            // 書き換えで、コードだったものが文に変わることがある。
            Node::Text(text) if has_hidden_in_body(&text.value) => return false,
            Node::Html(html) => {
                let html = if is_block {
                    html_depth(&html.value)
                } else {
                    is_one_tag(&html.value).then_some(INLINE_TAG_DEPTH)
                };
                if html.is_none_or(|html| depth + html > MAX_DEPTH) {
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
                && let Some(tag) = TAG.captures(&html.value)
                && let Some(name) = tag.name("name")
            {
                let name = name.as_str();
                if tag["close"].is_empty() {
                    open.push(name);
                } else if let Some(ix) = open.iter().rposition(|open| *open == name) {
                    open.remove(ix);
                }
            }
            rest.push((child, depth + 1 + open.len(), is_flow));
        }
    }
    true
}

/// 文の中の HTML が、知っているタグかコメント 1 つか。
fn is_one_tag(html: &str) -> bool {
    TAG.captures(html).is_some_and(|found| {
        found[0].len() == html.len()
            && found
                .name("name")
                .is_none_or(|name| TAGS.contains(&name.as_str()))
    })
}

/// `html` を部品が解析したときの、要素の入れ子の深さ。[`nesting`](super::nesting) の決まりを外れていて、
/// 深さが分からなければ `None`。
fn html_depth(html: &str) -> Option<usize> {
    let mut nesting = Nesting::default();
    let mut deepest = 0;
    let mut rest = html;
    while let Some(ix) = rest.find('<') {
        let (text, tag) = rest.split_at(ix);
        if !hidden_references(text).is_empty() {
            return None;
        }
        nesting.text(text);
        let found = TAG.captures(tag)?;
        rest = &tag[found[0].len()..];
        let Some(name) = found.name("name") else {
            continue;
        };
        let name = TAGS.into_iter().find(|known| *known == name.as_str())?;
        if found["close"].is_empty() {
            if !nesting.allows(name) {
                return None;
            }
            deepest = deepest.max(nesting.push(name, found[0].contains(" align=")));
        } else if nesting.names().len() > 0 {
            nesting.pop().filter(|open| *open == name)?;
        } else if matches!(name, "br" | "p") {
            // 開いていないものを閉じるタグは無視されるが、この 2 つは要素を作る。
            return None;
        }
    }
    hidden_references(rest).is_empty().then_some(deepest)
}

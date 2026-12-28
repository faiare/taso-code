//! 部品に渡す HTML の、入れ子の決まり。
//!
//! 部品は HTML を解析し、省ける閉じるタグを消して縮め、もう 1 度解析する。HTML のパーサーは、対の合わない
//! タグや置けない所のタグに出会うと、要素を閉じ・補い・作り直すので、書かれたタグの数から深さが分からない。
//! 深さを見積もる代わりに、パーサーがどれも行わない置き方だけを許す。そのとき、2 度の解析のどちらでも、要素の
//! 入れ子は書かれたタグの入れ子と同じになる（表の `tbody` だけは補われる）。
//!
//! - 開いたものは、内側から順に閉じる。閉じ忘れてよいのは、最後まで開いているものだけ。
//! - `li`・`dd`・`dt`・表の部分は、決まった親のすぐ下か、いちばん外（表の部分を除く）にだけ置く。
//! - `p` と見出しの中に、ブロックを置かない。`p` は、閉じるタグが省かれても親と一緒に閉じるよう、
//!   ブロックのすぐ下にだけ置く。
//! - `p` のすぐ後に `table` を置かない（`</p>` が省かれ、表が `p` の中に入る）。
//! - `a` の中に `a` を置かない。

/// 開いているタグ。
#[derive(Clone)]
struct Open<'a> {
    name: &'a str,
    /// 深さに数える大きさ。
    cost: usize,
}

/// 開いているタグの並び。
#[derive(Clone, Default)]
pub struct Nesting<'a> {
    open: Vec<Open<'a>>,
    /// 直前に閉じたものが `p` か。
    follows_paragraph: bool,
}

impl<'a> Nesting<'a> {
    /// 開いているものの、外から順の名前。
    pub fn names(&self) -> impl DoubleEndedIterator<Item = &'a str> + ExactSizeIterator + '_ {
        self.open.iter().map(|open| open.name)
    }

    /// 部品が降りる段数の、多めの数。
    pub fn depth(&self) -> usize {
        self.open.iter().map(|open| open.cost).sum()
    }

    /// `name` を、いまの位置に開けるか。
    pub fn allows(&self, name: &str) -> bool {
        let parent = self.names().next_back();
        if let Some(parents) = parents(name) {
            return parent.map_or(!is_table_part(name), |parent| parents.contains(&parent));
        }
        // 表の部分のすぐ下に置いたものは、表の前に移される。
        if parent.is_some_and(|parent| matches!(parent, "table" | "tbody" | "thead" | "tr")) {
            return false;
        }
        let mut around = self.names().rev().take_while(|name| !is_cell(name));
        if is_block(name) {
            let follows = name == "table" && self.follows_paragraph;
            return !follows && around.all(|name| name != "p" && !is_heading(name));
        }
        name != "a" || !around.any(|name| name == "a")
    }

    /// `name` を開いて、その深さを返す。[`allows`](Self::allows) を確かめてから呼ぶ。`is_aligned` は、寄せ方の
    /// 属性があるか。
    pub fn push(&mut self, name: &'a str, is_aligned: bool) -> usize {
        self.follows_paragraph = false;
        if is_void(name) {
            return self.depth() + 1;
        }
        let cost = match name {
            // 書いていない `tbody` が補われる。
            "table" => 3,
            // 部品は、字下げと寄せ方のために 1 段足す。
            "dd" => 2,
            _ if is_aligned => 2,
            _ => 1,
        };
        self.open.push(Open { name, cost });
        self.depth()
    }

    /// いちばん内側を閉じる。
    pub fn pop(&mut self) -> Option<&'a str> {
        let closed = self.open.pop()?.name;
        self.follows_paragraph = closed == "p";
        Some(closed)
    }

    /// 文があった。空白だけの文や、空白になりうる文字参照では、`p` のすぐ後のままとみなす。NUL は、部品の解析が
    /// 捨てるので、空白と同じに扱う。
    pub fn text(&mut self, text: &str) {
        let is_blank = text.chars().all(|c| c == '\0' || c.is_ascii_whitespace());
        if !text.contains('&') && !is_blank {
            self.follows_paragraph = false;
        }
    }
}

/// 決まった親にだけ置けるものの、その親。`p` と `li` などは、いちばん外にも置ける。
fn parents(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "li" => &["ol", "ul"],
        "dd" | "dt" => &["dl"],
        "caption" | "tbody" | "thead" => &["table"],
        "tr" => &["table", "tbody", "thead"],
        "td" | "th" => &["tr"],
        "p" => &[
            "blockquote",
            "center",
            "dd",
            "details",
            "div",
            "dt",
            "li",
            "summary",
            "td",
            "th",
        ],
        _ => return None,
    })
}

pub fn is_void(name: &str) -> bool {
    matches!(name, "br" | "hr")
}

pub fn is_table_part(name: &str) -> bool {
    matches!(name, "caption" | "tbody" | "td" | "th" | "thead" | "tr")
}

/// 外側の `p`・見出し・`a` の決まりが及ばない、表の中の枠。
pub fn is_cell(name: &str) -> bool {
    matches!(name, "caption" | "td" | "th")
}

pub fn is_heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

/// 段落の外に置くもの。[`parents`] にあるものは除く。
fn is_block(name: &str) -> bool {
    is_heading(name)
        || matches!(
            name,
            "blockquote"
                | "center"
                | "details"
                | "div"
                | "dl"
                | "hr"
                | "ol"
                | "pre"
                | "summary"
                | "table"
                | "ul"
        )
}

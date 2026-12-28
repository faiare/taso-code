//! 本文のマークダウンの書き換え。画像をリンクにし、`#123`・`owner/repo#123`・`@user`・コミットの SHA を
//! リンクにする。
//!
//! 構文木で場所を確かめて元の文を直すので、コードやリンクの中は変えない。URL は部品がリンクにする。
//!
//! 部品は入れ子を再帰でたどり、深いとスタックがあふれてアプリごと落ちる。HTML は知っているタグだけを
//! 書き直し、書き換えた結果が [`guard`] に通らない本文は、書かれたまま見せる。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::sync::LazyLock;

use markdown::mdast::Node;
use regex::{Captures, Regex};

use super::super::RepositoryId;
use super::super::visible::{has_hidden, visible};
use super::guard::{self, TAGS, Tree};
use super::nesting::{Nesting, is_cell, is_heading, is_table_part, is_void};

const SITE: &str = "https://github.com";

/// 文の中の、HTML の入れ子の上限。
const MAX_HTML_DEPTH: usize = 12;

/// ブロックの HTML の、入れ子の上限（[`Nesting::depth`]）。外側の引用や一覧と合わせて [`guard::MAX_DEPTH`] に収める。
const MAX_BLOCK_DEPTH: usize = 22;

/// 解析するスレッドのスタックの大きさ。上限を確かめる前の構文木は、本文の長さだけ深くなりうる。
const STACK_BYTES: usize = 64 * 1024 * 1024;

/// 閉じなくても、次の同じタグなどで閉じるもの。入れ子には数えない。
const SELF_CLOSING: [&str; 10] = ["br", "dd", "dt", "hr", "li", "p", "tbody", "td", "th", "tr"];

/// 捨てたタグの代わり。空にすると、空の行ができて段落やブロックが分かれる。
const NOTHING: &str = "<!---->";

/// 行の始めで捨てたタグの代わりの、幅のない文字。[`NOTHING`] は、その行の残りを HTML のブロックにして、
/// `\<div>` のような文字を本物のタグに変えてしまう。
const NOTHING_AT_START: &str = "&#8203;";

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "(?P<repository>[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9._-]+)?#(?P<number>[0-9]{1,9})\
         |@(?P<user>[A-Za-z0-9](?:-?[A-Za-z0-9])*)\
         |(?P<commit>[0-9a-f]{7,40})",
    )
    .expect("the pattern is valid")
});

static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?is)<!--.*?(?:-->|\z)|<(?P<close>/?)(?P<name>[a-z][a-z0-9-]*)(?P<attributes>(?:"[^"]*"|'[^']*'|[^'">])*)>"#,
    )
    .expect("the pattern is valid")
});

static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?is)(?P<name>[a-z][a-z0-9-]*)\s*=\s*(?:"(?P<double>[^"]*)"|'(?P<single>[^']*)'|(?P<bare>[^\s"'>]+))"#,
    )
    .expect("the pattern is valid")
});

/// 開いてよい URL。`http`・`https` のほかは `None`。`/` で始まるものは、GitHub の中のページ。
pub fn web_url(url: &str) -> Option<String> {
    let url = url.trim();
    if url.starts_with('/') {
        return (!url.starts_with("//") && !url.starts_with("/\\")).then(|| format!("{SITE}{url}"));
    }
    let (scheme, _) = url.split_once("://")?;
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        .then(|| url.to_owned())
}

/// `url` が `repository` の issue かプルリクエストそのもののページなら、その番号。
pub fn item_number(url: &str, repository: &RepositoryId) -> Option<u64> {
    let mut parts = url.strip_prefix(SITE)?.strip_prefix('/')?.split('/');
    let (owner, name, page, number) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let is_item = parts.next().is_none()
        && owner.eq_ignore_ascii_case(&repository.owner)
        && name.eq_ignore_ascii_case(&repository.name)
        && matches!(page, "issues" | "pull")
        && number.bytes().all(|byte| byte.is_ascii_digit());
    is_item.then(|| number.parse().ok())?
}

/// 大きい本文を、スタックの大きいスレッドで書き換える。待つので、バックグラウンドで呼ぶ。
pub fn rewrite_large(source: &str, repository: &RepositoryId) -> String {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, || rewrite(source, repository))
            .ok()
            .and_then(|thread| thread.join().ok())
    })
    .unwrap_or_else(|| plain(source))
}

/// 画像と参照をリンクにした文。部品が安全に見せられる形にできなければ、書かれたままの文。
pub fn rewrite(source: &str, repository: &RepositoryId) -> String {
    replace(source, repository)
        .filter(|text| guard::is_quick(text) && guard::is_safe(text))
        .unwrap_or_else(|| plain(source))
}

fn replace(source: &str, repository: &RepositoryId) -> Option<String> {
    if !guard::is_quick(source) {
        return None;
    }
    // 数式はみない。`$` は [`Rewriter::escape_dollars`] で、すべてただの文字にする。
    let tree = Tree::parse(source, false).filter(Tree::is_shallow)?;
    let mut rewriter = Rewriter {
        source,
        repository,
        definitions: HashMap::new(),
        open: Vec::new(),
        edits: Vec::new(),
    };
    rewriter.collect_definitions(tree.root());
    rewriter.visit(tree.root(), Inside::default());
    let mut edits = rewriter.edits;
    edits.sort_by_key(|(range, _)| range.start);
    let mut text = String::with_capacity(source.len() + edits.len() * 64);
    let mut end = 0;
    for (range, replacement) in edits {
        // 重なる範囲（パーサーの位置のずれ）は、前のものだけを使う。
        if range.start < end {
            continue;
        }
        text.push_str(&source[end..range.start]);
        text.push_str(&replacement);
        end = range.end;
    }
    text.push_str(&source[end..]);
    Some(text)
}

/// 折り返してよい所を示すだけの文字。長いパスや、通知を避ける `@` の後によく使われる。並びは変えないので、
/// 本文では書き出さない。
const BREAKS: [char; 2] = ['\u{200b}', '\u{ad}'];

/// 文字参照。HTML では、`;` がなくても読まれる。
static CHARACTER_REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        "&(?:#[xX]0*(?P<hex>[0-9A-Fa-f]{1,6})|#0*(?P<decimal>[0-9]{1,7})|(?P<name>[A-Za-z]+));?",
    )
    .expect("the pattern is valid")
});

/// 並びを変える文字と見えない文字を、見えるようにした本文。書き換えと切り詰めより前に通す。
///
/// 文字参照で書かれたものは、コードの中と区別が要るので [`rewrite`] で直す。
pub fn reveal(markdown: &str) -> String {
    let mut shown = String::with_capacity(markdown.len());
    for part in markdown.split_inclusive(BREAKS) {
        let text = part.trim_end_matches(BREAKS);
        shown.push_str(&visible(text.to_owned()));
        shown.push_str(&part[text.len()..]);
    }
    shown
}

/// 本文の文に、並びを変える文字か見えない文字があるか。[`BREAKS`] は除く。
pub fn has_hidden_in_body(text: &str) -> bool {
    text.split(BREAKS).any(has_hidden)
}

/// `text` の中の、並びを変える文字か見えない文字になる文字参照と、代わりに見せる文。
pub fn hidden_references(text: &str) -> Vec<(Range<usize>, String)> {
    CHARACTER_REFERENCE
        .captures_iter(text)
        .filter_map(|found| {
            let whole = found.get(0)?;
            let number = |name, radix| {
                let digits = found.name(name)?.as_str();
                u32::from_str_radix(digits, radix)
                    .ok()
                    .and_then(char::from_u32)
            };
            let character = number("hex", 16)
                .or_else(|| number("decimal", 10))
                .or_else(|| named_character(found.name("name")?.as_str()))?;
            if BREAKS.contains(&character) {
                return None;
            }
            let character = character.to_string();
            has_hidden(&character).then(|| (whole.range(), visible(character).to_string()))
        })
        .collect()
}

/// 名前で書ける、並びを変える文字と見えない文字。[`BREAKS`] は除く。
fn named_character(name: &str) -> Option<char> {
    Some(match name {
        "lrm" => '\u{200e}',
        "rlm" => '\u{200f}',
        "zwj" => '\u{200d}',
        "zwnj" => '\u{200c}',
        "NoBreak" => '\u{2060}',
        "ApplyFunction" | "af" => '\u{2061}',
        "InvisibleTimes" | "it" => '\u{2062}',
        "InvisibleComma" | "ic" => '\u{2063}',
        _ => return None,
    })
}

/// HTML の中の文。タグとして読まれないようにする。
fn html_text(text: &str) -> String {
    let mut shown = text.to_owned();
    for (range, written) in hidden_references(text).into_iter().rev() {
        shown.replace_range(range, &written);
    }
    shown.replace('<', "&lt;")
}

/// 書かれたまま見せる、コードのブロック。
pub fn plain(source: &str) -> String {
    let longest = source
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{source}\n{fence}\n")
}

/// 何の中にいるか。
#[derive(Clone, Copy, Default)]
struct Inside {
    /// マークダウンのリンク。
    link: bool,
    /// 段落など、文の中。
    phrasing: bool,
}

struct Rewriter<'a> {
    source: &'a str,
    repository: &'a RepositoryId,
    /// `[名前]: URL` の行き先。
    definitions: HashMap<String, String>,
    /// 開いている HTML のタグ。
    open: Vec<String>,
    edits: Vec<(Range<usize>, String)>,
}

impl Rewriter<'_> {
    fn collect_definitions(&mut self, node: &Node) {
        if let Node::Definition(definition) = node {
            self.definitions
                .entry(definition.identifier.clone())
                .or_insert_with(|| definition.url.clone());
        }
        for child in node.children().into_iter().flatten() {
            self.collect_definitions(child);
        }
    }

    fn visit(&mut self, node: &Node, inside: Inside) {
        let Some(range) = node
            .position()
            .map(|position| position.start.offset..position.end.offset)
            // 位置が文字の途中を指していたら、触らない。
            .filter(|range| self.source.get(range.clone()).is_some())
        else {
            return;
        };
        match node {
            Node::Text(text) => {
                self.escape_dollars(range.clone());
                if has_hidden(&text.value) {
                    let hidden = hidden_references(&self.source[range.clone()]);
                    self.edits.extend(hidden.into_iter().map(|(at, written)| {
                        (range.start + at.start..range.start + at.end, written)
                    }));
                }
                if !inside.link && !self.is_in_html() {
                    self.link_references(range);
                }
            }
            Node::Image(image) => self.replace_image(range, &image.url, &image.alt, inside),
            Node::ImageReference(image) => {
                let url = self.definitions.get(&image.identifier).cloned();
                self.replace_image(range, &url.unwrap_or_default(), &image.alt, inside);
            }
            Node::Html(_) => self.rewrite_html(range, inside),
            // 文にそのまま書かれた URL。中を変えると、行き先が変わる。
            Node::Link(link) if !self.source[range.clone()].starts_with('[') => {
                self.keep_url_as_written(range, &link.url);
            }
            Node::Link(_) | Node::LinkReference(_) => self.visit_children(
                node,
                Inside {
                    link: true,
                    ..inside
                },
            ),
            _ => self.visit_children(node, inside),
        }
    }

    fn visit_children(&mut self, node: &Node, inside: Inside) {
        let inside = Inside {
            phrasing: !matches!(
                node,
                Node::Root(_)
                    | Node::Blockquote(_)
                    | Node::ListItem(_)
                    | Node::FootnoteDefinition(_)
            ),
            ..inside
        };
        // 文の中の HTML のタグは、開くものと閉じるものが別々のノードで届く。
        for child in node.children().into_iter().flatten() {
            self.visit(child, inside);
        }
    }

    /// 開いたままの HTML のタグで、リンクやコードの中にいるか。
    fn is_in_html(&self) -> bool {
        self.open.iter().any(|name| is_literal(name))
    }

    /// `$` を、数式の印として読まれないようにする。
    fn escape_dollars(&mut self, range: Range<usize>) {
        for (ix, _) in self.source[range.clone()].match_indices('$') {
            let at = range.start + ix;
            let before = &self.source[..at];
            let backslashes = before.len() - before.trim_end_matches('\\').len();
            if backslashes.is_multiple_of(2) {
                self.edits.push((at..at, "\\".to_owned()));
            }
        }
    }

    /// 文にそのまま書かれた URL の中の `$` は数式の印に、文字参照は見えない文字になりうる。明示のリンクに
    /// すれば、書かれたまま見せられる。
    fn keep_url_as_written(&mut self, range: Range<usize>, url: &str) {
        let written = &self.source[range.clone()];
        if (written.contains('$') || !hidden_references(written).is_empty())
            && !written.starts_with('<')
        {
            let link = format!("[{}](<{}>)", escape(written), destination(url));
            self.edits.push((range, link));
        }
    }

    fn link_references(&mut self, range: Range<usize>) {
        let text = &self.source[range.clone()];
        for found in REFERENCE.captures_iter(text) {
            let Some(whole) = found.get(0) else {
                continue;
            };
            // 文の始めでは、その前の印（エスケープなど）も見る。
            let before = self.source[..range.start + whole.start()]
                .chars()
                .next_back();
            let after = text[whole.end()..].chars().next();
            let Some(url) = self.reference_url(&found, before, after) else {
                continue;
            };
            let at = range.start + whole.start()..range.start + whole.end();
            let label = escape(whole.as_str());
            self.edits.push((at, format!("[{label}]({url})")));
        }
    }

    fn reference_url(
        &self,
        found: &Captures,
        before: Option<char>,
        after: Option<char>,
    ) -> Option<String> {
        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        // `!` の直後をリンクにすると、画像になってしまう。
        if before.is_some_and(|c| is_word(c) || "/&#@!\\.-".contains(c))
            || after.is_some_and(is_word)
        {
            return None;
        }
        let RepositoryId { owner, name } = self.repository;
        if let Some(number) = found.name("number") {
            let number = number.as_str();
            let repository = found.name("repository").map_or_else(
                || format!("{owner}/{name}"),
                |repository| repository.as_str().to_owned(),
            );
            return Some(format!("{SITE}/{repository}/issues/{number}"));
        }
        if let Some(user) = found.name("user") {
            // `@org/team` は、利用者ではない。
            let user = user.as_str();
            return (after != Some('/')).then(|| format!("{SITE}/{user}"));
        }
        let commit = found.name("commit")?.as_str();
        // 短いものは、ただの数や英単語と見分けられるときだけ。
        let mixed = commit.bytes().any(|byte| byte.is_ascii_digit())
            && commit.bytes().any(|byte| byte.is_ascii_alphabetic());
        ((commit.len() == 40 || mixed) && !matches!(after, Some('-' | '/')))
            .then(|| format!("{SITE}/{owner}/{name}/commit/{commit}"))
    }

    fn replace_image(&mut self, range: Range<usize>, url: &str, alt: &str, inside: Inside) {
        let mut text = image(url, alt, inside.link);
        if self.source[..range.start].ends_with('!') {
            text.insert(0, ' ');
        }
        self.edits.push((range, text));
    }

    /// HTML を、知っているタグだけで書き直す。
    fn rewrite_html(&mut self, range: Range<usize>, inside: Inside) {
        let html = &self.source[range.clone()];
        let text = if inside.phrasing {
            let nothing = if self.starts_line(range.start) {
                NOTHING_AT_START
            } else {
                NOTHING
            };
            self.inline_html(html, nothing, inside)
        } else {
            self.block_html(html, inside)
        };
        if text != html {
            self.edits.push((range, text));
        }
    }

    /// 文の中のタグ。1 つずつ届く。
    fn inline_html(&mut self, html: &str, nothing: &str, inside: Inside) -> String {
        rewrite_tags(html, nothing, |text, tag| {
            if tag.name == "img" {
                let link = inside.link || self.open.iter().any(|open| open == "a");
                let (url, alt) = tag.image();
                text.push_str(&image(url, &alt, link));
                return true;
            }
            let keeps = self.keeps(&tag.name, tag.closes);
            if keeps {
                text.push_str(&write_tag(&tag.name, tag.attributes, tag.closes));
            }
            keeps
        })
    }

    /// ブロックのタグ。部品は 1 つずつのブロックを、別々に解析する。
    fn block_html(&mut self, html: &str, inside: Inside) -> String {
        let mut blocks = Blocks::default();
        let text = rewrite_tags(html, NOTHING, |text, tag| {
            if tag.name == "img" {
                let link = inside.link
                    || self.open.iter().any(|open| open == "a")
                    || blocks.nesting.names().any(|open| open == "a")
                    || !blocks.nesting.allows("a");
                let (url, alt) = tag.image();
                text.push_str(&html_image(url, &alt, link));
                return true;
            }
            let Some(name) = TAGS.into_iter().find(|name| *name == tag.name) else {
                return false;
            };
            if !tag.closes {
                return blocks.start(name, tag.attributes, text);
            }
            if blocks.written.is_empty() {
                // 前のブロックで開いたもの。
                if let Some(ix) = self.open.iter().rposition(|open| open == name) {
                    self.open.remove(ix);
                }
                if !is_void(name) && name != "p" {
                    text.push_str(&write_tag(name, "", true));
                    return true;
                }
            }
            blocks.end(name, text)
        });
        // 後のブロックの参照を、リンクにしないように。
        let open = blocks.nesting.names().filter(|name| is_literal(name));
        self.open.extend(open.map(str::to_owned));
        text
    }

    /// `at` の前に、同じ行の文がないか。引用や一覧の印は、文に数えない。
    fn starts_line(&self, at: usize) -> bool {
        self.source[..at]
            .chars()
            .rev()
            .take_while(|c| !matches!(c, '\n' | '\r'))
            .all(|c| c.is_whitespace() || c.is_ascii_digit() || ">-*+.)[]#|".contains(c))
    }

    /// `name` のタグを残すか。残すなら、入れ子に数える。
    fn keeps(&mut self, name: &str, closes: bool) -> bool {
        if !TAGS.contains(&name) {
            return false;
        }
        if SELF_CLOSING.contains(&name) {
            return true;
        }
        if !closes {
            let fits = self.open.len() < MAX_HTML_DEPTH;
            if fits {
                self.open.push(name.to_owned());
            }
            return fits;
        }
        match self.open.iter().rposition(|open| open == name) {
            Some(ix) => {
                self.open.remove(ix);
                true
            }
            None => false,
        }
    }
}

/// 中の参照をリンクにしないもの。
fn is_literal(name: &str) -> bool {
    matches!(name, "a" | "code" | "kbd" | "samp" | "pre")
}

/// 書かれていたタグ。
struct Written<'a> {
    /// 小文字の名前。
    name: String,
    attributes: &'a str,
    closes: bool,
}

impl Written<'_> {
    /// `<img>` の URL と説明。
    fn image(&self) -> (&str, String) {
        let url = attribute(self.attributes, "src").unwrap_or_default();
        let alt = attribute(self.attributes, "alt").unwrap_or_default();
        (url, html_text(alt))
    }
}

/// `html` のタグを `write` で書き直す。`write` が `false` を返したタグとコメントは、`nothing` に替える。
fn rewrite_tags(
    html: &str,
    nothing: &str,
    mut write: impl FnMut(&mut String, &Written) -> bool,
) -> String {
    let mut text = String::with_capacity(html.len());
    let mut end = 0;
    for found in TAG.captures_iter(html) {
        let Some(whole) = found.get(0) else {
            continue;
        };
        text.push_str(&html_text(&html[end..whole.start()]));
        end = whole.end();
        let is_written = found.name("name").is_some_and(|name| {
            let tag = Written {
                name: name.as_str().to_ascii_lowercase(),
                attributes: found.name("attributes").map_or("", |found| found.as_str()),
                closes: !found["close"].is_empty(),
            };
            write(&mut text, &tag)
        });
        if !is_written {
            text.push_str(nothing);
        }
    }
    text.push_str(&html_text(&html[end..]));
    text
}

/// 1 つのブロックの HTML を、[`Nesting`] の決まりに合わせて書き直す。
///
/// 省かれた閉じるタグは補い、置けない所の `p`・`li`・`dd` は、同じように改行される `div` に替える。
#[derive(Default)]
struct Blocks {
    nesting: Nesting<'static>,
    /// `nesting` のそれぞれの、元の文での名前。こちらで足したものは `None`。
    written: Vec<Option<&'static str>>,
}

impl Blocks {
    /// `name` を開く。置けなければ `false`。
    fn start(&mut self, name: &'static str, attributes: &str, text: &mut String) -> bool {
        let kept = self.kept_for(name);
        let mut after = self.nesting.clone();
        while after.names().len() > kept {
            after.pop();
        }
        // 行のない枠と、段落のすぐ後の表（[`Nesting`] の決まり）。
        let around = if after.allows(name) {
            None
        } else if is_cell(name) && name != "caption" {
            Some("tr")
        } else if name == "table" {
            Some("div")
        } else {
            None
        };
        if let Some(around) = around.filter(|around| after.allows(around)) {
            after.push(around, false);
        } else if around.is_some() {
            return false;
        }
        let is_replaceable = matches!(name, "dd" | "dt" | "li" | "p");
        let kept_name = if !after.allows(name) && is_replaceable {
            "div"
        } else {
            name
        };
        let tag = write_tag(kept_name, attributes, false);
        if !after.allows(kept_name) {
            return false;
        }
        after.push(kept_name, tag.contains(" align="));
        if after.depth() > MAX_BLOCK_DEPTH {
            return false;
        }
        self.close_to(kept, text);
        if let Some(around) = around {
            text.push_str(&write_tag(around, "", false));
            // 補った `tr` は、次の枠も入れる。
            self.written.push((around == "tr").then_some("tr"));
        }
        text.push_str(&tag);
        if !is_void(name) {
            self.written.push(Some(name));
        }
        self.nesting = after;
        true
    }

    /// `name` を閉じる。開いていなければ `false`。
    fn end(&mut self, name: &str, text: &mut String) -> bool {
        let is_barrier = |open: &str| {
            (is_cell(open) && !is_table_part(name) && name != "table")
                || (is_table_part(name) && open == "table")
                || (name == "li" && matches!(open, "ol" | "ul"))
        };
        for (ix, open) in self.written.iter().enumerate().rev() {
            let open = open.unwrap_or_default();
            if open == name {
                self.close_to(ix, text);
                return true;
            }
            if is_barrier(open) {
                break;
            }
        }
        false
    }

    /// `name` を開く前に閉じるものを除いた、残す数。HTML で、閉じるタグを省ける所。
    fn kept_for(&self, name: &str) -> usize {
        let all = self.written.len();
        let names = || self.written.iter().map(|open| open.unwrap_or_default());
        if is_table_part(name) {
            // いちばん内側の表の、`name` を置ける所まで戻る。
            let Some(table) = names().rposition(|open| open == "table") else {
                return all;
            };
            let holds = |open: &str| match name {
                "td" | "th" => matches!(open, "table" | "tbody" | "thead" | "tr"),
                "tr" => matches!(open, "table" | "tbody" | "thead"),
                _ => open == "table",
            };
            return names().rposition(holds).unwrap_or(table) + 1;
        }
        // 外の表の枠より内側だけを見る。
        let cell = names().rposition(is_cell).map_or(0, |ix| ix + 1);
        let innermost = |is_match: &dyn Fn(&str) -> bool| {
            names()
                .enumerate()
                .skip(cell)
                .filter(|(_, open)| is_match(open))
                .last()
                .map(|(ix, _)| ix)
        };
        let item = |items: &[&str], lists: &[&str]| {
            innermost(&|open| items.contains(&open) || lists.contains(&open))
                .filter(|ix| items.contains(&self.written[*ix].unwrap_or_default()))
        };
        let closed = match name {
            "li" => item(&["li"], &["ol", "ul"]),
            "dd" | "dt" => item(&["dd", "dt"], &["dl"]),
            "a" => innermost(&|open| open == "a"),
            _ if is_heading(name) => innermost(&|open| open == "p" || is_heading(open)),
            _ => None,
        };
        // ブロックは、開いている段落を閉じる。
        let is_block = !self.nesting.allows(name) && Nesting::default().allows(name) && name != "a";
        let paragraph = innermost(&|open| open == "p").filter(|_| is_block);
        closed.into_iter().chain(paragraph).min().unwrap_or(all)
    }

    /// 内側から閉じて、`kept` 個にする。
    fn close_to(&mut self, kept: usize, text: &mut String) {
        let is_added = |written: &[Option<&str>]| written.last() == Some(&None);
        while self.written.len() > kept || self.written.len() == kept && is_added(&self.written) {
            self.written.pop();
            if let Some(name) = self.nesting.pop() {
                text.push_str(&write_tag(name, "", true));
            }
        }
    }
}

/// 書き直したタグ。属性は、行き先と寄せ方だけを残す。
fn write_tag(name: &str, attributes: &str, closes: bool) -> String {
    if closes {
        return format!("</{name}>");
    }
    let mut text = format!("<{name}");
    if name == "a"
        && let Some(url) = attribute(attributes, "href").and_then(web_url)
    {
        let _ = write!(text, " href=\"{}\"", quote(&url));
    }
    if let Some(align) = attribute(attributes, "align")
        && matches!(align, "left" | "center" | "right")
    {
        let _ = write!(text, " align=\"{align}\"");
    }
    text.push('>');
    text
}

fn quote(text: &str) -> String {
    text.replace('<', "&lt;").replace('"', "&quot;")
}

/// 画像の代わりの、マークダウンのリンク。リンクの中では文字だけにする。
fn image(url: &str, alt: &str, in_link: bool) -> String {
    let label = image_label(&escape(&visible(alt.to_owned())));
    if in_link || web_url(url).is_none() {
        label
    } else {
        format!("[{label}](<{}>)", destination(url))
    }
}

/// [`image`] の、HTML のもの。
fn html_image(url: &str, alt: &str, in_link: bool) -> String {
    let label = image_label(&quote(&visible(alt.to_owned())));
    match web_url(url).filter(|_| !in_link) {
        Some(url) => format!("<a href=\"{}\">{label}</a>", quote(&url)),
        None => label,
    }
}

/// `attributes` の中の `name` の値。
fn attribute<'a>(attributes: &'a str, name: &str) -> Option<&'a str> {
    ATTRIBUTE
        .captures_iter(attributes)
        .find(|attribute| attribute["name"].eq_ignore_ascii_case(name))
        .and_then(|attribute| {
            ["double", "single", "bare"]
                .into_iter()
                .find_map(|kind| attribute.name(kind))
        })
        .map(|value| value.as_str())
}

fn image_label(alt: &str) -> String {
    format!("🖼 {alt}").trim_end().to_owned()
}

/// マークダウンの印として読まれないようにした、1 行の文。
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(if matches!(c, '\n' | '\r') { ' ' } else { c });
    }
    escaped
}

/// `<…>` の中に書ける行き先。
fn destination(url: &str) -> String {
    let mut text = String::with_capacity(url.len());
    for c in url.trim().chars() {
        match c {
            '<' => text.push_str("%3C"),
            '>' => text.push_str("%3E"),
            '\\' => text.push_str("%5C"),
            '|' => text.push_str("%7C"),
            c if c.is_whitespace() || c.is_control() => text.push_str("%20"),
            c => text.push(c),
        }
    }
    text
}

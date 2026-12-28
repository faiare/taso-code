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

const SITE: &str = "https://github.com";

/// HTML の入れ子の上限。
const MAX_HTML_DEPTH: usize = 12;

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

/// 通知を避けるために、`@` と `#` の後に挟む文字。更新を知らせるボットなどがよく使う。
const ZERO_WIDTH_SPACE: char = '\u{200b}';

static SEPARATED_MARK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[@#]\u{200b}").expect("the pattern is valid"));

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
    let mut end = 0;
    for mark in SEPARATED_MARK.find_iter(markdown) {
        shown.push_str(&visible(markdown[end..mark.start()].to_owned()));
        shown.push_str(mark.as_str());
        end = mark.end();
    }
    shown.push_str(&visible(markdown[end..].to_owned()));
    shown
}

/// `text` の中の、並びを変える文字か見えない文字になる文字参照と、代わりに見せる文。
fn hidden_references(text: &str) -> Vec<(Range<usize>, String)> {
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
            if character == ZERO_WIDTH_SPACE && text[..whole.start()].ends_with(['@', '#']) {
                return None;
            }
            let character = character.to_string();
            has_hidden(&character).then(|| (whole.range(), visible(character).to_string()))
        })
        .collect()
}

/// 名前で書ける、並びを変える文字と見えない文字。
fn named_character(name: &str) -> Option<char> {
    Some(match name {
        "lrm" => '\u{200e}',
        "rlm" => '\u{200f}',
        "zwj" => '\u{200d}',
        "zwnj" => '\u{200c}',
        "shy" => '\u{ad}',
        "NoBreak" => '\u{2060}',
        "ApplyFunction" | "af" => '\u{2061}',
        "InvisibleTimes" | "it" => '\u{2062}',
        "InvisibleComma" | "ic" => '\u{2063}',
        "ZeroWidthSpace"
        | "NegativeVeryThinSpace"
        | "NegativeThinSpace"
        | "NegativeMediumSpace"
        | "NegativeThickSpace" => ZERO_WIDTH_SPACE,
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
        self.open
            .iter()
            .any(|name| matches!(name.as_str(), "a" | "code" | "kbd" | "samp" | "pre"))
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

    /// HTML を、知っているタグだけで書き直す。`<img>` は、文の中ではマークダウンの、ブロックの中では
    /// HTML のリンクにする。
    fn rewrite_html(&mut self, range: Range<usize>, inside: Inside) {
        let html = &self.source[range.clone()];
        let nothing = if inside.phrasing && self.starts_line(range.start) {
            NOTHING_AT_START
        } else {
            NOTHING
        };
        let mut text = String::with_capacity(html.len());
        let mut end = 0;
        for found in TAG.captures_iter(html) {
            let Some(whole) = found.get(0) else {
                continue;
            };
            text.push_str(&html_text(&html[end..whole.start()]));
            end = whole.end();
            let Some(name) = found.name("name") else {
                text.push_str(nothing);
                continue;
            };
            let name = name.as_str().to_ascii_lowercase();
            let attributes = &found["attributes"];
            if name == "img" {
                let url = attribute(attributes, "src").unwrap_or_default();
                let alt = &html_text(attribute(attributes, "alt").unwrap_or_default());
                let link = inside.link || self.open.iter().any(|open| open == "a");
                text.push_str(&if inside.phrasing {
                    image(url, alt, link)
                } else {
                    html_image(url, alt, link)
                });
            } else if self.keeps(&name, !found["close"].is_empty()) {
                text.push_str(&tag(&name, attributes, !found["close"].is_empty()));
            } else {
                text.push_str(nothing);
            }
        }
        text.push_str(&html_text(&html[end..]));
        if text != html {
            self.edits.push((range, text));
        }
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

/// 書き直したタグ。属性は、行き先と寄せ方だけを残す。
fn tag(name: &str, attributes: &str, closes: bool) -> String {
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

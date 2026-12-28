use std::path::Path;
use std::sync::Arc;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use serde_json::{Value, json};

use super::references::{item_number, plain, reveal, rewrite, rewrite_large, web_url};
use super::{Body, BodyEvent, FIRST_BYTES, FIRST_LINES, beginning};
use crate::github::client::{self, Failure};
use crate::github::{ItemId, ItemKind, RepositoryId};
use crate::trust::{Trust, TrustStore};

fn repository() -> RepositoryId {
    RepositoryId::parse("me/repo").unwrap()
}

/// 信頼したプロジェクトの印。
pub fn trusted(cx: &mut TestAppContext) -> Trust {
    let root = Path::new("/project");
    cx.update(|cx| TrustStore::init_trusting(root, cx));
    cx.read(|cx| TrustStore::current(root, cx))
}

fn rewritten(source: &str) -> String {
    rewrite(source, &repository())
}

fn body(cx: &mut TestAppContext, markdown: &str) -> Entity<Body> {
    cx.update(gpui_kit::init);
    let trust = trusted(cx);
    let body = cx.new(|cx| Body::new(markdown, repository(), trust, cx));
    cx.run_until_parked();
    body
}

#[test]
fn references_become_links() {
    let issue = |label: &str, path: &str| format!("[{label}](https://github.com/{path})");
    for (source, expected) in [
        ("#12", issue("\\#12", "me/repo/issues/12")),
        (
            "(#12)",
            format!("({})", issue("\\#12", "me/repo/issues/12")),
        ),
        (
            "修正 #12を",
            format!("修正 {}を", issue("\\#12", "me/repo/issues/12")),
        ),
        ("a/b.c#3", issue("a\\/b\\.c\\#3", "a/b.c/issues/3")),
        (
            "@some-one,",
            format!("{},", issue("\\@some\\-one", "some-one")),
        ),
        (
            "in 1a2b3c4.",
            format!("in {}.", issue("1a2b3c4", "me/repo/commit/1a2b3c4")),
        ),
    ] {
        assert_eq!(rewritten(source), expected, "{source}");
    }
}

#[test]
fn other_text_is_left_as_written() {
    for source in [
        "`#12 @me 1a2b3c4`",
        "```\n#12 @me\n```",
        "    #12 @me",
        "<code>#12</code> <a href=\"https://a.example/\">#12</a>",
        "[see #12](https://a.example/)",
        "https://a.example/#12",
        "me@example.com @org/team",
        "\\#12 &#12; a#12 #12a !#12",
        "1234567 deadbeef 550e8400-e29b-41d4-a716-446655440000",
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    ] {
        assert_eq!(rewritten(source), source);
    }
}

#[test]
fn images_become_links() {
    for (source, expected) in [
        (
            "![a *b*](https://a.example/x.png \"t\")",
            "[🖼 a b](<https://a.example/x.png>)",
        ),
        ("![](https://a.example/x)", "[🖼](<https://a.example/x>)"),
        (
            "!![a](https://a.example/x)",
            "! [🖼 a](<https://a.example/x>)",
        ),
        ("![a](data:image/png;base64,AAAA)", "🖼 a"),
        (
            "[![a](https://a.example/x)](https://b.example/)",
            "[🖼 a](https://b.example/)",
        ),
        (
            "x <img alt='a]' src='https://a.example/x'> y",
            "x [🖼 a\\]](<https://a.example/x>) y",
        ),
        (
            "<div>\n<img src=\"https://a.example/x?a&amp;b\" alt=\"a\">\n</div>",
            "<div>\n<a href=\"https://a.example/x?a&amp;b\">🖼 a</a>\n</div>",
        ),
        (
            "<a href=\"https://b.example/\"><img src=\"https://a.example/x\"></a>",
            "<a href=\"https://b.example/\">🖼</a>",
        ),
    ] {
        assert_eq!(rewritten(source), expected, "{source}");
    }
    assert!(
        rewritten("![a][x]\n\n[x]: https://a.example/x")
            .starts_with("[🖼 a](<https://a.example/x>)")
    );
}

/// 部品は `$…$` を数式とみて、中を後から読み直す。
#[test]
fn dollars_are_only_text() {
    for (source, expected) in [
        ("$5 or \\$6 or \\\\$7", "\\$5 or \\$6 or \\\\\\$7"),
        (
            "`$a$` https://a.example/$a$",
            "`$a$` [https\\:\\/\\/a\\.example\\/\\$a\\$](<https://a.example/$a$>)",
        ),
        ("<https://a.example/$a$>", "<https://a.example/$a$>"),
        (
            "[$a$](https://a.example/$)",
            "[\\$a\\$](https://a.example/$)",
        ),
    ] {
        assert_eq!(rewritten(source), expected);
    }
}

#[test]
fn characters_that_reorder_or_hide_are_written_out() {
    for (source, expected) in [
        ("a\u{202e}b `c\u{2066}`", "a‹U+202E›b `c‹U+2066›`"),
        ("a&#8238;b &#x202E; &rlm;", "a‹U+202E›b ‹U+202E› ‹U+200F›"),
        // コードの中の文字参照は、書かれたまま出る。
        ("`&#8238;`", "`&#8238;`"),
        ("&amp;rlm;", "&amp;rlm;"),
        // HTML では、`;` がなくても、0 がいくつ付いていても読まれる。
        (
            "<div>\na&#8238b&#x00000000202e;\n</div>",
            "<div>\na‹U+202E›b‹U+202E›\n</div>",
        ),
        (
            "![a&#8238;](https://a.example/x)",
            "[🖼 a‹U\\+202E›](<https://a.example/x>)",
        ),
        (
            "x <img alt='a&#8238;' src='https://a.example/x'>",
            "x [🖼 a‹U\\+202E›](<https://a.example/x>)",
        ),
        // 長いパスの折り返しや、ボットが通知を避けるために挟むもの。
        (
            "src/\u{200b}a\u{ad}b&#8203;&shy;",
            "src/\u{200b}a\u{ad}b&#8203;&shy;",
        ),
        (
            "[@&#8203;a](https://a.example/)",
            "[@&#8203;a](https://a.example/)",
        ),
        ("@\u{200b}a &copy;", "@\u{200b}a &copy;"),
    ] {
        assert_eq!(rewritten(&reveal(source)), expected, "{source}");
    }
}

#[gpui_kit::test]
fn a_body_shows_characters_that_reorder(cx: &mut TestAppContext) {
    let body = body(cx, "a\u{202e}b");
    cx.read(|cx| {
        let text = body.read(cx).text.read(cx);
        assert_eq!(text.rendered_text().source(), "a‹U+202E›b");
    });
}

#[test]
fn html_keeps_only_known_tags() {
    assert_eq!(
        rewritten(
            "<div onclick=\"x\" align=\"center\">\n<video src=\"https://a.example/\">a</video>\n</div>"
        ),
        "<div align=\"center\">\n<!---->a<!---->\n</div>"
    );
    assert_eq!(rewritten("a <a href=\"javascript:x\">b</a>"), "a <a>b</a>");
    assert_eq!(rewritten("a <!-- secret --> b"), "a <!----> b");
    // 行の始めでは、残りの行を HTML にしない。
    assert_eq!(rewritten("</b>\\<div>"), "&#8203;\\<div>");
    assert_eq!(
        rewritten("<div>\n<b x=\"\n</div>"),
        "<div>\n&lt;b x=\"\n</div>"
    );
}

#[test]
fn only_web_links_are_opened() {
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "//a.example/",
        "../x",
        "#a",
        "",
    ] {
        assert_eq!(web_url(url), None, "{url}");
    }
    assert_eq!(
        web_url("HTTPS://a.example/").as_deref(),
        Some("HTTPS://a.example/")
    );
    assert_eq!(
        web_url("/me/repo").as_deref(),
        Some("https://github.com/me/repo")
    );
    let number = |url: &str| item_number(url, &repository());
    assert_eq!(number("https://github.com/Me/repo/pull/3"), Some(3));
    for url in [
        "https://github.com/me/repo/pull/3/files",
        "https://github.com/me/repo/issues/new",
        "https://github.com/me/other/issues/3",
        "https://github.com.evil.example/me/repo/issues/3",
    ] {
        assert_eq!(number(url), None, "{url}");
    }
}

/// 部品は、入れ子が深いとスタックがあふれ、アプリごと落ちる。
#[gpui_kit::test]
fn deep_nesting_does_not_overflow_the_stack(cx: &mut TestAppContext) {
    let wrap =
        |open: &str, n: usize, close: &str| format!("{}x{}", open.repeat(n), close.repeat(n));
    for n in [20, 45, 1000] {
        for source in [
            wrap(">", n, ""),
            wrap("- ", n, ""),
            wrap("**a ", n, " b**"),
            wrap("*a ", n, " b*"),
            wrap("<div>", n, ""),
            format!("${}$", wrap("**a ", n, " b**")),
            format!("$$\n{}\n$$", wrap("- ", n, "")),
            format!("$a {}$", wrap("<b>", n, "</b>")),
            "[^1]: a [^1]\n".repeat(n),
            format!("a {}", wrap("<b>", n, "</b>")),
            format!("a {}", wrap("<q><s x=\"</s>\">", n, "")),
            format!("<div>{}", wrap("<b><details></b>", n, "")),
            (0..n.min(100)).fold(String::new(), |text, ix| text + &"  ".repeat(ix) + "- a\n"),
        ] {
            let text = rewrite_large(&source, &repository());
            cx.update(gpui_kit::init);
            let state = cx.new(|cx| gpui_kit::component::text::TextViewState::markdown(&text, cx));
            cx.run_until_parked();
            drop(state);
        }
    }
}

#[test]
fn a_long_body_is_cut_at_the_end_of_a_line() {
    assert_eq!(beginning("a\nb"), "a\nb");
    let lines = "a\n".repeat(FIRST_LINES * 2);
    assert_eq!(beginning(&lines).lines().count(), FIRST_LINES);
    let wide = format!("{}\n{}", "あ".repeat(100), "い".repeat(FIRST_BYTES));
    assert_eq!(beginning(&wide), "あ".repeat(100));
    let single = "あ".repeat(FIRST_BYTES);
    assert!((FIRST_BYTES - 2..=FIRST_BYTES).contains(&beginning(&single).len()));
}

#[gpui_kit::test]
fn the_rest_of_a_long_body_is_shown_on_request(cx: &mut TestAppContext) {
    let body = body(cx, &format!("{}end #1", "line\n".repeat(FIRST_LINES * 2)));
    let shown = |cx: &mut TestAppContext| body.read_with(cx, Body::shown);
    let (text, more) = shown(cx);
    assert!(more && !text.contains("end"));

    body.update(cx, Body::show_whole);
    cx.run_until_parked();

    let (first, (text, more)) = (text, shown(cx));
    assert!(!more && text.contains("/me/repo/issues/1)"), "{text}");
    // 足した分だけでなく、確かめた全体を解析させる。
    assert!(!text.starts_with(&first));
}

#[gpui_kit::test]
fn a_link_to_the_same_repository_opens_in_the_app(cx: &mut TestAppContext) {
    let body = body(cx, "#3");
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    cx.update(|cx| {
        client::init(
            Arc::new(|request, _| match request {
                client::Request::GraphQl { variables, .. } if variables["number"] == 3 => Ok(
                    json!({ "repository": { "issueOrPullRequest": { "__typename": "PullRequest" } } }),
                ),
                _ => Err(Failure::Other(Value::Null.to_string())),
            }),
            cx,
        );
        let opened = opened.clone();
        cx.subscribe(&body, move |_, event, _| {
            let BodyEvent::Open(id) = event;
            opened.borrow_mut().push(id.clone());
        })
        .detach();
    });
    let click = |cx: &mut TestAppContext, url: &str| {
        body.update(cx, |body, cx| body.click_link(url, cx));
        cx.run_until_parked();
    };

    click(cx, "https://github.com/me/repo/issues/3");
    assert_eq!(
        opened.take(),
        [ItemId {
            repository: repository(),
            kind: ItemKind::PullRequest,
            number: 3
        }]
    );
    assert_eq!(cx.opened_url(), None);

    // どちらか分からなければ、ブラウザで開く。
    click(cx, "https://github.com/me/repo/issues/4");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/me/repo/issues/4")
    );
    click(cx, "https://a.example/");
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/"));
    click(cx, "file:///etc/passwd");
    assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/"));
    assert_eq!(opened.take(), []);
}

/// 部品は、縮めてから解析し直す。閉じるタグが省かれても入れ子が変わらない形に直す。
#[test]
fn html_is_rewritten_so_that_its_nesting_is_as_written() {
    for (source, expected) in [
        // 正しいものは、変えない。
        (
            "<table>\n<tr><td><p>a</p></td></tr>\n</table>",
            "<table>\n<tr><td><p>a</p></td></tr>\n</table>",
        ),
        (
            "<ul>\n<li>a<li>b\n</ul>",
            "<ul>\n<li>a</li><li>b\n</li></ul>",
        ),
        (
            "<table><td>a<td>b<tr><td>c</table>",
            "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>",
        ),
        ("<p>a<div>b</div></p>", "<p>a</p><div>b</div><!---->"),
        // 置けない所のものは、同じように改行される `div` に替える。
        ("<div><li>a</li></div>", "<div><div>a</div></div>"),
        (
            "<div><b><p>a</p></b></div>",
            "<div><b><div>a</div></b></div>",
        ),
        (
            "<p>a</p>\n<table><tr><td>b</table>",
            "<p>a</p>\n<div><table><tr><td>b</td></tr></table></div>",
        ),
        ("<div>a</b></p></div>", "<div>a<!----><!----></div>"),
        // 前のブロックで開いたものを閉じるタグは、そのまま。
        (
            "<div align=\"center\">\n\na\n\n</div>",
            "<div align=\"center\">\n\na\n\n</div>",
        ),
        // 文の中のタグは、1 つずつ別に解析される。
        ("a <p>b</p> <td>", "a <p>b</p> <td>"),
    ] {
        assert_eq!(rewritten(source), expected, "{source}");
    }
}

/// 書き換えで、コードや定義だったものが文に変わると、見えない文字が隠れたまま出てしまう。
#[test]
fn hidden_characters_do_not_appear_by_rewriting() {
    for source in [
        "<!X>\n    &#8238;gpj.exe",
        "<!X>\n[x]:&#8238;gpj.exe",
        "<!X>\n    <p>&#8238;gpj.exe</p>",
    ] {
        let text = rewritten(source);
        assert!(!text.contains("\u{202e}"));
        assert_eq!(text, plain(source), "{source}");
    }
    // 折り返してよい所を示す文字は、そのまま。
    let source = "a\u{200b}b &#8203; c&shy;d";
    assert_eq!(rewritten(source), source);
}

//! 部品のスタックをあふれさせようとする本文。あふれるとテストのプロセスごと落ちる。

use gpui_kit::component::text::TextViewState;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Context, TestAppContext};

use super::references::{plain, rewrite, rewrite_large};
use super::tests::trusted;
use super::{Body, guard};
use crate::github::RepositoryId;

/// 部品が 4 KB を超える文を解析するスレッド（GCD）のスタック。GCD のない Linux では、最適化しないビルドが
/// スタックを多く使うので、倍にする。
const WORKER_STACK: usize = if cfg!(target_os = "macos") {
    512 * 1024
} else {
    1024 * 1024
};
/// 描画する、画面のスレッドのスタック。
const MAIN_STACK: usize = 8 * 1024 * 1024;

fn repository() -> RepositoryId {
    RepositoryId::parse("me/repo").unwrap()
}

fn on_stack<R: Send + 'static>(bytes: usize, run: impl FnOnce() -> R + Send + 'static) -> R {
    std::thread::Builder::new()
        .stack_size(bytes)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap()
}

type Step<'a> = &'a dyn Fn(&mut Body, &mut Context<Body>);

/// 書き換えて部品に解析させるまでを、小さいスタックで行う。
fn parse(sources: Vec<String>) {
    on_stack(WORKER_STACK, move || {
        let mut cx = TestAppContext::single();
        for source in sources {
            let text = rewrite(&source, &repository());
            let state = cx.new(|cx| TextViewState::markdown(&text, cx));
            cx.run_until_parked();
            drop(state);
        }
        cx.quit();
    });
}

/// 実物の本文の、初めに見せる分と全文を描く。
fn draw(sources: Vec<String>) {
    on_stack(MAIN_STACK, move || {
        let mut cx = TestAppContext::single();
        cx.update(gpui_kit::init);
        let trust = trusted(&mut cx);
        let window = cx.add_window(|_, cx| Body::new("", repository(), trust.clone(), cx));
        for source in sources {
            let replace = |body: &mut Body, cx: &mut Context<Body>| {
                *body = Body::new(&source, repository(), trust.clone(), cx);
            };
            let steps: [Step; 2] = [&replace, &Body::show_whole];
            for step in steps {
                window
                    .update(&mut cx, |body, _, cx| step(body, cx))
                    .unwrap();
                cx.run_until_parked();
                cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
                    .unwrap();
            }
        }
        cx.quit();
    });
}

/// 印を `n` 個ずつ重ねた本文。
fn nested(n: usize) -> Vec<String> {
    let wrap = |open: &str, close: &str| format!("{}x{}", open.repeat(n), close.repeat(n));
    vec![
        // 捨てたタグの代わりが行の始めに来て、文字だったものが HTML になる。
        format!("</b>{}", wrap("\\<b>", "")),
        format!("</b>{}", wrap("\\<div>", "")),
        format!("> </b>{}", wrap("\\<div>", "")),
        format!("a\n<!-- -->{}", wrap("\\<div>", "")),
        format!("<x>{}", wrap("&lt;div>", "")),
        // 閉じるタグを省けるもの・無視されるもの。
        wrap("<li><dd>", ""),
        wrap("<kbd><li></kbd><kbd><dd></kbd>", ""),
        format!("<div>{}", wrap("<kbd><div></kbd>", "")),
        wrap("<table><td>", ""),
        wrap("<div>", ""),
        wrap("<div>\n", "\n</div>"),
        format!("a {}", wrap("<b>", "</b>")),
        format!("a {}", wrap("<q><s>", "</s></q>")),
        wrap(">", ""),
        wrap("- ", ""),
        wrap("**a ", " b**"),
        wrap("[", "](https://a.example/)"),
        wrap("![", "](https://a.example/)"),
        // 部品は `$…$` の中を後から読み直す。
        format!("<!X$ [^$a] {}$", wrap("**a ", " b**")),
        format!("<!X$ [^$a]\n$$\n{}\n$$", wrap("- ", "")),
        "[^1]: a [^1]\n".repeat(n),
        // 部品は HTML を縮めてから解析し直す。縮めると、省ける閉じるタグが消えて入れ子が変わる。
        wrap("<dd><li></li>", ""),
        wrap("<li><dd></dd>", ""),
        // 対の合わない `</p>` は段落を作り、書式の要素が作り直される。
        format!("<div>{}", wrap("<sub></p></sub></p>", "")),
        format!("<div>{}", wrap("<b><p></b>", "")),
        wrap("<p>a</p><table><tr><td>", ""),
        wrap("<div align=\"center\">", ""),
        wrap("<dl><dd>", ""),
    ]
}

#[test]
fn hostile_bodies_are_parsed_on_a_small_stack() {
    parse([30, 100, 500, 2000].into_iter().flat_map(nested).collect());
}

#[test]
fn hostile_bodies_are_drawn() {
    draw([30, 500, 900, 2000].into_iter().flat_map(nested).collect());
}

/// 上限ちょうどの深さは、そのまま部品に渡る。
#[test]
fn the_deepest_allowed_bodies_are_parsed_and_drawn() {
    let units = [
        "> ",
        "- ",
        "<div>",
        "<div align=\"center\">",
        "<table><tr><td>",
        "<details><b>",
        "<ul><li>",
        "<dl><dd>",
    ];
    let deepest = units.map(|unit| {
        (1..guard::MAX_DEPTH)
            .map(|n| format!("{}x\n", unit.repeat(n)))
            .take_while(|source| guard::is_safe(source))
            .last()
            .unwrap()
    });
    let texts = deepest.clone();
    on_stack(WORKER_STACK, move || {
        let mut cx = TestAppContext::single();
        for text in texts {
            cx.new(|cx| TextViewState::markdown(&text, cx));
            cx.run_until_parked();
        }
        cx.quit();
    });
    draw(deepest.into());
}

/// 本文を作る部品。
const PIECES: [&str; 78] = [
    "a",
    " ",
    "\n",
    "\n\n",
    "\\",
    "$",
    "$$",
    "`",
    "```\n",
    "*",
    "**",
    "_",
    "~~",
    "[",
    "]",
    "](",
    ")",
    "![",
    "[^a]",
    "[^a]: ",
    "[a]: ",
    "> ",
    "- ",
    "1. ",
    "# ",
    "|",
    "\n|-|\n",
    "<",
    ">",
    "&lt;",
    "&#60;",
    "<!--",
    "-->",
    "<!X",
    "<?",
    "?>",
    "<![CDATA[",
    "]]>",
    "<div>",
    "</div>",
    "\\<div>",
    "<b>",
    "</b>",
    "\\<b>",
    "<li>",
    "<dd>",
    "</li>",
    "<table>",
    "<td>",
    "</table>",
    "<details>\n",
    "<pre>",
    "<script>",
    "</x>",
    "<x>",
    "<img src=x>",
    "<iframe src=\"x\">",
    "<a href=\"https://a.example/$\">",
    "</a>",
    "https://a.example/$b$",
    "#12",
    "@me",
    "\t",
    "あ",
    "</p>",
    "<p>",
    "<sub>",
    "</sub>",
    "</dd>",
    "<dl>",
    "<dt>",
    "<ul>",
    "</ul>",
    "<tr>",
    "</td>",
    "<a>",
    "<h1>",
    "<hr>",
];

/// 閉じるタグを省けるものと、対が合わないと補われるもの。
const TAGS: [&str; 16] = [
    "<b>", "</b>", "<dd>", "</dd>", "<div>", "</div>", "<dl>", "</dl>", "<li>", "</li>", "<p>",
    "</p>", "<sub>", "</sub>", "<ul>", "</ul>",
];

/// 乱数で作った並びを何百回も重ねて、部品に解析させる。重ねるたびに深くなる形が残っていれば、スタックが
/// あふれる。守りの数え方の誤りも見つかるよう、守り自身では確かめない。
#[test]
fn whatever_is_repeated_the_view_can_parse_it() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed >> 33).unwrap() % limit
    };
    let sources = (0..600).map(|ix| {
        // 半分は、閉じるタグを省けるものと対の合わないものだけのブロックにする。
        let pieces: &[&str] = if ix % 2 == 0 { &TAGS } else { &PIECES };
        let mut pick = |most| -> String {
            (0..=random(most))
                .map(|_| pieces[random(pieces.len())])
                .collect()
        };
        let start = if ix % 2 == 0 { "<div>" } else { "" }.to_owned() + &pick(2);
        start + &pick(4).repeat(300)
    });
    parse(sources.collect());
}

/// 書かれたまま見せる形は、どの本文でも守りに通る。
#[test]
fn the_plain_form_is_always_safe() {
    for n in [1, 60, 2000] {
        for source in nested(n) {
            for source in [
                source.clone(),
                format!("```\n{source}\n````\n~~~\r\r\n{source}"),
            ] {
                assert!(guard::is_safe(&plain(&source)));
                assert!(guard::is_safe(&rewrite_large(&source, &repository())));
            }
        }
    }
}

/// 普段の本文は、守りに引っかからず、書き換えた形で見せる。
#[test]
fn ordinary_bodies_are_not_shown_as_plain() {
    let dependency_update = "Bumps [a](https://a.example/) from 1 to 2.\n<details>\n\
        <summary>Release notes</summary>\n<p><em>Sourced from <a href=\"https://a.example/\">a</a>.\
        </em></p>\n<blockquote>\n<h2>v2</h2>\n<ul>\n<li>One <code>x</code> \
        (<a href=\"https://a.example/1\">#1</a>)</li>\n<li>Two\n<ul>\n<li>Three</li>\n</ul>\n\
        </li>\n</ul>\n</blockquote>\n</details>\n<br />\n\n---\n\n- `@bot rebase`\n";
    let row = "<tr><td><img src=\"https://a.example/x.png\" width=\"200\"></td><td>a</td></tr>\n";
    for source in [
        dependency_update.to_owned(),
        format!("<table>\n<tbody>\n{}</tbody>\n</table>\n", row.repeat(200)),
        format!("<table><tr><td>a{}</table>", "<tr><td>b<td>c".repeat(100)),
        format!("<ul>{}</ul>", "<li>a<li>b".repeat(100)),
        "<picture>\n<source srcset=\"x\">\n<img src=\"https://a.example/x\">\n</picture>\n".into(),
        "<!-- describe -->\n## What\n\n- [x] a $5 b $6\n- [ ] c <!-- d -->\n".into(),
        "It costs $5, see https://a.example/$252Fa$252Fb and $6.\n\n$$\nx\n$$\n".into(),
        "a[^1] <sub>b</sub><br>c <kbd>d</kbd>\n\n[^1]: note\n\n|a|b|\n|-|-|\n|$1|<br>|\n".into(),
        "> [!NOTE]\n> a\n>\n> 1. b\n>    - c\n>      ```sh\n>      echo $A $B\n>      ```\n".into(),
        (0..12).fold(String::new(), |text, ix| text + &"  ".repeat(ix) + "- a\n"),
    ] {
        assert_ne!(rewrite(&source, &repository()), plain(&source), "{source}");
    }
}

/// 部品の解析は NUL を捨てるので、はさんでも、`table` は `p` のすぐ後にある。
#[test]
fn a_nul_does_not_hide_a_table_right_after_a_paragraph() {
    let table = "<table><tr><td>x</td></tr></table>";
    assert!(guard::is_safe(&format!("<p>a</p>b{table}")));
    for between in ["", " ", "\0", "\0 \0"] {
        assert!(
            !guard::is_safe(&format!("<p>a</p>{between}{table}")),
            "{between:?}"
        );
    }
}

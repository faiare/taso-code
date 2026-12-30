//! 止まっている間、エディタでマウスを重ねた変数の値を出す。

use std::path::PathBuf;

use anyhow::Result;
use gpui_kit::component::input::{HoverProvider, Rope, RopeExt as _};
use gpui_kit::{App, AppContext as _, Task, WeakEntity, Window};
use lsp_types::{Hover, HoverContents, MarkupContent, MarkupKind};

use super::protocol::Evaluated;
use super::runs::{Debugger, local_source};

/// 出す値の長さの上限（文字数）。
const MAX_VALUE: usize = 2_000;
/// 式を読む行の長さの上限（バイト数）。
const MAX_LINE: usize = 10_000;

/// `path` のファイルの変数の値。
pub struct ValueHover {
    debugger: WeakEntity<Debugger>,
    path: PathBuf,
}

impl ValueHover {
    pub fn new(debugger: WeakEntity<Debugger>, path: PathBuf) -> Self {
        Self { debugger, path }
    }
}

impl HoverProvider for ValueHover {
    /// 選んでいるフレームのファイルでなければ、`None`。値を読めないときも、失敗でなく `None` にする
    /// （変数でない語にも、マウスは重なる）。
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let asked = self.debugger.upgrade().and_then(|debugger| {
            debugger.update(cx, |debugger, cx| {
                let frame = debugger.active()?.current_frame()?;
                if local_source(frame)? != self.path {
                    return None;
                }
                let expression = expression_at(text, offset)?;
                let answer = debugger.ask(&expression, "hover", cx)?;
                Some((expression, answer))
            })
        });
        let Some((expression, answer)) = asked else {
            return Task::ready(Ok(None));
        };
        cx.background_spawn(async move { Ok(answer.await.ok().map(|it| card(&expression, &it))) })
    }
}

fn card(expression: &str, value: &Evaluated) -> Hover {
    let mut text = format!("{expression} = {}", value.result);
    if let Some((end, _)) = text.char_indices().nth(MAX_VALUE) {
        text.truncate(end);
        text.push('…');
    }
    // 値の中の「```」で、囲みを終わらせない。
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: format!("{fence}\n{text}\n{fence}"),
        }),
        range: None,
    }
}

/// `offset` の語と、その左に続くメンバーの参照（`user.name`・`$user->name`・`Foo::bar`）。
///
/// 評価で何かが動かないよう、呼び出しや添字の入ったものは式にしない。
fn expression_at(text: &Rope, offset: usize) -> Option<String> {
    let at = text.offset_to_point(offset);
    let line = text.slice_line(at.row);
    // 縮めたファイルなどの、極端に長い行は読まない。
    if line.len() > MAX_LINE {
        return None;
    }
    expression_in(&line.to_string(), at.column).map(str::to_owned)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '@')
}

fn expression_in(text: &str, offset: usize) -> Option<&str> {
    let (before, after) = text.split_at_checked(offset)?;
    let end = offset + after.find(|c| !is_word(c)).unwrap_or(after.len());
    let word_start = |end: usize| text[..end].trim_end_matches(is_word).len();
    let mut start = word_start(before.len());
    if start == end {
        return None;
    }
    // 呼び出している関数の名前は、値ではない。
    if text[end..].starts_with('(') {
        return None;
    }
    loop {
        let left = &text[..start];
        let Some(joint) = ["?->", "->", "::", "?.", "."]
            .into_iter()
            .find(|joint| left.ends_with(joint))
        else {
            break;
        };
        let owner_end = start - joint.len();
        let owner = word_start(owner_end);
        if owner == owner_end {
            // `f().name` や `a[0].name`・`..name`
            return None;
        }
        start = owner;
    }
    let expression = &text[start..end];
    (!expression.starts_with(|c: char| c.is_ascii_digit())).then_some(expression)
}

#[cfg(test)]
mod tests {
    use super::expression_in;

    #[test]
    fn a_word_is_read_with_the_members_on_its_left() {
        for (marked, expected) in [
            ("let to|tal = 1;", Some("total")),
            ("|total", Some("total")),
            ("print(user.na|me.first)", Some("user.name")),
            ("$user->na|me;", Some("$user->name")),
            ("$user?->na|me;", Some("$user?->name")),
            ("a?.b.c|", Some("a?.b.c")),
            ("Config::LI|MIT", Some("Config::LIMIT")),
            ("puts @na|me", Some("@name")),
            ("合|計 + 1", Some("合計")),
            // 動かすもの・途中からしか読めないもの・数
            ("user.sa|ve()", None),
            ("find(1).na|me", None),
            ("items[0].na|me", None),
            ("1|23", None),
            ("a | b", None),
        ] {
            let offset = marked.find('|').unwrap();
            let text = marked.replacen('|', "", 1);
            assert_eq!(expression_in(&text, offset), expected, "{marked}");
        }
    }
}

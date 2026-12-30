//! デバッグしているプログラムの出力と、式を評価した結果。

use std::collections::VecDeque;

use gpui_kit::{ListAlignment, ListState, SharedString, px};

/// 残す行の数。超えたら、古いものから捨てる。
const MAX_LINES: usize = 10_000;

/// 1 行の長さの上限（文字）。改行のない出力でも、描くのを軽く保つ。
const MAX_LINE: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    /// プログラムの出力。
    Standard,
    /// プログラムのエラー出力。
    Error,
    /// アダプタの知らせ。
    Console,
    /// 利用者が入れた式。
    Input,
}

impl OutputKind {
    /// DAP の `output` の `category` から。
    pub fn of(category: &str) -> Self {
        match category {
            "stdout" => Self::Standard,
            "stderr" => Self::Error,
            _ => Self::Console,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputLine {
    pub kind: OutputKind,
    pub text: SharedString,
}

pub struct Output {
    lines: VecDeque<OutputLine>,
    /// 最後の行が、改行で終わっていない。
    is_open: bool,
    /// 一覧のスクロール。いちばん下を見ている間は、足した行に付いていく。
    pub list: ListState,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            lines: VecDeque::new(),
            is_open: false,
            list: ListState::new(0, ListAlignment::Bottom, px(200.)),
        }
    }
}

impl Output {
    pub fn get(&self, ix: usize) -> Option<&OutputLine> {
        self.lines.get(ix)
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// すべての行。
    pub fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            text.push_str(&line.text);
            text.push('\n');
        }
        text
    }

    /// 出力の続きを足す。行の途中で切れて届いても、同じ種類なら 1 行につなぐ。
    pub fn push(&mut self, kind: OutputKind, text: &str) {
        let text = strip_escapes(text);
        for piece in text.split_inclusive('\n') {
            let (content, ends) = match piece.strip_suffix('\n') {
                Some(content) => (content.strip_suffix('\r').unwrap_or(content), true),
                None => (piece, false),
            };
            self.push_piece(kind, content);
            self.is_open = !ends;
        }
        let excess = self.lines.len().saturating_sub(MAX_LINES);
        if excess > 0 {
            self.lines.drain(..excess);
            self.list.splice(0..excess, 0);
        }
    }

    fn push_piece(&mut self, kind: OutputKind, content: &str) {
        let count = self.lines.len();
        if self.is_open
            && let Some(last) = self.lines.back_mut()
            && last.kind == kind
        {
            let joined = format!("{}{content}", last.text);
            last.text = shorten(&joined);
            self.list.splice(count - 1..count, 1);
            return;
        }
        self.lines.push_back(OutputLine {
            kind,
            text: shorten(content),
        });
        self.list.splice(count..count, 1);
    }

    /// 1 行以上の文を、前の出力とは別の行にして足す。
    pub fn push_message(&mut self, kind: OutputKind, text: &str) {
        self.is_open = false;
        self.push(kind, text);
        self.is_open = false;
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.is_open = false;
        self.list.reset(0);
    }
}

fn shorten(text: &str) -> SharedString {
    match text.char_indices().nth(MAX_LINE) {
        Some((end, _)) => format!("{}…", &text[..end]).into(),
        None => text.to_owned().into(),
    }
}

/// 色などの制御（`ESC [ … 文字` と `ESC ] … BEL`）を取り除く。
fn strip_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            plain.push(ch);
            continue;
        }
        match chars.next() {
            Some('[') => {
                chars.find(|ch| ('@'..='~').contains(ch));
            }
            Some(']') => {
                while let Some(ch) = chars.next() {
                    if ch == '\u{7}' || ch == '\u{1b}' && chars.next_if_eq(&'\\').is_some() {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::{MAX_LINE, MAX_LINES, Output, OutputKind, strip_escapes};

    fn lines(output: &Output) -> Vec<(OutputKind, &str)> {
        let lines = output.lines.iter();
        lines.map(|line| (line.kind, &*line.text)).collect()
    }

    #[test]
    fn pieces_of_a_line_are_joined_and_kinds_are_kept_apart() {
        let mut output = Output::default();
        output.push(OutputKind::Standard, "a");
        output.push(OutputKind::Standard, "b\r\nc\n\n");
        output.push(OutputKind::Standard, "d");
        output.push(OutputKind::Error, "e\n");
        output.push(OutputKind::Standard, "f");
        output.push_message(OutputKind::Input, "> x");
        output.push(OutputKind::Input, "y\n");
        let expected = [
            (OutputKind::Standard, "ab"),
            (OutputKind::Standard, "c"),
            (OutputKind::Standard, ""),
            (OutputKind::Standard, "d"),
            (OutputKind::Error, "e"),
            (OutputKind::Standard, "f"),
            (OutputKind::Input, "> x"),
            (OutputKind::Input, "y"),
        ];
        assert_eq!(lines(&output), expected);
        assert_eq!(output.list.item_count(), expected.len());
        assert_eq!(output.text(), "ab\nc\n\nd\ne\nf\n> x\ny\n");
        output.clear();
        assert!(output.is_empty());
        assert_eq!(output.list.item_count(), 0);
    }

    #[test]
    fn old_lines_and_the_end_of_long_lines_are_dropped() {
        let mut output = Output::default();
        output.push(OutputKind::Standard, &"x\n".repeat(MAX_LINES));
        output.push(OutputKind::Standard, "last\n");
        assert_eq!(output.lines.len(), MAX_LINES);
        assert_eq!(output.list.item_count(), MAX_LINES);
        assert_eq!(&*output.lines.back().unwrap().text, "last");
        output.push(OutputKind::Standard, &"長".repeat(MAX_LINE + 5));
        let last = &output.lines.back().unwrap().text;
        assert_eq!(last.chars().count(), MAX_LINE + 1);
    }

    #[test]
    fn colors_and_titles_are_stripped() {
        for (text, plain) in [
            ("\u{1b}[1;31mred\u{1b}[0m!", "red!"),
            ("\u{1b}]0;title\u{7}a", "a"),
            ("\u{1b}]8;;http://x\u{1b}\\link", "link"),
            ("a\u{1b}", "a"),
        ] {
            assert_eq!(strip_escapes(text), plain);
        }
    }
}

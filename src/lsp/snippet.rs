//! スニペット（`rgb(${1:red})$0` など）を、そのまま入れられる本文に直す。
//!
//! スニペットを求めなくても返すサーバー（vscode-langservers-extracted）がある。エディタは
//! 入力する場所を順に巡れないので、最初の場所だけをカーソルの位置として使う。変数と変換は
//! 使うサーバーがないので扱わず、書かれたまま残す。

/// 展開したスニペット。
#[derive(Debug, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// 最初に入力する場所（`$1` から数え、なければ `$0`、それもなければ末尾）の、`text` での
    /// バイト位置。仮の文字があれば、その後ろ。
    pub cursor: usize,
}

pub fn expand(snippet: &str) -> Expanded {
    let mut expansion = Expansion {
        rest: snippet,
        text: String::with_capacity(snippet.len()),
        first: None,
    };
    expansion.run(false);
    let cursor = expansion.first.map_or(expansion.text.len(), |(_, at)| at);
    Expanded {
        text: expansion.text,
        cursor,
    }
}

struct Expansion<'a> {
    rest: &'a str,
    text: String,
    /// これまでで最初に入力する場所の、順番と `text` での位置。
    first: Option<(u32, usize)>,
}

impl Expansion<'_> {
    /// 終わりまで展開する。`nested` なら、仮の文字を閉じる `}` まで。
    fn run(&mut self, nested: bool) {
        while let Some(ch) = self.next() {
            match ch {
                '\\' => {
                    let escaped = self.next_if(&['$', '}', '\\']);
                    self.text.push(escaped.unwrap_or('\\'));
                }
                '}' if nested => return,
                '$' if self.stop() => {}
                _ => self.text.push(ch),
            }
        }
    }

    /// `$` の後ろが入力する場所なら、展開して `true` を返す。
    fn stop(&mut self) -> bool {
        if let Some((number, rest)) = split_number(self.rest) {
            self.rest = rest;
            self.mark(number);
            return true;
        }
        let Some((number, rest)) = self.rest.strip_prefix('{').and_then(split_number) else {
            return false;
        };
        let mut rest = rest.chars();
        let kind = rest.next();
        if !matches!(kind, Some('}' | ':' | '|')) {
            return false;
        }
        self.rest = rest.as_str();
        match kind {
            Some(':') => self.run(true),
            Some('|') => self.first_choice(),
            _ => {}
        }
        self.mark(number);
        true
    }

    /// `a,b|}` の最初の選択肢を入れ、残りを読み飛ばす。
    fn first_choice(&mut self) {
        let mut chosen = false;
        while let Some(ch) = self.next() {
            let ch = match ch {
                '|' if self.next_if(&['}']).is_some() => return,
                ',' => {
                    chosen = true;
                    continue;
                }
                '\\' => self.next_if(&[',', '|', '$', '}', '\\']).unwrap_or(ch),
                _ => ch,
            };
            if !chosen {
                self.text.push(ch);
            }
        }
    }

    fn mark(&mut self, number: u32) {
        // `$0` は最後に入力する場所。
        let order = if number == 0 { u32::MAX } else { number };
        if self.first.is_none_or(|(first, _)| order < first) {
            self.first = Some((order, self.text.len()));
        }
    }

    fn next(&mut self) -> Option<char> {
        let mut rest = self.rest.chars();
        let ch = rest.next()?;
        self.rest = rest.as_str();
        Some(ch)
    }

    fn next_if(&mut self, wanted: &[char]) -> Option<char> {
        self.rest.starts_with(wanted).then(|| self.next())?
    }
}

/// 先頭の数と、その後ろ。
fn split_number(text: &str) -> Option<(u32, &str)> {
    let end = text
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    Some((number.parse().ok()?, rest))
}

#[cfg(test)]
mod tests;

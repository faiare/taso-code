//! 書きかけでも読める、位置の分かる JSON の読み取り。
//!
//! `serde_json` は、位置が分からず、書きかけのファイルをすべて拒む。ここでは、抜けたカンマや閉じていない
//! 括弧があっても、読めるところを読む。`bun.lock` のような、コメントと末尾のカンマのあるものも読める。

use std::ops::Range;

/// これより深い入れ子は読まない（再帰で読むため）。
const MAX_DEPTH: usize = 64;

pub struct Node {
    /// 文字列なら引用符の内側、ほかは全体の範囲（バイト）。
    pub span: Range<usize>,
    pub kind: Kind,
}

pub enum Kind {
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
    String(String),
    /// 数・真偽値・`null`。
    Other,
}

impl Node {
    pub fn get(&self, key: &str) -> Option<&Self> {
        self.entries()
            .iter()
            .find_map(|(name, node)| (name == key).then_some(node))
    }

    /// オブジェクトの中身。ほかのものなら空。
    pub fn entries(&self) -> &[(String, Self)] {
        match &self.kind {
            Kind::Object(entries) => entries,
            _ => &[],
        }
    }

    /// 配列の中身。ほかのものなら空。
    pub fn items(&self) -> &[Self] {
        match &self.kind {
            Kind::Array(items) => items,
            _ => &[],
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match &self.kind {
            Kind::String(text) => Some(text),
            _ => None,
        }
    }
}

/// `text` の最初の値。何もなければ `None`。
pub fn parse(text: &str) -> Option<Node> {
    Parser { text, at: 0 }.value(0)
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// 空白とコメントを飛ばして、次の文字を見る。
    fn next(&mut self) -> Option<u8> {
        loop {
            let rest = &self.text[self.at..];
            let trimmed = rest.trim_start_matches([' ', '\t', '\r', '\n', '\u{feff}']);
            self.at += rest.len() - trimmed.len();
            let comment = if trimmed.starts_with("//") {
                trimmed.find('\n').unwrap_or(trimmed.len())
            } else if trimmed.starts_with("/*") {
                trimmed.find("*/").map_or(trimmed.len(), |end| end + 2)
            } else {
                return self.peek();
            };
            self.at += comment;
        }
    }

    fn skip_char(&mut self) {
        self.at += self.text[self.at..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
    }

    fn value(&mut self, depth: usize) -> Option<Node> {
        let first = self.next()?;
        let start = self.at;
        let kind = match first {
            b'"' => {
                let (text, span) = self.string();
                return Some(Node {
                    span,
                    kind: Kind::String(text),
                });
            }
            b'{' | b'[' if depth >= MAX_DEPTH => {
                self.at = self.text.len();
                Kind::Other
            }
            b'{' => {
                self.at += 1;
                Kind::Object(self.object(depth))
            }
            b'[' => {
                self.at += 1;
                Kind::Array(self.array(depth))
            }
            b',' | b':' | b'}' | b']' => return None,
            _ => {
                let rest = &self.text[start..];
                let end = rest.find(|ch: char| ch.is_whitespace() || ",:{}[]\"".contains(ch));
                self.at += end.unwrap_or(rest.len());
                Kind::Other
            }
        };
        Some(Node {
            span: start..self.at,
            kind,
        })
    }

    fn object(&mut self, depth: usize) -> Vec<(String, Node)> {
        let mut entries = Vec::new();
        while let Some(next) = self.next() {
            match next {
                b'}' => {
                    self.at += 1;
                    break;
                }
                // 閉じ忘れ。外側の配列に任せる。
                b']' => break,
                b'"' => {
                    let (key, _) = self.string();
                    if self.next() != Some(b':') {
                        continue;
                    }
                    self.at += 1;
                    self.next();
                    let start = self.at;
                    let Some(value) = self.value(depth + 1) else {
                        continue;
                    };
                    // 値を書いていない項目の後では、次の項目の名前を値と取り違えない。
                    if matches!(value.kind, Kind::String(_)) && self.next() == Some(b':') {
                        self.at = start;
                        continue;
                    }
                    entries.push((key, value));
                }
                _ => self.skip_char(),
            }
        }
        entries
    }

    fn array(&mut self, depth: usize) -> Vec<Node> {
        let mut items = Vec::new();
        while let Some(next) = self.next() {
            match next {
                b']' => {
                    self.at += 1;
                    break;
                }
                b'}' => break,
                b',' | b':' => self.at += 1,
                _ => items.extend(self.value(depth + 1)),
            }
        }
        items
    }

    /// 文字列と、引用符の内側の範囲。閉じていなければ、行の終わりまで。
    fn string(&mut self) -> (String, Range<usize>) {
        self.at += 1;
        let start = self.at;
        let bytes = self.text.as_bytes();
        let mut end = start;
        while let Some(byte) = bytes.get(end) {
            match byte {
                b'"' | b'\n' | b'\r' => break,
                b'\\'
                    if bytes
                        .get(end + 1)
                        .is_some_and(|next| !b"\r\n".contains(next)) =>
                {
                    end += 2;
                }
                _ => end += 1,
            }
        }
        // エスケープの次が複数バイトの文字だと、その途中で止まることはない（続きのバイトは、上のどれとも
        // 一致しない）が、終わりを越えることはある。
        let end = end.min(bytes.len());
        self.at = end + usize::from(bytes.get(end) == Some(&b'"'));
        let raw = &self.text[start..end];
        let text = if raw.contains('\\') {
            serde_json::from_str(&format!("\"{raw}\"")).unwrap_or_else(|_| raw.to_owned())
        } else {
            raw.to_owned()
        };
        (text, start..end)
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, MAX_DEPTH, Node, parse};

    fn string<'a>(node: &'a Node, keys: &[&str]) -> Option<&'a str> {
        keys.iter()
            .try_fold(node, |node, key| node.get(key))?
            .as_str()
    }

    #[test]
    fn values_are_read_with_their_positions() {
        let text = r#"{"a": {"日本": "x\"y"}, "b": [1, "z"], "c": null}"#;
        let node = parse(text).unwrap();
        let value = node.get("a").unwrap().get("日本").unwrap();
        assert_eq!(value.as_str(), Some("x\"y"));
        assert_eq!(&text[value.span.clone()], r#"x\"y"#);
        let items = node.get("b").unwrap().items();
        assert_eq!(&text[items[0].span.clone()], "1");
        assert_eq!(items[1].as_str(), Some("z"));
        assert!(matches!(node.get("c").unwrap().kind, Kind::Other));
    }

    #[test]
    fn comments_and_trailing_commas_are_allowed() {
        let node = parse("// x\n{\"a\": \"1\", /* y */ \"b\": [\"2\",],}").unwrap();
        assert_eq!(string(&node, &["a"]), Some("1"));
        assert_eq!(node.get("b").unwrap().items().len(), 1);
    }

    #[test]
    fn what_can_be_read_is_read_from_an_unfinished_file() {
        // 値がない・引用符が閉じていない・カンマがない・括弧が閉じていない。
        let text = "{\"d\": {\n\"a\": \n\"b\": \"^1\n\"c\": \"2\"\n\"e\"\n\"f\": \"3\"";
        let node = parse(text).unwrap();
        assert_eq!(string(&node, &["d", "a"]), None);
        assert_eq!(string(&node, &["d", "b"]), Some("^1"));
        assert_eq!(string(&node, &["d", "c"]), Some("2"));
        assert_eq!(string(&node, &["d", "f"]), Some("3"));
    }

    #[test]
    fn every_prefix_is_read_without_panicking() {
        let text = r#"{"a": {"日本\u3042": "x\"é\\"}, "b": [1, {"c": tru}, "z"]} // é"#;
        for end in (0..=text.len()).filter(|end| text.is_char_boundary(*end)) {
            parse(&text[..end]);
            parse(&text[end..]);
        }
        parse("\"\\日");
        parse(&"[".repeat(MAX_DEPTH * 1000));
    }
}

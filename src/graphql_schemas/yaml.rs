//! 設定に使われる範囲の YAML を、JSON の値として読む。

use std::collections::HashMap;

use serde_json::{Map, Value};
use tree_sitter::Node;

use crate::docker_paths::parse;

/// 作る値の数の上限。アンカーを重ねて参照すると、短いファイルでも際限なく増やせる。
const MAX_VALUES: usize = 100_000;
/// 作る文字列の大きさの合計の上限（バイト）。長い文字列も、アンカーで何度も参照できる。
const MAX_TEXT: usize = 4 * 1024 * 1024;
/// 入れ子の深さの上限。自分自身を指すアンカーもある。
const MAX_DEPTH: usize = 32;

/// 初めの文書の値。引用符のない `true` や数も、書かれたままの文字列にする。複数行の文字列など、
/// 読まない書き方は `null`。壊れているか、大きすぎれば `None`。
pub fn read(source: &str) -> Option<Value> {
    let tree = parse(source, &tree_sitter_yaml::LANGUAGE.into())?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut reader = Reader {
        source,
        anchors: HashMap::new(),
        values: 0,
        text: 0,
    };
    let document = children(tree.root_node()).into_iter().next()?;
    reader.value(*children(document).last()?, 0)
}

/// 値を持つ子。注釈（アンカー・型・コメント）は除く。
fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk())
        .filter(|child| !matches!(child.kind(), "anchor" | "tag" | "comment"))
        .collect()
}

struct Reader<'a> {
    source: &'a str,
    /// ここまでに読んだアンカー。YAML では、参照より前に書く。
    anchors: HashMap<&'a str, Node<'a>>,
    values: usize,
    text: usize,
}

impl<'a> Reader<'a> {
    fn text(&self, node: Node<'a>) -> &'a str {
        &self.source[node.byte_range()]
    }

    fn value(&mut self, node: Node<'a>, depth: usize) -> Option<Value> {
        self.values += 1;
        if self.values > MAX_VALUES || depth > MAX_DEPTH {
            return None;
        }
        let value = match node.kind() {
            "block_node" | "flow_node" => {
                let anchor = node
                    .named_children(&mut node.walk())
                    .find(|child| child.kind() == "anchor");
                if let Some(anchor) = anchor {
                    let name = self.text(anchor).trim_start_matches('&');
                    self.anchors.insert(name, node);
                }
                match children(node).last() {
                    Some(content) => self.value(*content, depth)?,
                    None => Value::Null,
                }
            }
            "alias" => {
                let name = self.text(node).trim_start_matches('*');
                match self.anchors.get(name) {
                    Some(target) => self.value(*target, depth + 1)?,
                    None => Value::Null,
                }
            }
            "block_mapping" | "flow_mapping" => self.mapping(node, depth)?,
            "block_sequence" | "flow_sequence" => {
                let mut items = Vec::new();
                for item in children(node) {
                    let item = if item.kind() == "block_sequence_item" {
                        children(item).last().copied()
                    } else {
                        Some(item)
                    };
                    items.push(match item {
                        // `[a: b]` は、1 組だけの対応表。
                        Some(pair) if pair.kind() == "flow_pair" => {
                            let mut map = Map::new();
                            self.pair(pair, &mut map, &mut Map::new(), depth)?;
                            Value::Object(map)
                        }
                        Some(item) => self.value(item, depth + 1)?,
                        None => Value::Null,
                    });
                }
                Value::Array(items)
            }
            "plain_scalar" | "single_quote_scalar" | "double_quote_scalar" => {
                let written = self.text(node);
                self.text += written.len();
                if self.text > MAX_TEXT {
                    return None;
                }
                scalar(node.kind(), written).map_or(Value::Null, Value::String)
            }
            _ => Value::Null,
        };
        Some(value)
    }

    fn mapping(&mut self, node: Node<'a>, depth: usize) -> Option<Value> {
        let (mut own, mut merged) = (Map::new(), Map::new());
        for pair in children(node) {
            self.pair(pair, &mut own, &mut merged, depth)?;
        }
        // 自分のものを、`<<` で取り込んだものより優先する。
        for (key, value) in merged {
            own.entry(key).or_insert(value);
        }
        Some(Value::Object(own))
    }

    fn pair(
        &mut self,
        pair: Node<'a>,
        own: &mut Map<String, Value>,
        merged: &mut Map<String, Value>,
        depth: usize,
    ) -> Option<()> {
        let Some(key) = pair.child_by_field_name("key") else {
            return Some(());
        };
        let Value::String(key) = self.value(key, depth + 1)? else {
            return Some(());
        };
        let value = match pair.child_by_field_name("value") {
            Some(value) => self.value(value, depth + 1)?,
            None => Value::Null,
        };
        if key == "<<" {
            let sources = match value {
                Value::Array(sources) => sources,
                source => vec![source],
            };
            for source in sources {
                if let Value::Object(source) = source {
                    for (key, value) in source {
                        merged.entry(key).or_insert(value);
                    }
                }
            }
        } else {
            own.insert(key, value);
        }
        Some(())
    }
}

/// 1 行に書かれた文字列。
fn scalar(kind: &str, written: &str) -> Option<String> {
    if written.contains('\n') {
        return None;
    }
    match kind {
        // エスケープは、JSON と同じものだけを読む。
        "double_quote_scalar" => serde_json::from_str(written).ok(),
        "single_quote_scalar" => {
            let inner = written.strip_prefix('\'')?.strip_suffix('\'')?;
            Some(inner.replace("''", "'"))
        }
        _ => Some(written.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::sync::mpsc;
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    #[test]
    fn block_and_flow_styles_are_read() {
        let source = "a:\n  - b\n  - c: d\n    e: f\ng: {h: i, j: [k, l]}\n";
        assert_eq!(
            read(source).unwrap(),
            json!({"a": ["b", {"c": "d", "e": "f"}], "g": {"h": "i", "j": ["k", "l"]}})
        );
    }

    #[test]
    fn scalars_are_strings_without_their_quotes_and_comments() {
        let source = "# head\na: \"x # y\" # tail\nb: 'it''s'\nc: \"q\\\"\\\\z\"\n\
                      \"d e\": http://example.com/a#b\nf: true\ng: 12\n";
        assert_eq!(
            read(source).unwrap(),
            json!({
                "a": "x # y",
                "b": "it's",
                "c": "q\"\\z",
                "d e": "http://example.com/a#b",
                "f": "true",
                "g": "12",
            })
        );
    }

    #[test]
    fn a_key_without_a_value_is_null() {
        assert_eq!(
            read("a:\nb: c\nd:\n").unwrap(),
            json!({"a": null, "b": "c", "d": null})
        );
    }

    #[test]
    fn aliases_repeat_the_anchored_value() {
        let source = "a: &x\n  b: c\nd: *x\ne: [&y f, *y]\n";
        assert_eq!(
            read(source).unwrap(),
            json!({"a": {"b": "c"}, "d": {"b": "c"}, "e": ["f", "f"]})
        );
    }

    #[test]
    fn merge_keys_add_the_entries_that_are_not_written() {
        let source = "one: &one\n  a: \"1\"\n  b: \"1\"\ntwo: &two\n  b: \"2\"\n  c: \"2\"\n\
                      single:\n  <<: *one\n  a: own\nmany:\n  c: own\n  <<: [*one, *two]\n";
        let value = read(source).unwrap();
        assert_eq!(value["single"], json!({"a": "own", "b": "1"}));
        // 並びは、前のものが優先。
        assert_eq!(value["many"], json!({"a": "1", "b": "1", "c": "own"}));
    }

    /// 読み終わることだけを確かめる。結果はどちらでもよい。
    #[track_caller]
    fn finishes(source: String) {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || sender.send(read(&source).is_some()));
        receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("YAML の読み取りが終わらないか、落ちました");
    }

    #[test]
    fn anchors_referring_to_themselves_finish() {
        for source in [
            "a: &a [*a]\n",
            "a: &a\n  b: *a\n",
            "a: &a\n  <<: *a\n",
            "a: &a [*a, *a, *a, *a, *a, *a, *a, *a]\n",
            "&a a: *a\n",
        ] {
            finishes(source.to_owned());
        }
    }

    #[test]
    fn multiplying_aliases_finish() {
        let mut list = "a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n".to_owned();
        let mut merge = "a0: &a0 {k: v}\n".to_owned();
        for level in 1..30 {
            let below = level - 1;
            let aliases = vec![format!("*a{below}"); 10].join(", ");
            let _ = writeln!(list, "a{level}: &a{level} [{aliases}]");
            let _ = writeln!(merge, "a{level}: &a{level}\n  <<: [{aliases}]");
        }
        finishes(list);
        finishes(merge);
    }

    #[test]
    fn deeply_nested_values_finish() {
        finishes(format!("a: {}{}\n", "[".repeat(10_000), "]".repeat(10_000)));
    }

    #[test]
    fn a_long_text_repeated_by_aliases_is_given_up() {
        let text = "x".repeat(100_000);
        let repeat =
            |count: usize| format!("a: &a {text}\nb: [{}]\n", vec!["*a"; count].join(", "));
        assert!(read(&repeat(3)).is_some());
        assert_eq!(read(&repeat(10_000)), None);
    }
}

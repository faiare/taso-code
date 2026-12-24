//! 見つかった一致を、何に置き換えるか。

use std::ops::Range;

use super::captures::{Captures, Check};
use crate::git::{GrepLine, GrepQuery, GrepSource};

/// 置換後の文の一部。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// `$0` か `$1` など。
    Group(usize),
}

/// 1 つの一致をどうするか。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// 元の行の `range` を `new` にする。
    Replace { range: Range<usize>, new: String },
    /// 置き換えても変わらない。
    Unchanged,
    /// 置き換えられない理由。
    Refused(&'static str),
}

const NOT_KEPT: &str = "行が長すぎるか、UTF-8 ではありません";
const DISAGREES: &str = "正規表現の一致を確かめられません";

/// 検索の一致を置き換えるもの。
pub struct Replacer {
    parts: Vec<Part>,
    /// 正規表現でなければ `None`。
    regex: Option<Pattern>,
}

struct Pattern {
    /// 手元で同じ一致を作れなければ `None`。
    captures: Option<Captures>,
    /// 前にあるものを見て、一致しないことを決めるか（否定の後読み）。
    rejects_by_before: bool,
    /// 一致の直前の文字を見るか。
    looks_before: bool,
}

impl Replacer {
    /// `query` の一致を `template` に置き換える。使えなければ、利用者に見せる理由を返す。
    pub fn new(query: &GrepQuery, template: &str) -> Result<Self, String> {
        if !query.regex {
            return Ok(Self {
                parts: vec![Part::Text(template.to_owned())],
                regex: None,
            });
        }
        let parts = parse(template);
        let last = parts.iter().filter_map(|part| match part {
            Part::Group(number) => Some(*number),
            Part::Text(_) => None,
        });
        let last = last.max().unwrap_or(0);
        let captures = Captures::new(query);
        if last > 0 {
            let groups = captures.as_ref().map(Captures::groups).map_err(|reason| {
                format!("この正規表現には{reason}ため、一致した部分（$1 など）を使えません")
            })?;
            if last > groups {
                return Err(format!(
                    "${last} に当たる ( ) がありません（正規表現の ( ) は {groups} 個です）"
                ));
            }
        }
        let has = |marks: &[&str]| marks.iter().any(|mark| query.text.contains(mark));
        Ok(Self {
            parts,
            regex: Some(Pattern {
                captures: captures.ok(),
                rejects_by_before: has(&["(?<!", "(*n", "(?(", r"\K"]),
                looks_before: has(&["(?<", r"\b", r"\B", r"\G", "(*"]),
            }),
        })
    }

    /// `line` の一致のそれぞれをどうするか。`line.matches` と同じ順に並ぶ。
    pub fn changes(&self, line: &GrepLine) -> Vec<Change> {
        let Some(source) = &line.source else {
            return vec![Change::Refused(NOT_KEPT); line.matches.len()];
        };
        (0..source.matches.len())
            .map(|ix| self.change(source, ix))
            .collect()
    }

    fn change(&self, source: &GrepSource, ix: usize) -> Change {
        let range = &source.matches[ix];
        let Some(groups) = self.groups(source, ix) else {
            return Change::Refused(DISAGREES);
        };
        // 改行の一部の `\r` は、置き換えず、置換後の文にも入れない。
        let content = source.text.strip_suffix('\r').unwrap_or(&source.text);
        let clip =
            |range: &Range<usize>| range.start.min(content.len())..range.end.min(content.len());
        let range = clip(range);
        if range.is_empty() {
            return Change::Unchanged;
        }
        let mut new = String::new();
        for part in &self.parts {
            match part {
                Part::Text(text) => new.push_str(text),
                // 一致に使われなかった括弧は、空になる。
                Part::Group(number) => {
                    if let Some(group) = groups.get(*number).and_then(Option::as_ref) {
                        new.push_str(&content[clip(group)]);
                    }
                }
            }
        }
        if content[range.clone()] == new {
            Change::Unchanged
        } else {
            Change::Replace { range, new }
        }
    }

    /// `ix` 番目の一致の、`$0` から順の範囲。`git` の答えを信じられなければ `None`。
    ///
    /// `git` は、同じ行の 2 つ目からを、前の一致の後ろを行の先頭とみなして探す。そのため
    /// `\bfoo` は `foofoo` の 2 つ目にも一致する。
    fn groups(&self, source: &GrepSource, ix: usize) -> Option<Vec<Option<Range<usize>>>> {
        let range = &source.matches[ix];
        let whole = || Some(vec![Some(range.clone())]);
        let Some(pattern) = &self.regex else {
            return whole();
        };
        if let Some(captures) = &pattern.captures {
            match captures.check(&source.text, range) {
                Check::Same(groups) => return Some(groups),
                Check::Different => return None,
                Check::Unsure if self.uses_groups() => return None,
                Check::Unsure => {}
            }
        }
        let Some(before) = ix.checked_sub(1).map(|ix| &source.matches[ix]) else {
            return whole();
        };
        let unreliable =
            pattern.rejects_by_before || (pattern.looks_before && before.end == range.start);
        if unreliable { None } else { whole() }
    }

    fn uses_groups(&self) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(part, Part::Group(number) if *number > 0))
    }
}

/// `$1`・`${1}`・`$0`・`$$` を読む。ほかの `$` は、そのままの文字にする（PHP の変数など）。
fn parse(template: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut rest = template;
    while let Some(at) = rest.find('$') {
        text.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if let Some(after) = after.strip_prefix('$') {
            text.push('$');
            rest = after;
        } else if let Some((number, after)) = group_number(after) {
            if !text.is_empty() {
                parts.push(Part::Text(std::mem::take(&mut text)));
            }
            parts.push(Part::Group(number));
            rest = after;
        } else {
            text.push('$');
            rest = after;
        }
    }
    text.push_str(rest);
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    parts
}

/// `$` の後の番号と、その続き。
fn group_number(text: &str) -> Option<(usize, &str)> {
    let braced = text.strip_prefix('{');
    let digits = braced.unwrap_or(text);
    let end = digits
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(digits.len());
    let number = digits[..end].parse().ok()?;
    let rest = &digits[end..];
    Some((
        number,
        if braced.is_some() {
            rest.strip_prefix('}')?
        } else {
            rest
        },
    ))
}

/// `line` の見せる文に置換後の形を並べたもの。
pub struct Preview {
    pub text: String,
    /// 置き換える元の文。
    pub removed: Vec<Range<usize>>,
    /// 置換後の文。
    pub added: Vec<Range<usize>>,
    /// 置き換えない一致。
    pub kept: Vec<Range<usize>>,
    /// 置き換えた後の行（読み上げ用）。
    pub after: String,
    /// 置き換えられない一致があれば、その理由。
    pub refused: Option<&'static str>,
}

impl Preview {
    pub fn new(line: &GrepLine, changes: &[Change]) -> Self {
        let mut preview = Self {
            text: String::new(),
            removed: Vec::new(),
            added: Vec::new(),
            kept: Vec::new(),
            after: String::new(),
            refused: None,
        };
        let mut copied = 0;
        for (range, change) in line.matches.iter().zip(changes) {
            preview.text.push_str(&line.text[copied..range.end]);
            preview.after.push_str(&line.text[copied..range.start]);
            copied = range.end;
            let old = &line.text[range.clone()];
            let shown = preview.text.len() - old.len()..preview.text.len();
            match change {
                Change::Replace { new, .. } => {
                    let new = new.replace(char::is_control, " ");
                    preview.removed.push(shown);
                    let from = preview.text.len();
                    preview.text.push_str(&new);
                    if !new.is_empty() {
                        preview.added.push(from..preview.text.len());
                    }
                    preview.after.push_str(&new);
                }
                Change::Unchanged => {
                    preview.kept.push(shown);
                    preview.after.push_str(old);
                }
                Change::Refused(reason) => {
                    preview.kept.push(shown);
                    preview.after.push_str(old);
                    preview.refused = Some(reason);
                }
            }
        }
        preview.text.push_str(&line.text[copied..]);
        preview.after.push_str(&line.text[copied..]);
        preview
    }
}

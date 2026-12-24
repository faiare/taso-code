//! 見つかった一致を、何に置き換えるか。

use std::fmt;
use std::ops::Range;

use super::captures::{Captures, Check, Unreadable};
use crate::git::{GrepLine, GrepQuery, GrepSource};
use crate::localization::{plural, tr, tr_format};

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

fn not_kept() -> &'static str {
    tr!(
        "行が長すぎるか、UTF-8 ではありません",
        "the line is too long or is not UTF-8",
        "줄이 너무 길거나 UTF-8이 아닙니다"
    )
}

fn disagrees() -> &'static str {
    tr!(
        "正規表現の一致を確かめられません",
        "the regex match could not be confirmed",
        "정규식의 일치 항목을 확인할 수 없습니다"
    )
}

/// 置換後の文を使えない理由。
#[derive(Debug, PartialEq, Eq)]
pub enum InvalidTemplate {
    /// `$1` などを使っているが、一致した部分が分からない。
    NoCaptures(Unreadable),
    /// `$last` に当たる括弧がない。括弧は `groups` 個。
    NoGroup { last: usize, groups: usize },
}

impl fmt::Display for InvalidTemplate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCaptures(Unreadable::LookAround) => f.write_str(tr!(
                "この正規表現には先読みか後読みがあるため、一致した部分（$1 など）を使えません",
                "Groups such as $1 cannot be used, because the regex has a lookahead or lookbehind",
                "정규식에 전방 탐색이나 후방 탐색이 있어 그룹($1 등)을 사용할 수 없습니다"
            )),
            Self::NoCaptures(Unreadable::Backreference) => f.write_str(tr!(
                "この正規表現には後方参照があるため、一致した部分（$1 など）を使えません",
                "Groups such as $1 cannot be used, because the regex has a backreference",
                "정규식에 역참조가 있어 그룹($1 등)을 사용할 수 없습니다"
            )),
            Self::NoCaptures(Unreadable::RepeatedEmpty) => f.write_str(tr!(
                "この正規表現には空の文にも一致するものを繰り返しているため、\
                 一致した部分（$1 など）を使えません",
                "Groups such as $1 cannot be used, because the regex repeats something that can \
                 match empty text",
                "정규식이 빈 텍스트와도 일치하는 항목을 반복하여 그룹($1 등)을 사용할 수 없습니다"
            )),
            Self::NoCaptures(Unreadable::Syntax) => f.write_str(tr!(
                "この正規表現には検索と同じ読み方ができない書き方があるため、\
                 一致した部分（$1 など）を使えません",
                "Groups such as $1 cannot be used, because the regex has syntax that cannot be \
                 read the same way as in the search",
                "정규식에 검색과 똑같이 해석할 수 없는 구문이 있어 그룹($1 등)을 사용할 수 없습니다"
            )),
            Self::NoGroup { last, groups } => {
                let noun = plural(*groups, "group", "groups");
                f.write_str(&tr_format!(
                    "${last} に当たる ( ) がありません（正規表現の ( ) は {groups} 個です）",
                    "There is no group for ${last} (the regex has {groups} {noun})",
                    "${last}에 해당하는 그룹이 없습니다(정규식의 그룹은 {groups}개입니다)"
                ))
            }
        }
    }
}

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
    pub fn new(query: &GrepQuery, template: &str) -> Result<Self, InvalidTemplate> {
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
            let groups = captures
                .as_ref()
                .map(Captures::groups)
                .map_err(|reason| InvalidTemplate::NoCaptures(*reason))?;
            if last > groups {
                return Err(InvalidTemplate::NoGroup { last, groups });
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
            return vec![Change::Refused(not_kept()); line.matches.len()];
        };
        (0..source.matches.len())
            .map(|ix| self.change(source, ix))
            .collect()
    }

    fn change(&self, source: &GrepSource, ix: usize) -> Change {
        let range = &source.matches[ix];
        let Some(groups) = self.groups(source, ix) else {
            return Change::Refused(disagrees());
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

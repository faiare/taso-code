//! `.editorconfig` の決まりと、フォーマッタがないときの最低限の整形。

use std::fs;
use std::ops::Range;
use std::path::Path;

use crate::editing::reformat::whole_lines;

/// 1 つのファイルに当てはまる決まり。書かれていない項目は `None`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub hard_tabs: Option<bool>,
    pub indent_size: Option<usize>,
    pub tab_width: Option<usize>,
    pub trim_trailing_whitespace: Option<bool>,
    pub insert_final_newline: Option<bool>,
}

/// `path` に当てはまる決まり。上のディレクトリへ、`root = true` のファイルまで探す。
/// 近いファイルと、ファイルの中で後に書かれたものを優先する。
pub fn style_for(path: &Path) -> Style {
    let mut files = Vec::new();
    for dir in path.ancestors().skip(1) {
        let Ok(text) = fs::read_to_string(dir.join(".editorconfig")) else {
            continue;
        };
        let root = is_root(&text);
        files.push((dir, text));
        if root {
            break;
        }
    }
    let mut style = Style::default();
    for (dir, text) in files.iter().rev() {
        if let Some(relative) = path.strip_prefix(dir).ok().and_then(Path::to_str) {
            style.read(text, relative);
        }
    }
    style
}

/// 行の `名前 = 値`（小文字にしたもの）。
fn property(line: &str) -> Option<(String, String)> {
    let (name, value) = line.split_once('=')?;
    // 値の後ろに、空白を挟んでコメントを書ける。
    let value = [" #", " ;"]
        .iter()
        .filter_map(|mark| value.find(mark))
        .min()
        .map_or(value, |end| &value[..end]);
    Some((
        name.trim().to_ascii_lowercase(),
        value.trim().to_ascii_lowercase(),
    ))
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', ';']))
}

/// 最初の節より前に `root = true` があるか。
fn is_root(text: &str) -> bool {
    lines(text)
        .take_while(|line| !line.starts_with('['))
        .filter_map(property)
        .any(|(name, value)| name == "root" && value == "true")
}

impl Style {
    /// `.editorconfig` の中身 `text` のうち、`relative`（それがあるディレクトリから）に
    /// 当てはまる節を読む。
    fn read(&mut self, text: &str, relative: &str) {
        let mut applies = false;
        for line in lines(text) {
            if let Some(pattern) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                applies = matches(pattern, relative);
            } else if applies && let Some((name, value)) = property(line) {
                self.set(&name, &value);
            }
        }
    }

    fn set(&mut self, name: &str, value: &str) {
        let flag = match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        let size = value.parse().ok().filter(|size| (1..=16).contains(size));
        match name {
            "indent_style" => {
                self.hard_tabs = match value {
                    "tab" => Some(true),
                    "space" => Some(false),
                    _ => None,
                }
            }
            // `tab` は、`tab_width` に従う指定。
            "indent_size" => self.indent_size = size,
            "tab_width" => self.tab_width = size,
            "trim_trailing_whitespace" => self.trim_trailing_whitespace = flag,
            "insert_final_newline" => self.insert_final_newline = flag,
            _ => {}
        }
    }

    /// 1 段の字下げの幅。書かれていなければ `default`。
    pub fn width(&self, default: usize) -> usize {
        self.indent_size.or(self.tab_width).unwrap_or(default)
    }
}

/// `pattern` が `relative` に一致するか。`/` を含まなければ、どのディレクトリのファイルにも一致する。
fn matches(pattern: &str, relative: &str) -> bool {
    let (pattern, path) = match pattern.strip_prefix('/') {
        Some(pattern) => (pattern, relative),
        None if pattern.contains('/') => (pattern, relative),
        None => (pattern, relative.rsplit('/').next().unwrap_or(relative)),
    };
    expand(pattern, 0).iter().any(|pattern| {
        let pattern: Vec<char> = pattern.chars().collect();
        let path: Vec<char> = path.chars().collect();
        glob(&pattern, &path)
    })
}

/// 展開する組み合わせの上限。
const MAX_PATTERNS: usize = 256;

/// `{a,b}` と `{1..3}` を展開する。選ぶもののない `{a}` は、そのままの文字として扱う。
/// `from` より前の `{` は、展開しないと決めたもの。
fn expand(pattern: &str, from: usize) -> Vec<String> {
    let Some(open) = pattern[from..].find('{').map(|ix| from + ix) else {
        return vec![pattern.to_owned()];
    };
    let mut depth = 0usize;
    let mut commas = Vec::new();
    let mut close = None;
    for (ix, ch) in pattern[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + ix);
                    break;
                }
            }
            ',' if depth == 1 => commas.push(open + ix),
            _ => {}
        }
    }
    let Some(close) = close else {
        return vec![pattern.to_owned()];
    };
    let body = &pattern[open + 1..close];
    let choices: Vec<String> = if !commas.is_empty() {
        let starts = std::iter::once(open).chain(commas.iter().copied());
        let ends = commas.iter().copied().chain([close]);
        starts
            .zip(ends)
            .map(|(start, end)| pattern[start + 1..end].to_owned())
            .collect()
    } else if let Some((first, last)) = body
        .split_once("..")
        .and_then(|(first, last)| Some((first.parse::<i64>().ok()?, last.parse::<i64>().ok()?)))
    {
        (first.min(last)..=first.max(last))
            .take(MAX_PATTERNS)
            .map(|number| number.to_string())
            .collect()
    } else {
        return expand(pattern, open + 1);
    };
    choices
        .iter()
        .flat_map(|choice| {
            let rest = format!("{}{choice}{}", &pattern[..open], &pattern[close + 1..]);
            expand(&rest, open)
        })
        .take(MAX_PATTERNS)
        .collect()
}

fn glob(pattern: &[char], path: &[char]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return path.is_empty();
    };
    match first {
        '*' if rest.first() == Some(&'*') => {
            let rest = &rest[1..];
            // `**/` は、ディレクトリがないところにも一致する。
            (rest.first() == Some(&'/') && glob(&rest[1..], path))
                || (0..=path.len()).any(|skip| glob(rest, &path[skip..]))
        }
        '*' => {
            let end = path.iter().position(|ch| *ch == '/').unwrap_or(path.len());
            (0..=end).any(|skip| glob(rest, &path[skip..]))
        }
        '?' => path.first().is_some_and(|ch| *ch != '/') && glob(rest, &path[1..]),
        '[' if rest.contains(&']') => {
            let end = rest.iter().position(|ch| *ch == ']').unwrap_or_default();
            let (negated, set) = match rest[..end].split_first() {
                Some(('!', set)) => (true, set),
                _ => (false, &rest[..end]),
            };
            path.first().is_some_and(|ch| {
                *ch != '/' && in_set(set, *ch) != negated && glob(&rest[end + 1..], &path[1..])
            })
        }
        '\\' if !rest.is_empty() => path.first() == rest.first() && glob(&rest[1..], &path[1..]),
        _ => path.first() == Some(first) && glob(rest, &path[1..]),
    }
}

/// `a-z` のような範囲も書ける、文字の集まり。
fn in_set(set: &[char], ch: char) -> bool {
    let mut at = 0;
    while at < set.len() {
        if at + 2 < set.len() && set[at + 1] == '-' {
            if (set[at]..=set[at + 2]).contains(&ch) {
                return true;
            }
            at += 3;
        } else {
            if set[at] == ch {
                return true;
            }
            at += 1;
        }
    }
    false
}

/// 構文を読まずにできる整形。行末の空白と最後の改行を揃え、字下げの書き方が決まっていれば直す。
pub fn tidy(text: &str, style: &Style, language: &str) -> String {
    // Markdown の行末の空白は改行を表し、差分では中身の一部になる。
    let trim = style
        .trim_trailing_whitespace
        .unwrap_or(!matches!(language, "markdown" | "diff"));
    // Makefile の字下げは、タブでなければ動かない。
    let hard_tabs = style.hard_tabs.filter(|_| language != "make");
    let width = style.width(crate::languages::indent_width(language));
    let tab_width = style.tab_width.unwrap_or(width);
    let mut new = String::with_capacity(text.len() + 1);
    for line in text.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);
        let ending = &line[content.len()..];
        let content = if trim { content.trim_end() } else { content };
        let body = content.trim_start_matches([' ', '\t']);
        let indent = &content[..content.len() - body.len()];
        match hard_tabs {
            None => new.push_str(indent),
            Some(hard_tabs) => {
                let columns = indent.chars().fold(0, |columns, ch| match ch {
                    '\t' => (columns / tab_width + 1) * tab_width,
                    _ => columns + 1,
                });
                let tabs = if hard_tabs { columns / tab_width } else { 0 };
                new.push_str(&"\t".repeat(tabs));
                new.push_str(&" ".repeat(columns - tabs * tab_width));
            }
        }
        new.push_str(body);
        new.push_str(ending);
    }
    if style.insert_final_newline.unwrap_or(true) && !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new
}

/// `text` のうち、`parts`（前から順に並び、同じ行にかからない）のかかる行だけを [`tidy`] で整える。
pub fn tidy_parts(text: &str, parts: &[Range<usize>], style: &Style, language: &str) -> String {
    let mut new = text.to_owned();
    // 後ろから置き換えれば、残りの位置はずれない。
    for part in parts.iter().rev() {
        let lines = whole_lines(text, part);
        let tidied = tidy(&text[lines.clone()], style, language);
        new.replace_range(lines, &tidied);
    }
    new
}

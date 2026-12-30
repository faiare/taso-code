//! 1 つのファイルのシンボル（関数・クラスなど）の、入れ子の並び。
//!
//! 言語サーバーの答えと、組み込みの字句の読み取りの、どちらからも同じ形にする。位置はすべて、
//! 調べた本文の先頭からのバイト。入れ子は、親を子より先に並べ、深さ（`depth`）で表す。

use std::cmp::Reverse;
use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::SharedString;
use gpui_kit::component::input::{Rope, RopeExt as _};
use lsp_types::SymbolKind;

use crate::quick_search::matcher;

#[derive(Clone, Debug, PartialEq)]
pub struct FileSymbol {
    pub name: SharedString,
    /// 引数や型など。なければ空。
    pub detail: SharedString,
    pub kind: SymbolKind,
    /// 本体を含む範囲。
    pub range: Range<usize>,
    /// 移動する先（名前の始まり）。
    pub target: usize,
    pub depth: usize,
}

/// 調べた本文と、そのシンボル。
pub struct FileSymbols {
    pub text: Rope,
    pub symbols: Vec<FileSymbol>,
}

/// 一覧の 1 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// シンボルの番号。
    pub symbol: usize,
    /// 絞り込みに合うか。合わないものは、合うものの親として出している。
    pub matches: bool,
}

/// 1 行に収まるよう、改行や続く空白をまとめる。
pub fn one_line(text: &str) -> SharedString {
    text.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

/// 範囲の含み方から、入れ子を決め直す。範囲の同じものは、並べる。
pub fn nest(mut symbols: Vec<FileSymbol>) -> Vec<FileSymbol> {
    symbols.sort_by_key(|symbol| (symbol.range.start, Reverse(symbol.range.end)));
    let mut parents: Vec<Range<usize>> = Vec::new();
    for symbol in &mut symbols {
        let range = &symbol.range;
        while parents.last().is_some_and(|parent| {
            parent == range || range.start >= parent.end || range.end > parent.end
        }) {
            parents.pop();
        }
        symbol.depth = parents.len();
        parents.push(range.clone());
    }
    symbols
}

/// 複数のサーバーの答えを 1 つにまとめる。前のサーバーと同じものは、後のものを除く。
pub fn merge(answers: Vec<Vec<FileSymbol>>) -> Vec<FileSymbol> {
    let mut answers = answers.into_iter().filter(|symbols| !symbols.is_empty());
    let Some(mut merged) = answers.next() else {
        return Vec::new();
    };
    let mut is_mixed = false;
    for more in answers {
        let known: HashSet<_> = merged
            .iter()
            .map(|symbol| (symbol.name.clone(), symbol.target))
            .collect();
        let before = merged.len();
        merged.extend(
            more.into_iter()
                .filter(|symbol| !known.contains(&(symbol.name.clone(), symbol.target))),
        );
        is_mixed |= merged.len() > before;
    }
    // 1 つのサーバーの答えだけなら、その入れ子のままにする。
    if is_mixed { nest(merged) } else { merged }
}

impl FileSymbols {
    /// `cursor` のある所のシンボルの番号。シンボルの外なら、直前のもの。
    pub fn at(&self, cursor: usize) -> Option<usize> {
        let cursor = cursor.min(self.text.len());
        let row = self.text.offset_to_point(cursor).row;
        let line = self.text.line_start_offset(row);
        let line_end = line + self.text.slice_line(row).len();
        let starts_on_line = |symbol: &FileSymbol| (line..=line_end).contains(&symbol.range.start);
        // 字下げや修飾子の上にあるなら、その行で始まるもの。
        let is_before = |symbol: &FileSymbol| symbol.range.start <= cursor;
        if !self
            .symbols
            .iter()
            .any(|symbol| starts_on_line(symbol) && is_before(symbol))
            && let Some(next) = self.symbols.iter().position(starts_on_line)
        {
            return Some(next);
        }
        // 親は子より先に並ぶので、最後に含むものがいちばん内側。
        self.symbols
            .iter()
            .rposition(|symbol| (symbol.range.start..=symbol.range.end).contains(&cursor))
            .or_else(|| self.symbols.iter().rposition(is_before))
            .or_else(|| (!self.symbols.is_empty()).then_some(0))
    }

    /// `query` に合うシンボルと、その親。もっともよく合う行の番号も返す。`query` が空なら、すべて。
    pub fn filter(&self, query: &str) -> (Vec<Row>, Option<usize>) {
        if query.is_empty() {
            let rows = (0..self.symbols.len())
                .map(|symbol| Row {
                    symbol,
                    matches: true,
                })
                .collect();
            return (rows, None);
        }
        let ranked = matcher::rank(
            query,
            self.symbols.iter().map(|symbol| symbol.name.as_ref()),
        );
        let found: HashSet<usize> = ranked.iter().copied().collect();
        let mut rows = Vec::new();
        // 後ろから見て、深さがこれより浅い最初のものが、出したものの親。
        let mut child = 0;
        for (ix, symbol) in self.symbols.iter().enumerate().rev() {
            let matches = found.contains(&ix);
            if matches || symbol.depth < child {
                child = symbol.depth;
                rows.push(Row {
                    symbol: ix,
                    matches,
                });
            }
        }
        rows.reverse();
        let best = ranked
            .first()
            .and_then(|best| rows.iter().position(|row| row.symbol == *best));
        (rows, best)
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;

    use gpui_kit::component::input::Rope;
    use lsp_types::SymbolKind;

    use super::{FileSymbol, FileSymbols, merge, nest, one_line};

    fn symbol(name: &str, range: Range<usize>, depth: usize) -> FileSymbol {
        FileSymbol {
            name: name.to_owned().into(),
            detail: "".into(),
            kind: SymbolKind::FUNCTION,
            target: range.start,
            range,
            depth,
        }
    }

    /// `(名前, 深さ)` の並び。
    fn depths(symbols: &[FileSymbol]) -> Vec<(&str, usize)> {
        symbols
            .iter()
            .map(|symbol| (symbol.name.as_ref(), symbol.depth))
            .collect()
    }

    #[test]
    fn nesting_follows_the_ranges() {
        let symbols = nest(vec![
            symbol("b", 30..40, 0),
            symbol("inner", 12..18, 0),
            symbol("a", 10..20, 0),
            symbol("Outer", 0..50, 0),
            symbol("after", 60..70, 0),
        ]);
        assert_eq!(
            depths(&symbols),
            [("Outer", 0), ("a", 1), ("inner", 2), ("b", 1), ("after", 0)]
        );
    }

    #[test]
    fn equal_and_overlapping_ranges_are_siblings() {
        let symbols = nest(vec![
            symbol("x", 0..10, 0),
            symbol("y", 0..10, 0),
            symbol("z", 5..15, 0),
        ]);
        assert_eq!(depths(&symbols), [("x", 0), ("y", 0), ("z", 0)]);
    }

    #[test]
    fn answers_are_merged_without_the_same_symbols() {
        let first = vec![symbol("A", 0..50, 0), symbol("a", 10..20, 1)];
        // 1 つのサーバーだけが答えたなら、範囲と食い違う入れ子も変えない。
        let own = vec![symbol("A", 0..5, 0), symbol("a", 10..20, 1)];
        assert_eq!(merge(vec![Vec::new(), own.clone()]), own);
        assert_eq!(merge(vec![own.clone(), own.clone()]), own);
        let second = vec![symbol("a", 10..20, 0), symbol("b", 30..40, 0)];
        assert_eq!(
            depths(&merge(vec![first, second])),
            [("A", 0), ("a", 1), ("b", 1)]
        );
        assert_eq!(merge(Vec::new()), []);
    }

    const SOURCE: &str = "\
use x;
class A {
    pub fn one() {
        1
    }

    fn two() {}
}

fn last() {}
";

    fn source() -> FileSymbols {
        let at = |from: &str, to: &str| {
            let start = SOURCE.find(from).unwrap();
            start..start + SOURCE[start..].find(to).unwrap() + to.len()
        };
        FileSymbols {
            text: Rope::from(SOURCE),
            symbols: vec![
                symbol("A", at("class A", "\n}"), 0),
                // 修飾子を含まない範囲を答えるサーバーもある。
                symbol("one", at("one()", "    }"), 1),
                symbol("two", at("fn two", "{}"), 1),
                symbol("last", at("fn last", "{}"), 0),
            ],
        }
    }

    #[track_caller]
    fn assert_at(marked: &str, name: &str) {
        let symbols = source();
        let found = symbols.at(SOURCE.find(marked).unwrap()).unwrap();
        assert_eq!(symbols.symbols[found].name, name, "{marked}");
    }

    #[test]
    fn the_innermost_symbol_around_the_cursor_is_found() {
        assert_at("        1", "one");
        assert_at("1\n", "one");
        assert_at("class A", "A");
        // 字下げと修飾子の上は、その行の宣言。
        assert_at("    pub fn one", "one");
        assert_at("fn one", "one");
        assert_at("    fn two", "two");
        // メンバーの間は、囲むもの。
        assert_at("\n    fn two", "A");
        // 外は、直前のもの。前になければ、最初のもの。
        assert_at("\nfn last", "two");
        assert_at("use x", "A");
        let symbols = source();
        assert_eq!(symbols.at(usize::MAX), Some(3));
        let none = FileSymbols {
            text: Rope::from(""),
            symbols: Vec::new(),
        };
        assert_eq!(none.at(0), None);
    }

    /// `query` で出る行（合わないものは括弧に入れる）と、選ぶ行の名前。
    fn filtered(symbols: &FileSymbols, query: &str) -> (Vec<String>, Option<String>) {
        let (rows, best) = symbols.filter(query);
        let name = |ix: usize| symbols.symbols[rows[ix].symbol].name.to_string();
        let shown = (0..rows.len())
            .map(|ix| {
                if rows[ix].matches {
                    name(ix)
                } else {
                    format!("({})", name(ix))
                }
            })
            .collect();
        (shown, best.map(name))
    }

    #[test]
    fn filtering_keeps_the_parents_of_what_matches() {
        let symbols = FileSymbols {
            text: Rope::from(""),
            symbols: vec![
                symbol("Outer", 0..0, 0),
                symbol("Inner", 0..0, 1),
                symbol("rename_file", 0..0, 2),
                symbol("other", 0..0, 1),
                symbol("Empty", 0..0, 0),
                symbol("nothing", 0..0, 1),
                symbol("Last", 0..0, 0),
                symbol("file", 0..0, 1),
            ],
        };
        let (shown, best) = filtered(&symbols, "File");
        assert_eq!(
            shown,
            ["(Outer)", "(Inner)", "rename_file", "(Last)", "file"]
        );
        assert_eq!(best.as_deref(), Some("file"));
        // 親も合えば、選べる。
        let (shown, _) = filtered(&symbols, "ner");
        assert_eq!(shown, ["(Outer)", "Inner"]);
        assert_eq!(filtered(&symbols, "zzz"), (Vec::new(), None));
        assert_eq!(filtered(&symbols, "").0.len(), 8);
    }

    #[test]
    fn names_are_shown_in_one_line() {
        assert_eq!(one_line("impl  Foo\n    for Bar "), "impl Foo for Bar");
    }
}

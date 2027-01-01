//! 見つけた行のうち、コメントの中のものだけを残す。
//!
//! 構文木は作らず、字句だけで見分ける（`editing/scanner.rs`）。書きかけや読み違いで取りこぼさないよう、
//! 行がコメントの印で始まるものは、いつも残す。

use std::ops::Range;

use crate::document;
use crate::editing::scanner::{Family, Scanner, State};
use crate::git::{GrepFile, GrepLine};
use crate::languages::comments::{CommentSyntax, comment_syntax, region_at};

use super::KEYWORDS;

/// `<!-- -->`。Blade と PHP でも、HTML の部分に書ける。
const MARKUP: (&str, &str) = ("<!--", "-->");

/// `file` に、`language` のコメントの中の行だけを残す。コメントの書き方が決まっていない種類と、
/// 文書であるマークダウン、テキストとして読めないファイルは、すべて残す。
///
/// ファイルを読むので、バックグラウンドで呼ぶ。
pub fn keep_comments(file: &mut GrepFile, language: &'static str) {
    if language == "markdown" || comment_syntax(language) == CommentSyntax::default() {
        return;
    }
    if let Ok(text) = document::load(&file.path) {
        keep_in(&mut file.lines, language, &text);
    }
}

fn keep_in(lines: &mut Vec<GrepLine>, language: &'static str, text: &str) {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(ix, _)| ix + 1))
        .collect();
    let mut comments = Comments {
        text,
        language,
        region: None,
    };
    lines.retain_mut(|line| {
        let Some(start) = usize::try_from(line.line)
            .ok()
            .and_then(|row| starts.get(row).copied())
        else {
            // 探した後に、短くなった。
            return true;
        };
        let Some(source) = &line.source else {
            // 長すぎて切った行は、最初の一致だけを見る。
            return comments.contain(start, start + line.column as usize);
        };
        let kept: Vec<usize> = (0..source.matches.len())
            .filter(|ix| comments.contain(start, start + source.matches[*ix].start))
            .collect();
        let Some(first) = kept.first() else {
            return false;
        };
        line.column = u32::try_from(source.matches[*first].start).unwrap_or(line.column);
        line.matches = kept
            .iter()
            .filter_map(|ix| line.matches.get(*ix).cloned())
            .collect();
        true
    });
}

struct Comments<'a> {
    text: &'a str,
    language: &'static str,
    /// 最後に調べた、同じ言語の続く範囲と、その中のコメント。
    region: Option<(Range<usize>, Vec<Range<usize>>)>,
}

impl Comments<'_> {
    /// `line_start` で始まる行の `offset` の語が、コメントの中か。探した後に変わって、そこに語が
    /// なければ、分からないので `true`。
    fn contain(&mut self, line_start: usize, offset: usize) -> bool {
        let is_keyword = self
            .text
            .get(offset..)
            .is_some_and(|rest| KEYWORDS.iter().any(|word| rest.starts_with(word)));
        if !is_keyword {
            return true;
        }
        let (language, range) = region_at(self.language, self.text, offset);
        if starts_as_comment(language, &self.text[line_start..offset]) {
            return true;
        }
        if self.region.as_ref().is_none_or(|(old, _)| *old != range) {
            let found = comments_in(language, self.text, range.clone());
            self.region = Some((range, found));
        }
        let found = self.region.as_ref().map_or(&[][..], |(_, found)| found);
        found.iter().any(|comment| comment.contains(&offset))
    }
}

/// 行の先頭からの `before` が、コメントの印で始まるか。
fn starts_as_comment(language: &str, before: &str) -> bool {
    let before = before.trim_start();
    let CommentSyntax { line, block } = comment_syntax(language);
    line.is_some_and(|mark| before.starts_with(mark))
        || block.is_some_and(|(open, _)| before.starts_with(open))
        // 範囲のコメントの、途中の行。
        || block.is_some_and(|(open, _)| open == "/*") && before.starts_with("* ")
        || matches!(language, "php" | "blade") && before.starts_with(MARKUP.0)
        || matches!(language, "erb" | "ejs") && before.starts_with("<%#")
}

/// `text` の `range` の、`language` のコメントの範囲。始まりの順。
fn comments_in(language: &str, text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    match language {
        "html" | "vue" | "astro" | "svelte" | "xml" => blocks_in(text, range, MARKUP),
        "blade" => {
            let blade = comment_syntax(language).block.unwrap_or(MARKUP);
            let mut found = blocks_in(text, range.clone(), blade);
            found.extend(blocks_in(text, range, MARKUP));
            found
        }
        "erb" | "ejs" => {
            let mut found = blocks_in(text, range.clone(), ("<%#", "%>"));
            found.extend(blocks_in(text, range, MARKUP));
            found
        }
        "php" => php_comments_in(text, range),
        _ => code_comments_in(language, text, range),
    }
}

/// `open` から `close` までの範囲。閉じていなければ、`range` の終わりまで。
fn blocks_in(text: &str, range: Range<usize>, (open, close): (&str, &str)) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = range.start;
    while let Some(ix) = text[at..range.end].find(open) {
        let start = at + ix;
        at = end_of(text, start + open.len()..range.end, close);
        found.push(start..at);
    }
    found
}

/// `range` の中の、`close` の終わり。なければ `range` の終わり。
fn end_of(text: &str, range: Range<usize>, close: &str) -> usize {
    text[range.clone()]
        .find(close)
        .map_or(range.end, |ix| range.start + ix + close.len())
}

/// `<?` から `?>` までをコードとして、ほかを HTML として読む。
fn php_comments_in(text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut at = range.start;
    while at < range.end {
        let code = text[at..range.end]
            .find("<?")
            .map_or(range.end, |ix| at + ix);
        found.extend(blocks_in(text, at..code, MARKUP));
        let (comments, end) = scan(
            Scanner::new(Family::Php),
            None,
            Some("?>"),
            text,
            code..range.end,
        );
        found.extend(comments);
        at = end;
    }
    found
}

fn code_comments_in(language: &str, text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let syntax = comment_syntax(language);
    let (scanner, block) = match Family::of(language) {
        Some(family) => (Scanner::new(family), None),
        None => (Scanner::plain(syntax.line), syntax.block),
    };
    scan(scanner, block, None, text, range).0
}

/// `range` を `scanner` で読み、コメントの範囲と、読み終えた位置を返す。`block` は `scanner` の
/// 知らない範囲のコメント。文字列と範囲のコメントの外の `until` で、読むのをやめる。
fn scan(
    mut scanner: Scanner,
    block: Option<(&str, &str)>,
    until: Option<&str>,
    text: &str,
    range: Range<usize>,
) -> (Vec<Range<usize>>, usize) {
    let is_comment =
        |state: State| matches!(state, State::LineComment { .. } | State::BlockComment);
    let mut found = Vec::new();
    let (mut at, mut start) = (range.start, range.start);
    while let Some(ch) = text[at..range.end].chars().next() {
        let rest = &text[at..range.end];
        let before = scanner.state;
        if before == State::Code
            && let Some((open, close)) = block
            && rest.starts_with(open)
        {
            let end = end_of(text, at + open.len()..range.end, close);
            found.push(at..end);
            at = end;
            continue;
        }
        if let Some(until) = until
            && matches!(before, State::Code | State::LineComment { .. })
            && rest.starts_with(until)
        {
            if is_comment(before) {
                found.push(start..at);
            }
            return (found, at + until.len());
        }
        let next = (at + scanner.step(text, at, ch)).min(range.end);
        match (is_comment(before), is_comment(scanner.state)) {
            (false, true) => start = at,
            (true, false) => found.push(start..next),
            _ => {}
        }
        at = next;
    }
    if is_comment(scanner.state) {
        found.push(start..range.end);
    }
    (found, range.end)
}

#[cfg(test)]
mod tests {
    use super::super::KEYWORDS;
    use super::keep_in;
    use crate::git::{GrepLine, GrepSource};

    /// `text` のうち残した行（1 から数える）と、移動する列。
    fn kept(language: &'static str, text: &str) -> Vec<(u32, u32)> {
        let mut lines: Vec<GrepLine> = Vec::new();
        for (row, line) in text.split('\n').enumerate() {
            let mut matches: Vec<_> = KEYWORDS
                .iter()
                .flat_map(|word| line.match_indices(word))
                .map(|(ix, word)| ix..ix + word.len())
                .collect();
            matches.sort_by_key(|range| range.start);
            let Some(first) = matches.first() else {
                continue;
            };
            lines.push(GrepLine {
                line: u32::try_from(row).unwrap(),
                column: u32::try_from(first.start).unwrap(),
                text: line.to_owned(),
                matches: matches.clone(),
                source: Some(GrepSource {
                    text: line.to_owned(),
                    matches,
                }),
            });
        }
        keep_in(&mut lines, language, text);
        lines
            .iter()
            .map(|line| (line.line + 1, line.column))
            .collect()
    }

    #[test]
    fn only_comments_are_kept_in_code() {
        let rust = "// TODO: a\nlet TODO = 1; // FIXME b\nlet s = \"TODO\";\n/* x\nTODO c */\nTODO!();\n\
                    let url = \"http://TODO\";\nlet r = r#\"\n x TODO\n\"#; // XXX";
        assert_eq!(kept("rust", rust), [(1, 3), (2, 17), (5, 0), (10, 7)]);
        // 同じ行の、コメントの外のものには移動しない。
        assert_eq!(kept("rust", "TODO(); // TODO"), [(1, 11)]);
        assert_eq!(
            kept(
                "python",
                "# TODO\nx = 'TODO'  # HACK\nTODO = 1\nu = 'a#TODO'"
            ),
            [(1, 2), (2, 14)]
        );
        assert_eq!(
            kept("sql", "-- TODO\nselect 'TODO';\n/*\n FIXME */ select TODO"),
            [(1, 3), (4, 1)]
        );
        assert_eq!(kept("json", "{\"TODO\": 1} // TODO"), [(1, 15)]);
    }

    #[test]
    fn embedded_languages_use_their_own_comments() {
        let vue = "<!-- TODO a -->\n<p>TODO b</p>\n<script>\nlet a = 'TODO'; // TODO c\n</script>\n\
                   <style>\np {} /* FIXME d */\n</style>";
        assert_eq!(kept("vue", vue), [(1, 5), (4, 19), (7, 8)]);
        let blade = "{{-- TODO --}}\n<b>x</b> <!-- TODO -->\n<i>TODO</i>";
        assert_eq!(kept("blade", blade), [(1, 5), (2, 14)]);
        // HTML の部分の `'` を、文字列の始まりと取り違えない。
        let php = "<p>don't TODO</p>\n<?php\n$a = 1; # TODO ?><b>TODO</b>\n<i/> <!-- TODO -->\n\
                   <?php $x = 'FIXME'; // FIXME";
        assert_eq!(kept("php", php), [(3, 10), (4, 10), (5, 23)]);
    }

    #[test]
    fn astro_keeps_comments_of_the_frontmatter_the_markup_and_the_style() {
        let astro = "---\nconst a = 'TODO'; // TODO a\nconst b = `TODO`; /* FIXME b */\n---\n\
                     <!-- TODO c -->\n<p>TODO d</p>\n<p title=\"TODO\">x</p> <!-- HACK -->\n\
                     <script>\nlet e = 'TODO'; // TODO e\n</script>\n\
                     <style>\np { content: 'TODO'; } /* FIXME f */\n</style>";
        assert_eq!(
            kept("astro", astro),
            [(2, 21), (3, 21), (5, 5), (7, 27), (9, 19), (12, 26)]
        );
        // 本文の `//` は、コメントではない。
        assert_eq!(kept("astro", "<p>http://TODO</p>"), []);
    }

    #[test]
    fn svelte_keeps_comments_of_the_script_the_markup_and_the_style() {
        let svelte = "<script lang=\"ts\">\nlet a = 'TODO'; // TODO a\n/* FIXME b */\n</script>\n\
                      <!-- TODO c -->\n<p>TODO d</p>\n<p title=\"TODO\">{x}</p> <!-- HACK -->\n\
                      <style>\np { content: 'TODO'; } /* FIXME e */\n</style>";
        assert_eq!(
            kept("svelte", svelte),
            [(2, 19), (3, 3), (5, 5), (7, 29), (9, 26)]
        );
        // 本文の `//` は、コメントではない。
        assert_eq!(kept("svelte", "<p>http://TODO</p>"), []);
    }

    #[test]
    fn lua_proto_and_cmake_keep_their_own_comments() {
        let lua = "-- TODO a\nlocal s = 'TODO'\n--[[\nFIXME b\n]]\nlocal TODO = 1 -- HACK";
        assert_eq!(kept("lua", lua), [(1, 3), (4, 0), (6, 18)]);
        let proto = "// TODO a\nstring s = 1 [default = \"TODO\"];\n/*\nFIXME b */";
        assert_eq!(kept("proto", proto), [(1, 3), (4, 0)]);
        let cmake = "# TODO a\nmessage(\"TODO\")\n#[[\nFIXME b\n]]\nset(TODO 1) # HACK";
        assert_eq!(kept("cmake", cmake), [(1, 2), (4, 0), (6, 14)]);
    }

    #[test]
    fn templates_keep_only_the_template_and_markup_comments() {
        let text = "<%# TODO a %>\n<p>TODO b</p>\n<!-- TODO c -->\n<% x = 'TODO' %>\n\
                    <%#\n  FIXME d\n%>\n<b>x</b> <%# HACK %>";
        for language in ["erb", "ejs"] {
            assert_eq!(
                kept(language, text),
                [(1, 4), (3, 5), (6, 2), (8, 13)],
                "{language}"
            );
        }
    }

    #[test]
    fn a_misread_string_does_not_hide_lines_that_look_like_comments() {
        // 正規表現の `` ` `` は、テンプレートの始まりに見える。
        let script = "const a = /`/;\n// TODO a\n/**\n * FIXME b\n */";
        assert_eq!(kept("typescript", script), [(2, 3), (4, 3)]);
    }

    #[test]
    fn unknown_places_are_kept() {
        let mut lines = vec![GrepLine {
            line: 9,
            column: 0,
            text: "TODO".into(),
            matches: Vec::new(),
            source: None,
        }];
        keep_in(&mut lines, "rust", "短くなった");
        assert_eq!(lines.len(), 1);
    }
}

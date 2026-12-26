//! 選択範囲の拡張と縮小。
//!
//! 語 → 呼び出しや引数 → 文字列や括弧の中身 → 括弧ごと → 行・文 → 外側のブロック → 全体と広げる。
//! 広げる先の候補を字句から集め、選択を含んで括弧や文字列を途中で切らない、いちばん小さいものを
//! 選ぶ（どの段階も、前より必ず広い）。

use std::ops::Range;

use super::scanner::{Family, Scanner, State, closer};
use super::{covered_lines, indent_of, line_end, line_start, merge};
use crate::languages::comments::{comment_syntax, region_at};

/// 選択範囲と、カーソルが先頭にあるか。エディタの部品の `selections` と同じ形。
pub type Selections = Vec<(Range<usize>, bool)>;

/// 広げる前の選択の履歴。
#[derive(Debug, Default)]
pub struct Expansions {
    past: Vec<Selections>,
    /// 最後に広げたか戻した後の選択。
    current: Selections,
}

impl Expansions {
    /// `before` を `after` に広げた。
    pub fn expanded(&mut self, before: Selections, after: Selections) {
        self.past.push(before);
        self.current = after;
    }

    /// 1 段前の選択に戻す。
    pub fn shrink(&mut self) -> Option<Selections> {
        let selections = self.past.pop()?;
        self.current.clone_from(&selections);
        Some(selections)
    }

    pub fn is_empty(&self) -> bool {
        self.past.is_empty()
    }

    /// 選択が、広げるか戻すかしたときのままでなければ、履歴を捨てる。
    pub fn selections_changed(&mut self, now: &Selections) {
        if self.current != *now {
            self.clear();
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// すべての選択を 1 段ずつ広げ、重なるものをまとめる。先頭の選択を含むものを先頭にして返す。
/// どれも広げられなければ `None`。`language` はファイルの言語。
pub fn expand(
    text: &str,
    selections: &[Range<usize>],
    language: &'static str,
) -> Option<Vec<Range<usize>>> {
    let mut outlines: Vec<Outline> = Vec::new();
    let expanded: Vec<Range<usize>> = selections
        .iter()
        .map(|selection| {
            let whole = (language, 0..text.len());
            // 埋め込まれた言語（`<script>` など）の中を先に調べ、その全体の次に外へ出る。
            for (language, range) in [region_at(language, text, selection.start), whole] {
                let known = outlines
                    .iter()
                    .position(|outline| outline.language == language && outline.range == range);
                let ix = known.unwrap_or_else(|| {
                    outlines.push(Outline::read(text, language, range));
                    outlines.len() - 1
                });
                if let Some(wider) = outlines[ix].expand(selection) {
                    return wider;
                }
            }
            selection.clone()
        })
        .collect();
    if expanded == selections {
        return None;
    }
    // 部品は、触れるだけの選択もまとめる。
    let mut blocks = merge(expanded.into_iter().enumerate(), |last, next| {
        next.range.start <= last.range.end
    });
    if let Some(active) = blocks.iter().position(|block| block.members.contains(&0)) {
        blocks.swap(0, active);
    }
    Some(blocks.into_iter().map(|block| block.range).collect())
}

/// 対応する括弧の範囲（括弧を含む）。始まりの順。
pub(super) fn bracket_pairs(text: &str, language: &'static str) -> Vec<Range<usize>> {
    Outline::read(text, language, 0..text.len()).pairs
}

/// `offset` の位置の言語が続く範囲と、その中の文字列とコメント（引用符や印を含む）。前から順。
pub fn literals(
    text: &str,
    language: &'static str,
    offset: usize,
) -> (Range<usize>, Vec<Range<usize>>) {
    let (language, range) = region_at(language, text, offset);
    let outline = Outline::read(text, language, range.clone());
    let literals = outline.tokens.into_iter().map(|token| token.outer);
    (range, literals.collect())
}

fn is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// 文字列かコメント。
struct Token {
    outer: Range<usize>,
    /// 引用符やコメントの印を除いた中身。
    inner: Range<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BreakKind {
    /// 文の終わりの `;`。
    Semicolon,
    /// 文の終わりになる `}`。
    Block,
    Comma,
}

/// 文や引数の区切り。
struct Break {
    kind: BreakKind,
    /// 前の文や引数の終わり。
    end: usize,
    /// 次の文や引数の始まり。
    next: usize,
    /// 区切りを囲む、いちばん内側の括弧の始まり。
    parent: Option<usize>,
}

/// `range` の字句を読んだもの。閉じていない括弧や文字列は含めない。
struct Outline<'a> {
    text: &'a str,
    language: &'static str,
    family: Option<Family>,
    range: Range<usize>,
    /// 対応する括弧の範囲（括弧を含む）。始まりの順。
    pairs: Vec<Range<usize>>,
    tokens: Vec<Token>,
    breaks: Vec<Break>,
}

impl<'a> Outline<'a> {
    fn read(text: &'a str, language: &'static str, range: Range<usize>) -> Self {
        let family = Family::of(language);
        let mut scanner = family.map_or_else(
            || Scanner::plain(comment_syntax(language).line),
            Scanner::new,
        );
        let mut outline = Self {
            text,
            language,
            family,
            range: range.clone(),
            pairs: Vec::new(),
            tokens: Vec::new(),
            breaks: Vec::new(),
        };
        // 読んでいる文字列やコメントの、印の始まりと、中身の始まり。
        let (mut start, mut inner) = (range.start, range.start);
        let mut at = range.start;
        while let Some(ch) = text[at..range.end].chars().next() {
            let before = scanner.state;
            // 対応する括弧は、読むと `open` から消える。
            let opener = if before == State::Code && matches!(ch, ')' | ']' | '}') {
                let open = scanner.open.iter().rev();
                open.copied().find(|(_, open)| closer(*open) == ch)
            } else {
                None
            };
            let next = (at + scanner.step(text, at, ch)).min(range.end);
            match (before, scanner.state) {
                (State::Code, State::Code) => {
                    outline.read_code(at, next, ch, opener.map(|(open, _)| open));
                }
                (State::Code, _) => (start, inner) = (at, next),
                (State::LineComment { .. }, State::Code) => outline.push_line_comment(start, at),
                (State::BlockComment, State::Code) => outline.push_token(start..next, inner..at),
                (State::String { quote, .. }, State::Code) if ch == quote => {
                    outline.push_token(start..next, inner..at);
                }
                (State::TextBlock { .. }, State::Code) => {
                    outline.push_token(start..next, inner..at);
                }
                _ => {}
            }
            at = next;
        }
        if let State::LineComment { .. } = scanner.state {
            outline.push_line_comment(start, range.end);
        }
        outline.pairs.sort_by_key(|pair| pair.start);
        outline.find_parents();
        outline
    }

    fn read_code(&mut self, at: usize, next: usize, ch: char, opener: Option<usize>) {
        if let Some(open) = opener {
            self.pairs.push(open..next);
        }
        let (kind, end) = match ch {
            ';' => (BreakKind::Semicolon, next),
            ',' => (BreakKind::Comma, at),
            '}' if opener.is_some() && self.ends_statement(next) => (BreakKind::Block, next),
            _ => return,
        };
        self.breaks.push(Break {
            kind,
            end,
            next,
            parent: None,
        });
    }

    /// `}` の後の `at` で文が終わるか。同じ行に続きがあるか、次の行が続きなら終わらない。
    fn ends_statement(&self, at: usize) -> bool {
        let rest = &self.text[at..self.range.end];
        let line = rest.trim_start_matches([' ', '\t', '\r']);
        let starts_with_any = |text: &str, starts: &[&str]| {
            let mut starts = starts.iter();
            starts.any(|start| text.starts_with(start))
        };
        // CSS では、`.` はクラスの印。
        let continues = self.family != Some(Family::Css)
            && starts_with_any(
                line.trim_start(),
                &[".", "?", "->", "else", "catch", "finally"],
            );
        (line.is_empty() || starts_with_any(line, &["\n", "//", "/*"])) && !continues
    }

    fn push_token(&mut self, outer: Range<usize>, inner: Range<usize>) {
        self.tokens.push(Token { outer, inner });
    }

    fn push_line_comment(&mut self, start: usize, end: usize) {
        let body = self.text[start..end].trim_start_matches(['/', '#', '!', ';']);
        // 文の後ろに付いたコメントは、次の文でなく前の文のもの。
        if let Some(last) = self.breaks.last_mut()
            && last.next <= start
            && self.text[last.next..start]
                .chars()
                .all(|ch| matches!(ch, ' ' | '\t'))
        {
            last.next = end;
        }
        self.push_token(start..end, end - body.len()..end);
    }

    /// 区切りを囲む括弧を決める。区切りは前から順に並んでいる。
    fn find_parents(&mut self) {
        let mut pairs = self.pairs.iter().peekable();
        let mut open: Vec<&Range<usize>> = Vec::new();
        for item in &mut self.breaks {
            // `}` は、閉じた括弧の外の区切り。
            let at = if item.kind == BreakKind::Comma {
                item.end
            } else {
                item.end - 1
            };
            while let Some(pair) = pairs.next_if(|pair| pair.start < at) {
                while open.pop_if(|last| last.end <= pair.start).is_some() {}
                open.push(pair);
            }
            let end = at + usize::from(item.kind == BreakKind::Block);
            while open.pop_if(|last| last.end <= end).is_some() {}
            item.parent = open.last().map(|pair| pair.start);
        }
    }

    /// `selection` を含む、次に広い範囲。`range` の全体まで広げたら `None`。
    fn expand(&self, selection: &Range<usize>) -> Option<Range<usize>> {
        if !contains(&self.range, selection) {
            return None;
        }
        let mut candidates = self.candidates(selection);
        candidates.retain(|range| {
            contains(range, selection) && range != selection && contains(&self.range, range)
        });
        candidates.sort_by_key(Range::len);
        candidates
            .into_iter()
            .find(|range| self.cut_by(range).next().is_none())
    }

    /// 広げる先の候補。`selection` を含まないものや、括弧を途中で切るものも混じる。
    fn candidates(&self, selection: &Range<usize>) -> Vec<Range<usize>> {
        let mut candidates = Vec::new();
        candidates.extend(self.word(selection));
        let lines = self.lines(selection);
        let code = self.trim(lines.clone());
        let token = self
            .tokens
            .iter()
            .find(|token| contains(&token.inner, selection));
        if let Some(Token { outer, inner }) = token {
            candidates.extend([inner.clone(), self.trim(inner.clone()), outer.clone()]);
            // 複数行の文字列やコメントの中の行。
            let start = line_start(self.text, selection.start).max(inner.start);
            let end = line_end(self.text, selection.end).min(inner.end);
            candidates.push(self.trim(start..end));
        } else {
            candidates.extend(self.chains(selection));
        }

        let pair = self
            .pairs
            .iter()
            .filter(|pair| contains(&(pair.start + 1..pair.end - 1), selection))
            .min_by_key(|pair| pair.len());
        if let Some(pair) = pair {
            candidates.extend([self.trim(pair.start + 1..pair.end - 1), pair.clone()]);
        }
        candidates.extend(self.segments(selection, pair));

        // 選択が行の端の空白にかかるときだけ、空白も含める。
        candidates.push(if contains(&code, selection) {
            code
        } else {
            lines.clone()
        });
        if self.family.is_none() {
            candidates.extend(self.indented_blocks(&lines));
        }
        // 埋め込まれた言語の端の空白は、選ばずに外へ出る。
        candidates.push(if self.range.len() == self.text.len() {
            self.range.clone()
        } else {
            self.trim(self.range.clone())
        });
        candidates
    }

    /// 両端の空白を除いた範囲。
    fn trim(&self, range: Range<usize>) -> Range<usize> {
        let text = self.text[range.clone()].trim_start();
        let start = range.end - text.len();
        start..start + text.trim_end().len()
    }

    /// `range` が途中で切っている括弧・文字列・コメント。
    fn cut_by(&self, range: &Range<usize>) -> impl Iterator<Item = Range<usize>> {
        let pairs = self
            .pairs
            .iter()
            .map(|pair| (pair, pair.start + 1..pair.end - 1));
        let tokens = self
            .tokens
            .iter()
            .map(|token| (&token.outer, token.inner.clone()));
        pairs
            .chain(tokens)
            .filter(move |(outer, inner)| {
                outer.start < range.end
                    && range.start < outer.end
                    && !contains(range, outer)
                    && !contains(inner, range)
            })
            .map(|(outer, _)| outer.clone())
    }

    /// 選択を含む語。
    fn word(&self, selection: &Range<usize>) -> Option<Range<usize>> {
        let (before, after) = (&self.text[..selection.start], &self.text[selection.end..]);
        self.text[selection.clone()].chars().all(is_word).then(|| {
            before.trim_end_matches(is_word).len()
                ..self.text.len() - after.trim_start_matches(is_word).len()
        })
    }

    /// 語や括弧に続く呼び出しと、`.` などでつながる式。
    fn chains(&self, selection: &Range<usize>) -> Vec<Range<usize>> {
        if selection.is_empty() {
            return Vec::new();
        }
        let call = self.calls_end(selection.end);
        let mut start = selection.start;
        while let Some(before) = self.chain_before(start) {
            start = before;
        }
        let mut end = call;
        while let Some(after) = self.chain_after(end) {
            end = after;
        }
        vec![selection.start..call, start..call, start..end]
    }

    /// 語や式をつなぐ印。長いものが先。
    fn connectors(&self) -> &'static [&'static str] {
        // CSS と、文法のない言語では、`-` も名前の一部。
        if matches!(self.family, None | Some(Family::Css)) {
            &["::", ".", "-"]
        } else {
            &["?->", "->", "?.", "::", "."]
        }
    }

    /// `end` にすぐ続く `(…)` と `[…]` の後。
    fn calls_end(&self, mut end: usize) -> usize {
        loop {
            // Rust のマクロの `!`。
            let bang = usize::from(self.text[end..].starts_with('!'));
            let start = end + bang;
            match self.pairs.binary_search_by_key(&start, |pair| pair.start) {
                Ok(ix) if self.text[start..].starts_with(['(', '[']) => end = self.pairs[ix].end,
                _ => return end,
            }
        }
    }

    fn chain_after(&self, end: usize) -> Option<usize> {
        let rest = &self.text[end..];
        let connector = self
            .connectors()
            .iter()
            .find(|connector| rest.starts_with(**connector))?;
        let rest = rest[connector.len()..].trim_start_matches('$');
        let after = rest.trim_start_matches(is_word);
        (after.len() < rest.len()).then(|| self.calls_end(self.text.len() - after.len()))
    }

    fn chain_before(&self, start: usize) -> Option<usize> {
        let before = &self.text[..start];
        if before.ends_with('$') {
            return Some(start - 1);
        }
        let at = if self.text[start..].starts_with(['(', '[']) {
            before.strip_suffix('!').unwrap_or(before).len()
        } else {
            self.connectors()
                .iter()
                .find_map(|connector| before.strip_suffix(connector))?
                .len()
        };
        let word = self.text[..at].trim_end_matches(is_word).len();
        if word < at {
            return Some(word);
        }
        let ends_here = |range: &&Range<usize>| range.end == at;
        let pair = self.pairs.iter().find(ends_here);
        let token = self.tokens.iter().map(|token| &token.outer).find(ends_here);
        pair.filter(|pair| !self.text[pair.start..].starts_with('{'))
            .or(token)
            .map(|range| range.start)
    }

    /// 選択のかかる行。行をまたぐ括弧や文字列があれば、その終わりの行まで含める。
    fn lines(&self, selection: &Range<usize>) -> Range<usize> {
        let clip =
            |lines: Range<usize>| lines.start.max(self.range.start)..lines.end.min(self.range.end);
        let mut lines = clip(covered_lines(self.text, selection));
        loop {
            let covered = self.cut_by(&lines).fold(lines.clone(), |lines, cut| {
                lines.start.min(cut.start)..lines.end.max(cut.end)
            });
            if covered == lines {
                return lines;
            }
            lines = clip(line_start(self.text, covered.start)..line_end(self.text, covered.end));
        }
    }

    /// 選択を含む引数と文。`pair` は、選択を囲むいちばん内側の括弧。
    fn segments(&self, selection: &Range<usize>, pair: Option<&Range<usize>>) -> Vec<Range<usize>> {
        // 文の終わりは、文法のない言語では分からない。
        let statement = self
            .family
            .map(|_| self.segment(selection, pair, |kind| kind != BreakKind::Comma));
        let parent = pair.map(|pair| pair.start);
        let has_statements = self
            .breaks
            .iter()
            .any(|item| item.parent == parent && item.kind == BreakKind::Semicolon);
        let argument = (pair.is_some() && !has_statements)
            .then(|| self.segment(selection, pair, |kind| kind == BreakKind::Comma))
            .filter(|range| !self.cuts_type_arguments(range));
        statement.into_iter().chain(argument).collect()
    }

    /// `is_break` の区切りで分けたうち、選択を含むもの。
    fn segment(
        &self,
        selection: &Range<usize>,
        pair: Option<&Range<usize>>,
        is_break: impl Fn(BreakKind) -> bool,
    ) -> Range<usize> {
        let parent = pair.map(|pair| pair.start);
        let mut range = pair.map_or(self.range.clone(), |pair| pair.start + 1..pair.end - 1);
        for item in &self.breaks {
            if item.parent != parent || !is_break(item.kind) {
                continue;
            }
            if item.next <= selection.start {
                range.start = item.next;
            } else if selection.end <= item.next {
                // 文の後ろのコメントを選んでいれば、そのコメントまで。
                range.end = if selection.end <= item.end {
                    item.end
                } else {
                    item.next
                };
                break;
            }
        }
        self.trim(range)
    }

    /// 型引数の `<A, B>` を途中で切っているか。
    fn cuts_type_arguments(&self, range: &Range<usize>) -> bool {
        let text = self.text[range.clone()].replace("->", "").replace("=>", "");
        text.matches('<').count() != text.matches('>').count()
    }

    /// `lines` と同じかより深い字下げの続くまとまりと、それに見出しの行を付けたもの。
    fn indented_blocks(&self, lines: &Range<usize>) -> Vec<Range<usize>> {
        let is_blank = |line: &Range<usize>| self.text[line.clone()].trim().is_empty();
        let indent = |line: &Range<usize>| indent_of(&self.text[line.clone()]).len();
        let above = |start: usize| {
            let end = start.checked_sub(1).filter(|_| start > self.range.start)?;
            Some(line_start(self.text, end).max(self.range.start)..end)
        };
        let below = |end: usize| {
            let start = (end < self.range.end).then_some(end + 1)?;
            Some(start..line_end(self.text, start).min(self.range.end))
        };

        let mut depth = None;
        let mut next = Some(lines.start..line_end(self.text, lines.start).min(lines.end));
        while let Some(line) = next.filter(|line| line.end <= lines.end) {
            if !is_blank(&line) {
                depth = Some(depth.map_or(indent(&line), |depth: usize| depth.min(indent(&line))));
            }
            next = below(line.end);
        }
        let Some(depth) = depth else {
            return Vec::new();
        };

        let mut block = lines.clone();
        let mut header = above(block.start);
        while let Some(line) = header
            .clone()
            .filter(|line| is_blank(line) || indent(line) >= depth)
        {
            block.start = line.start;
            header = above(line.start);
        }
        let mut footer = below(block.end);
        while let Some(line) = footer
            .clone()
            .filter(|line| is_blank(line) || indent(line) >= depth)
        {
            block.end = line.end;
            footer = below(line.end);
        }
        let block = self.trim(block);
        let with_header = header.map(|header| {
            // 閉じるタグは、開くタグと同じまとまり。
            let footer = footer.filter(|line| {
                indent(line) == indent(&header) && self.text[line.clone()].trim().starts_with("</")
            });
            self.trim(header.start..footer.map_or(block.end, |line| line.end))
        });
        [block].into_iter().chain(with_header).collect()
    }
}

//! 本文を字句の列に分け、括弧を対応させる。

use std::ops::Range;

use super::super::AssistLanguage;
use super::words;
use crate::docker_paths;

/// 型の引数（`<...>`）として読む長さの上限。比較の `<` のたびに、遠くまで読まない。
const MAX_ANGLE: usize = 128;
/// 対応する括弧を探す深さの上限。壊れたコードで、読む時間が長さの二乗で増えないようにする。
const MAX_SEARCH: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Name,
    Annotation,
    Number,
    /// 文字列の、式を除いた部分。
    Literal,
    Symbol,
    /// 文字列の中の式の、始まりと終わり。
    HoleStart,
    HoleEnd,
}

#[derive(Clone, Copy, Debug)]
struct Token {
    kind: Kind,
    /// 行の最初の字句か。
    leads_line: bool,
    start: u32,
    end: u32,
    /// 開く括弧なら、中身の終わり（閉じる括弧か、閉じていなければ次の字句）の番号。
    close: u32,
    /// 開く括弧なら、括弧の後の番号。閉じていなければ `close` と同じ。
    resume: u32,
}

/// コメントと、`#if` などの行を除いた字句の列。番号が範囲の外なら、どの問いにも「違う」と答える。
pub struct Tokens<'a> {
    pub source: &'a str,
    pub language: AssistLanguage,
    list: Vec<Token>,
    /// 文字列（中の式を除く）・コメント・`#if` などの行の範囲。
    pub skipped: Vec<Range<usize>>,
    /// 最後まで閉じていない括弧の番号。外側が先。
    pub open: Vec<usize>,
}

fn narrow(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

impl<'a> Tokens<'a> {
    /// 時間がかかりすぎれば `None`。
    pub fn read(source: &'a str, language: AssistLanguage) -> Option<Self> {
        let grammar = match language {
            AssistLanguage::Java => tree_sitter_tokens::JAVA,
            AssistLanguage::Kotlin => tree_sitter_tokens::KOTLIN,
            AssistLanguage::CSharp => tree_sitter_tokens::CSHARP,
        };
        let grammar = tree_sitter::Language::from(grammar);
        let tree = docker_paths::parse(source, &grammar)?;
        let mut tokens = Self {
            source,
            language,
            list: Vec::new(),
            skipped: Vec::new(),
            open: Vec::new(),
        };
        let kinds: Vec<&str> = (0..grammar.node_kind_count())
            .map(|id| {
                u16::try_from(id)
                    .ok()
                    .and_then(|id| grammar.node_kind_for_id(id))
                    .unwrap_or_default()
            })
            .collect();
        let mut cursor = tree.walk();
        let mut more = cursor.goto_first_child();
        let mut end = 0;
        let mut leads_line = true;
        let mut in_directive = false;
        while more {
            let node = cursor.node();
            let range = node.byte_range();
            if source
                .get(end..range.start)
                .is_some_and(|gap| gap.contains('\n'))
            {
                leads_line = true;
                in_directive = false;
            }
            end = range.end;
            let kind = kinds
                .get(usize::from(node.kind_id()))
                .copied()
                .unwrap_or_default();
            match kind {
                "comment" => {
                    leads_line |= source[range.clone()].contains('\n');
                    tokens.skip(range);
                }
                "directive" => {
                    in_directive = true;
                    tokens.skip(range);
                }
                _ if in_directive => tokens.skip(range),
                _ => {
                    tokens.push(kind, range, leads_line);
                    leads_line = false;
                }
            }
            more = cursor.goto_next_sibling();
        }
        if tokens.match_brackets(false) {
            tokens.open.clear();
            tokens.match_brackets(true);
        }
        Some(tokens)
    }

    fn skip(&mut self, range: Range<usize>) {
        match self.skipped.last_mut() {
            Some(last) if last.end == range.start => last.end = range.end,
            _ => self.skipped.push(range),
        }
    }

    fn push(&mut self, kind: &str, range: Range<usize>, leads_line: bool) {
        let kind = match kind {
            "string" | "escape" => {
                self.skip(range.clone());
                if let Some(last) = self.list.last_mut()
                    && last.kind == Kind::Literal
                    && last.end == narrow(range.start)
                {
                    last.end = narrow(range.end);
                    return;
                }
                Kind::Literal
            }
            "interpolation" if self.source[range.clone()].starts_with('}') => Kind::HoleEnd,
            "interpolation" => Kind::HoleStart,
            "number" => Kind::Number,
            "annotation" => Kind::Annotation,
            "punctuation" => Kind::Symbol,
            _ => Kind::Name,
        };
        self.list.push(Token {
            kind,
            leads_line,
            start: narrow(range.start),
            end: narrow(range.end),
            close: 0,
            resume: 0,
        });
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn kind(&self, index: usize) -> Option<Kind> {
        self.list.get(index).map(|token| token.kind)
    }

    /// 終わりの後なら、本文の終わり。
    pub fn start(&self, index: usize) -> usize {
        self.list
            .get(index)
            .map_or(self.source.len(), |token| token.start as usize)
    }

    pub fn end(&self, index: usize) -> usize {
        self.list
            .get(index)
            .map_or(self.source.len(), |token| token.end as usize)
    }

    pub fn text(&self, index: usize) -> &'a str {
        self.list.get(index).map_or("", |token| {
            &self.source[token.start as usize..token.end as usize]
        })
    }

    pub fn leads_line(&self, index: usize) -> bool {
        self.list.get(index).is_some_and(|token| token.leads_line)
    }

    /// 記号 `text` か。
    pub fn is(&self, index: usize, text: &str) -> bool {
        self.kind(index) == Some(Kind::Symbol) && self.text(index) == text
    }

    /// 語 `text` か。
    pub fn is_word(&self, index: usize, text: &str) -> bool {
        self.kind(index) == Some(Kind::Name) && self.text(index) == text
    }

    /// 記号の 1 文字。記号でなければ空白。
    pub fn symbol(&self, index: usize) -> u8 {
        if self.kind(index) == Some(Kind::Symbol) {
            self.source.as_bytes()[self.start(index)]
        } else {
            b' '
        }
    }

    /// 宣言の名前に使える語か。
    pub fn is_free(&self, index: usize) -> bool {
        self.kind(index) == Some(Kind::Name) && words::is_free(self.language, self.text(index))
    }

    pub fn is_reserved(&self, index: usize) -> bool {
        self.kind(index) == Some(Kind::Name) && words::is_reserved(self.language, self.text(index))
    }

    /// 間を空けずに続く、2 つの記号か。
    pub fn is_pair(&self, index: usize, pair: [u8; 2]) -> bool {
        self.symbol(index) == pair[0]
            && self.symbol(index + 1) == pair[1]
            && self.end(index) == self.start(index + 1)
    }

    /// ラムダなどの矢印（C# は `=>`、ほかは `->`）か。
    pub fn is_arrow(&self, index: usize) -> bool {
        let first = if self.language == AssistLanguage::CSharp {
            b'='
        } else {
            b'-'
        };
        self.is_pair(index, [first, b'>'])
    }

    /// 代入の `=` か。
    pub fn is_assignment(&self, index: usize) -> bool {
        self.is(index, "=") && !self.is_pair(index, [b'='; 2]) && !self.is_pair(index, *b"=>")
    }

    /// `.` か `::` の後か。
    pub fn follows_dot(&self, index: usize) -> bool {
        index > 0 && (self.is(index - 1, ".") || self.is(index - 1, "::"))
    }

    pub fn opens(&self, index: usize) -> bool {
        matches!(self.symbol(index), b'(' | b'[' | b'{')
            || self.kind(index) == Some(Kind::HoleStart)
    }

    pub fn closes(&self, index: usize) -> bool {
        matches!(self.symbol(index), b')' | b']' | b'}') || self.kind(index) == Some(Kind::HoleEnd)
    }

    /// 開く括弧の、中身の終わりの番号。
    pub fn close(&self, index: usize) -> usize {
        self.list
            .get(index)
            .map_or(self.len(), |token| token.close as usize)
    }

    /// 開く括弧の、括弧の後の番号。
    pub fn resume(&self, index: usize) -> usize {
        self.list
            .get(index)
            .map_or(self.len(), |token| token.resume as usize)
    }

    /// 括弧なら括弧の後、ほかは次の番号。
    pub fn after(&self, index: usize) -> usize {
        if self.opens(index) {
            self.resume(index).max(index + 1)
        } else {
            index + 1
        }
    }

    /// `<` から型の引数を読んだ後の番号。型の引数に見えなければ `None`。
    pub fn after_angle(&self, open: usize) -> Option<usize> {
        if !self.is(open, "<") {
            return None;
        }
        let mut depth = 0;
        let mut index = open;
        while index < open + MAX_ANGLE && index < self.len() {
            match self.kind(index)? {
                Kind::Name | Kind::Annotation => {}
                Kind::Symbol => match self.symbol(index) {
                    b'<' => depth += 1,
                    b'>' if self.is_pair(index, *b">=") => return None,
                    b'>' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(index + 1);
                        }
                    }
                    b'&' if self.is_pair(index, [b'&'; 2]) => return None,
                    b'-' if self.is_pair(index, *b"->") => index += 1,
                    b'(' | b'[' if self.resume(index) > self.close(index) => {
                        index = self.close(index);
                    }
                    b',' | b'.' | b'?' | b':' | b'*' | b'&' => {}
                    _ => return None,
                },
                _ => return None,
            }
            index += 1;
        }
        None
    }

    /// Java・C# の型を読んだ後の番号。
    pub fn after_type(&self, start: usize) -> Option<usize> {
        if self.kind(start) != Some(Kind::Name) || !words::is_type(self.language, self.text(start))
        {
            return None;
        }
        let mut index = start + 1;
        loop {
            if let Some(after) = self.after_angle(index) {
                index = after;
            }
            let is_dot = self.is(index, ".") || self.is(index, "::");
            if !is_dot || self.kind(index + 1) != Some(Kind::Name) || self.is_reserved(index + 1) {
                break;
            }
            index += 2;
        }
        Some(self.after_type_suffix(index))
    }

    /// 型の後の `[]`・`?`・`...`・`*` を読んだ後の番号。
    pub fn after_type_suffix(&self, start: usize) -> usize {
        let is_java = self.language == AssistLanguage::Java;
        let mut index = start;
        loop {
            let is_array = self.is(index, "[")
                && self.resume(index) > self.close(index)
                && (index + 1..self.close(index)).all(|inner| self.is(inner, ","));
            if is_array {
                index = self.resume(index);
            } else if is_java && self.is(index, "...")
                || !is_java && (self.is(index, "?") || self.is_pointer(index))
            {
                index += 1;
            } else {
                return index;
            }
        }
    }

    /// C# の `Node* next` の `*`。掛け算（`a * b`）と見分けるため、型との間が空いていないものに限る。
    pub fn is_pointer(&self, index: usize) -> bool {
        self.language == AssistLanguage::CSharp
            && self.is(index, "*")
            && index > 0
            && self.end(index - 1) == self.start(index)
            && (self.end(index) < self.start(index + 1) || self.is(index + 1, "*"))
    }

    /// `index` の行の字下げ。
    fn indent(&self, index: usize) -> usize {
        let start = self.start(index);
        self.source.as_bytes()[..start]
            .iter()
            .rev()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .map(|byte| if *byte == b'\t' { 4 } else { 1 })
            .sum()
    }

    /// 括弧を対応させる。波括弧が過不足なく対応していなければ `true`。
    ///
    /// `by_indent` なら、足りない波括弧と余った波括弧を、字下げから推し量る。
    fn match_brackets(&mut self, by_indent: bool) -> bool {
        let mut matching = Matching {
            by_indent,
            ..Matching::default()
        };
        for index in 0..self.len() {
            if self.leads_line(index) {
                matching.start_line(self, index);
            }
            if self.opens(index) {
                matching.push(self, index);
            } else if self.kind(index) == Some(Kind::HoleEnd) {
                matching.close_hole(self, index);
            } else {
                match self.symbol(index) {
                    b')' => matching.close_group(self, index, "("),
                    b']' => matching.close_group(self, index, "["),
                    b'}' => matching.close_brace(self, index),
                    b';' => matching.end_statement(self, index),
                    _ => {}
                }
            }
        }
        let is_broken = matching.is_broken || !matching.braces.is_empty();
        self.open = matching.stack.iter().map(|entry| entry.index).collect();
        let len = self.len();
        matching.leave(self, 0, len);
        self.end_groups_with_lines();
        is_broken
    }

    /// 閉じていない `(`・`[`・文字列の中の式を、行の終わりまでにする。
    fn end_groups_with_lines(&mut self) {
        let mut next_line = self.len();
        for index in (0..self.len()).rev() {
            let token = self.list[index];
            if self.opens(index) && token.close == token.resume && !self.is(index, "{") {
                let close = token.close.min(narrow(next_line));
                self.list[index].close = close;
                self.list[index].resume = close;
            }
            if token.leads_line {
                next_line = index;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Entry {
    index: usize,
    /// 括弧を開いた文の字下げ。
    indent: usize,
    /// 中身が、開いた行より深く字下げされているか。最初の行で決まる。
    is_indented: Option<bool>,
}

#[derive(Default)]
struct Matching {
    by_indent: bool,
    is_broken: bool,
    line_indent: usize,
    /// 行をまたぐ引数の並びの後（`int b) {`）では、並びを開いた行の字下げ。
    statement_indent: usize,
    stack: Vec<Entry>,
    /// `stack` のうち、波括弧と文字列の中の式の位置。
    braces: Vec<usize>,
}

impl Matching {
    fn push(&mut self, tokens: &Tokens, index: usize) {
        if tokens.is(index, "{") || tokens.kind(index) == Some(Kind::HoleStart) {
            self.braces.push(self.stack.len());
        }
        self.stack.push(Entry {
            index,
            indent: self.statement_indent,
            is_indented: None,
        });
    }

    /// `depth` より内側を、閉じていないまま `end` で終える。
    fn leave(&mut self, tokens: &mut Tokens, depth: usize, end: usize) {
        for entry in self.stack.drain(depth..) {
            let token = &mut tokens.list[entry.index];
            token.close = narrow(end);
            token.resume = narrow(end);
        }
        while self.braces.last().is_some_and(|brace| *brace >= depth) {
            self.braces.pop();
        }
    }

    /// `depth` の括弧を `close` で閉じる。その内側は、閉じていない。
    fn close(&mut self, tokens: &mut Tokens, depth: usize, close: usize) {
        self.leave(tokens, depth + 1, close);
        let index = self.stack[depth].index;
        self.leave(tokens, depth, close);
        tokens.list[index].resume = narrow(close + 1);
    }

    /// いちばん内側の波括弧か、文字列の中の式。
    fn innermost(&self, tokens: &Tokens) -> Option<(usize, bool)> {
        let depth = *self.braces.last()?;
        let is_hole = tokens.kind(self.stack[depth].index) == Some(Kind::HoleStart);
        Some((depth, is_hole))
    }

    fn start_line(&mut self, tokens: &mut Tokens, index: usize) {
        self.line_indent = tokens.indent(index);
        self.statement_indent = self.line_indent;
        if !self.by_indent || matches!(tokens.symbol(index), b'{' | b'}') {
            return;
        }
        // 字下げが、開いた行まで戻っていれば、閉じ忘れている。
        while let Some((depth, false)) = self.innermost(tokens) {
            let entry = &mut self.stack[depth];
            let is_indented = *entry
                .is_indented
                .get_or_insert(self.line_indent > entry.indent);
            let is_inside = if is_indented {
                self.line_indent > entry.indent
            } else {
                self.line_indent >= entry.indent
            };
            if is_inside {
                break;
            }
            self.leave(tokens, depth, index);
        }
    }

    fn close_hole(&mut self, tokens: &mut Tokens, index: usize) {
        let hole = self
            .braces
            .iter()
            .rev()
            .take(MAX_SEARCH)
            .copied()
            .find(|depth| tokens.kind(self.stack[*depth].index) == Some(Kind::HoleStart));
        if let Some(depth) = hole {
            self.close(tokens, depth, index);
        }
    }

    fn close_group(&mut self, tokens: &mut Tokens, index: usize, open: &str) {
        let floor = self.braces.last().map_or(0, |brace| brace + 1);
        let found = (floor..self.stack.len())
            .rev()
            .take(MAX_SEARCH)
            .find(|depth| tokens.is(self.stack[*depth].index, open));
        if let Some(depth) = found {
            self.statement_indent = self.statement_indent.min(self.stack[depth].indent);
            self.close(tokens, depth, index);
        }
    }

    fn close_brace(&mut self, tokens: &mut Tokens, index: usize) {
        // 行の終わりで切れた、文字列の中の式。
        while let Some((depth, true)) = self.innermost(tokens) {
            self.leave(tokens, depth, index);
        }
        let Some((innermost, _)) = self.innermost(tokens) else {
            self.is_broken = true;
            return;
        };
        if !self.by_indent || !tokens.leads_line(index) {
            self.close(tokens, innermost, index);
            return;
        }
        let same = self
            .braces
            .iter()
            .rev()
            .take(MAX_SEARCH)
            .copied()
            .find(|depth| self.stack[*depth].indent == self.line_indent);
        if let Some(depth) = same {
            self.close(tokens, depth, index);
        } else if self.line_indent < self.stack[innermost].indent {
            self.close(tokens, innermost, index);
        }
    }

    /// `;`。`for` などの括弧でなければ、閉じ忘れている。
    fn end_statement(&mut self, tokens: &mut Tokens, index: usize) {
        let floor = self.braces.last().map_or(0, |brace| brace + 1);
        let mut depth = self.stack.len();
        while depth > floor {
            let open = self.stack[depth - 1].index;
            let is_header = open > 0 && matches!(tokens.text(open - 1), "for" | "try" | "using");
            if is_header {
                break;
            }
            depth -= 1;
        }
        self.leave(tokens, depth, index);
    }
}

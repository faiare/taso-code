//! Kotlin の宣言。

use super::{Body, FrameKind, Function, Kind, MAX_STEPS, Reader};
use crate::assist::outline::DeclarationKind;

impl Reader<'_> {
    /// `index` から新しい文が始まるか。Kotlin では、続きに見えない改行で文が終わる。
    pub(super) fn starts_kotlin_line(&self, index: usize) -> bool {
        let tokens = self.tokens;
        if index == 0 || !tokens.leads_line(index) {
            return false;
        }
        let last = index - 1;
        let is_doubled = |sign| last > 0 && tokens.is_pair(last - 1, [sign; 2]);
        let is_unfinished = match tokens.kind(last) {
            Some(Kind::Symbol) => match tokens.symbol(last) {
                b'=' | b'/' | b'%' | b'&' | b'|' | b'<' | b',' | b'(' | b'[' | b'{' | b':'
                | b'.' => true,
                sign @ (b'+' | b'-') => !is_doubled(sign),
                b'>' => last > 0 && tokens.is_arrow(last - 1),
                _ => false,
            },
            Some(Kind::Name) => matches!(tokens.text(last), "else" | "in" | "is" | "as" | "by"),
            Some(Kind::HoleStart) => true,
            _ => false,
        };
        let is_continuation = match tokens.kind(index) {
            Some(Kind::Symbol) => match tokens.symbol(index) {
                b'.' | b'?' | b'&' | b'|' | b':' | b'=' | b',' => true,
                b'{' => tokens.is(last, ")"),
                _ => false,
            },
            Some(Kind::Name) => matches!(
                tokens.text(index),
                "else" | "as" | "by" | "catch" | "finally" | "where"
            ),
            _ => false,
        };
        !is_unfinished && !is_continuation
    }

    pub(super) fn kotlin_word(&mut self, index: usize) -> usize {
        let tokens = self.tokens;
        let next = index + 1;
        let is_top = self.frame().kind == FrameKind::Top;
        let in_type = is_top || matches!(self.frame().kind, FrameKind::Type { .. });
        match tokens.text(index) {
            "package" if is_top => self.package(index),
            "import" if is_top && tokens.leads_line(index) => self.import(index),
            "class" | "interface" | "typealias" => self.type_declaration(index, next, false),
            "object" => self.kotlin_object(index),
            "fun" => self.kotlin_function(index),
            "val" | "var" => self.kotlin_property(index),
            "constructor" if in_type && tokens.is(next, "(") => self.nameless_function(index),
            "set" if in_type && tokens.is(next, "(") && self.starts_setter(index) => {
                self.nameless_function(index)
            }
            "for" | "catch" if tokens.is(next, "(") => self.kotlin_header(next),
            "when" => {
                let has_subject = tokens.is(next, "(");
                let block = if has_subject {
                    tokens.after(next)
                } else {
                    next
                };
                if tokens.is(block, "{") {
                    self.bodies.insert(block, FrameKind::Switch);
                    if has_subject {
                        self.header = Some((self.block_scope(block).end, false));
                    }
                }
                next
            }
            _ => next,
        }
    }

    /// 名前のない伴走オブジェクトと、オブジェクトの式を含む。
    fn kotlin_object(&mut self, keyword: usize) -> usize {
        let next = keyword + 1;
        if self.tokens.is_free(next) && !self.tokens.leads_line(next) {
            return self.type_declaration(keyword, next, false);
        }
        if let Body::Block(block) = self.type_body(next) {
            let kind = FrameKind::Type {
                name: None,
                is_enum: false,
            };
            self.bodies.insert(block, kind);
        }
        next
    }

    fn starts_setter(&self, index: usize) -> bool {
        self.tokens.leads_line(index)
            || index > 0
                && matches!(
                    self.tokens.text(index - 1),
                    "private" | "protected" | "internal"
                )
    }

    /// `for (item in items)`・`catch (error: Error)` の括弧。
    fn kotlin_header(&mut self, open: usize) -> usize {
        let tokens = self.tokens;
        let after = tokens.after(open);
        let end = if tokens.is(after, "{") {
            self.block_scope(after).end
        } else {
            self.statement_end(after)
        };
        self.header = Some((end, false));
        self.enter_group(open);
        let name = open + 1;
        if tokens.is(name, "(") {
            return self.destructure(name);
        }
        if tokens.is_free(name) && name < tokens.close(open) {
            self.variable(name, DeclarationKind::Variable);
            return name + 1;
        }
        name
    }

    /// `constructor(...)`・`set(value)`・`fun(...)`。
    fn nameless_function(&mut self, keyword: usize) -> usize {
        let open = keyword + 1;
        let body = self.kotlin_body(self.tokens.after(open));
        self.function(&Function {
            start: keyword,
            name: None,
            is_callable: false,
            type_parameters: None,
            open,
            body,
        })
    }

    fn kotlin_function(&mut self, keyword: usize) -> usize {
        let tokens = self.tokens;
        let start = keyword + 1;
        if tokens.is(start, "(") {
            return self.nameless_function(keyword);
        }
        let after_angle = tokens.after_angle(start);
        let Some(name) = self.after_receiver(after_angle.unwrap_or(start)) else {
            return start;
        };
        let open = name + 1;
        if !tokens.is(open, "(") {
            return start;
        }
        let body = self.kotlin_body(tokens.after(open));
        self.function(&Function {
            start: keyword,
            name: Some(name),
            is_callable: true,
            type_parameters: after_angle.map(|_| start),
            open,
            body,
        })
    }

    /// 引数の後から、関数の本体を探す。
    fn kotlin_body(&self, start: usize) -> Body {
        let tokens = self.tokens;
        let limit = self.frame().close.min(start + MAX_STEPS);
        let mut index = start;
        while index < limit {
            if tokens.is(index, "{") {
                return Body::Block(index);
            }
            if tokens.is_assignment(index) {
                return Body::Expression(index);
            }
            let has_header = tokens.is(start, ":") || tokens.is_word(start, "where");
            if !has_header
                || tokens.is(index, ";")
                || tokens.closes(index)
                || self.starts_kotlin_line(index)
            {
                break;
            }
            index = tokens.after(index);
        }
        Body::None
    }

    fn kotlin_property(&mut self, keyword: usize) -> usize {
        let tokens = self.tokens;
        let start = keyword + 1;
        if tokens.is(start, "(") {
            return self.destructure(start);
        }
        let after_angle = tokens.after_angle(start);
        let Some(name) = self.after_receiver(after_angle.unwrap_or(start)) else {
            return start;
        };
        if after_angle.is_some() {
            let end = self.statement_end(name + 1);
            self.type_parameters(start, &(tokens.start(keyword)..end));
        }
        let is_property = matches!(self.frame().kind, FrameKind::Type { .. } | FrameKind::Top);
        let kind = if is_property {
            DeclarationKind::Property
        } else {
            DeclarationKind::Variable
        };
        self.variable(name, kind);
        // `val a = 1, b` とは書けない。
        self.frame_mut().declaring = None;
        name + 1
    }

    /// 拡張の対象の型（`String?.`・`Map<K, V>.`）を除いた、名前の番号。
    fn after_receiver(&self, start: usize) -> Option<usize> {
        let tokens = self.tokens;
        let mut index = start;
        while index < start + MAX_STEPS {
            if tokens.leads_line(index) || !tokens.is_free(index) {
                return None;
            }
            let mut next = tokens.after_angle(index + 1).unwrap_or(index + 1);
            if tokens.is(next, "?") {
                next += 1;
            }
            if !tokens.is(next, ".") {
                return Some(index);
            }
            index = next + 1;
        }
        None
    }

    /// `(a, b: Int)` の分割代入。
    fn destructure(&mut self, open: usize) -> usize {
        let tokens = self.tokens;
        for index in open + 1..tokens.close(open) {
            let is_first = tokens.is(index - 1, "(")
                || tokens.is(index - 1, ",")
                || matches!(tokens.text(index - 1), "val" | "var");
            if is_first && tokens.is_free(index) {
                self.variable(index, DeclarationKind::Variable);
            }
        }
        self.frame_mut().declaring = None;
        tokens.after(open)
    }

    /// `{ a, (b, c), d: Int -> ... }` の引数。
    pub(super) fn kotlin_lambda(&mut self, open: usize) {
        let tokens = self.tokens;
        let limit = tokens.close(open).min(open + MAX_STEPS);
        let mut names = Vec::new();
        let mut index = open + 1;
        loop {
            while tokens.kind(index) == Some(Kind::Annotation) {
                index += 1;
            }
            if index >= limit {
                return;
            }
            if tokens.is(index, "(") {
                names.extend((index + 1..tokens.close(index).min(limit)).filter(|name| {
                    (tokens.is(name - 1, "(") || tokens.is(name - 1, ",")) && tokens.is_free(*name)
                }));
                index = tokens.after(index);
            } else if tokens.is_word(index, "_") {
                index += 1;
            } else if tokens.is_free(index) {
                names.push(index);
                index += 1;
            } else {
                return;
            }
            if tokens.is(index, ":") {
                index = self.after_kotlin_type(index + 1, limit);
            }
            if tokens.is_arrow(index) {
                break;
            }
            if !tokens.is(index, ",") {
                return;
            }
            index += 1;
        }
        let end = self.frame().scope.end;
        for name in names {
            self.declare_until(name, DeclarationKind::Variable, end);
        }
    }

    /// 型を読んだ後の番号。`->` は、`(Int) -> Int` のような関数の型のものだけを読む。
    fn after_kotlin_type(&self, start: usize, limit: usize) -> usize {
        let tokens = self.tokens;
        let mut index = start;
        while index < limit {
            if tokens.is(index, "(") {
                index = tokens.after(index);
                if tokens.is_arrow(index) {
                    index += 2;
                }
            } else if let Some(after) = tokens.after_angle(index) {
                index = after;
            } else if matches!(tokens.kind(index), Some(Kind::Name | Kind::Annotation))
                || matches!(tokens.symbol(index), b'.' | b'?' | b'&')
            {
                index += 1;
            } else {
                break;
            }
        }
        index
    }

    /// `class User private constructor(` の、名前と `(` の間を除く。
    pub(super) fn after_constructor_modifiers(&self, start: usize) -> usize {
        let tokens = self.tokens;
        let mut index = start;
        while index < start + MAX_STEPS {
            if tokens.is_word(index, "constructor") {
                return index + 1;
            }
            let is_annotation = tokens.kind(index) == Some(Kind::Annotation);
            let is_modifier = matches!(
                tokens.text(index),
                "private" | "protected" | "internal" | "public"
            );
            if !is_annotation && !is_modifier {
                break;
            }
            index += 1;
            if is_annotation && tokens.is(index, "(") {
                index = tokens.after(index);
            }
        }
        start
    }

    /// 引数の名前と、`val` か `var` が付いているか。
    pub(super) fn kotlin_parameter(&self, start: usize, close: usize) -> Option<(usize, bool)> {
        let tokens = self.tokens;
        // `set(value)` の引数だけは、型を書かない。
        let is_setter = start > 1 && tokens.is_word(start - 2, "set") && start + 1 == close;
        if is_setter && tokens.is_free(start) {
            return Some((start, false));
        }
        let mut is_property = false;
        let mut index = start;
        while index < close && !matches!(tokens.symbol(index), b',' | b':' | b'=') {
            if tokens.is_free(index) && tokens.is(index + 1, ":") {
                return Some((index, is_property));
            }
            is_property |= matches!(tokens.text(index), "val" | "var");
            index = tokens.after(index);
        }
        None
    }

    /// `block` の `{` が、伴走オブジェクトの本体か。
    pub(super) fn is_companion(&self, block: usize) -> bool {
        (block.saturating_sub(MAX_STEPS / 10)..block)
            .rev()
            .take_while(|index| !matches!(self.tokens.symbol(*index), b'{' | b'}' | b';'))
            .find(|index| self.tokens.is_word(*index, "object"))
            .is_some_and(|object| object > 0 && self.tokens.is_word(object - 1, "companion"))
    }
}

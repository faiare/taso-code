//! Java と C# の宣言。どちらも `型 名前` の並びで宣言する。

use super::{AssistLanguage, Body, FrameKind, Function, Kind, MAX_STEPS, Parameters, Reader};
use crate::assist::outline::DeclarationKind;

impl Reader<'_> {
    fn is_java(&self) -> bool {
        self.tokens.language == AssistLanguage::Java
    }

    fn in_type(&self) -> bool {
        // C# の最上位には文も書ける。Java では、括弧の余りで外に出たメンバー。
        matches!(
            self.frame().kind,
            FrameKind::Type { .. } | FrameKind::Namespace
        ) || self.is_java() && self.frame().kind == FrameKind::Top
    }

    pub(super) fn curly_word(&mut self, index: usize) -> usize {
        let tokens = self.tokens;
        let next = index + 1;
        let is_java = self.is_java();
        let is_outside = matches!(self.frame().kind, FrameKind::Top | FrameKind::Namespace);
        match tokens.text(index) {
            "package" if is_java && is_outside => return self.package(index),
            "namespace" if !is_java && is_outside => return self.package(index),
            "import" if is_java && is_outside => return self.import(index),
            "using" if is_outside && self.is_using_directive(index) => return self.import(index),
            "class" | "interface" | "enum" | "struct" => {
                let is_record = index > 0 && tokens.is_word(index - 1, "record");
                return self.type_declaration(index, next, is_record);
            }
            "record" if tokens.is_free(next) && !tokens.follows_dot(next) => {
                return self.type_declaration(index, next, true);
            }
            "delegate" if !is_java => return self.delegate(index),
            "new" => return self.creation(index),
            "case" | "default" => {
                self.case(index);
                return next;
            }
            "is" if !is_java => {
                self.designation(next);
                return next;
            }
            "for" | "foreach" | "while" | "if" | "catch" | "using" | "try" | "fixed"
                if tokens.is(next, "(") =>
            {
                self.curly_header(index);
                return next;
            }
            "operator" if !is_java && self.in_type() => {
                let open = (next..next + 8).find(|open| tokens.is(*open, "("));
                return open.map_or(next, |open| self.nameless(index, open));
            }
            "this" if !is_java && self.in_type() && tokens.is(next, "[") => {
                return self.nameless(index, next);
            }
            "from" | "join" | "let" | "into" if !is_java => {
                if let Some(next) = self.query_variable(index) {
                    return next;
                }
            }
            "var" if !is_java && tokens.is(next, "(") => {
                return self.curly_destructure(next);
            }
            _ => {}
        }
        if let Some(next) = self.single_parameter_lambda(index) {
            return next;
        }
        let is_destructor = index > 0 && tokens.is(index - 1, "~");
        if tokens.is(next, "(")
            && !is_destructor
            && let FrameKind::Type {
                name: Some(name), ..
            } = self.frame().kind
            && tokens.text(name) == tokens.text(index)
        {
            return self.constructor(index);
        }
        match tokens.after_type(index) {
            Some(name) if tokens.is_free(name) && !tokens.leads_line(name) => {
                self.typed_name(index, name)
            }
            Some(after) => after,
            None => next,
        }
    }

    // ---- 関数

    fn constructor(&mut self, name: usize) -> usize {
        let open = name + 1;
        let body = self.curly_body(self.tokens.after(open));
        self.function(&Function {
            start: name,
            name: Some(name),
            is_callable: false,
            type_parameters: None,
            open,
            body,
        })
    }

    /// 演算子とインデクサー。
    fn nameless(&mut self, start: usize, open: usize) -> usize {
        let body = self.curly_body(self.tokens.after(open));
        self.function(&Function {
            start,
            name: None,
            is_callable: false,
            type_parameters: None,
            open,
            body,
        })
    }

    /// 引数の後から、関数の本体を探す。
    fn curly_body(&self, start: usize) -> Body {
        let tokens = self.tokens;
        let has_header = tokens.is_word(start, "throws")
            || tokens.is_word(start, "where")
            || tokens.is(start, ":")
            || tokens.is(start, "[");
        let limit = self.frame().close.min(start + MAX_STEPS);
        let mut index = start;
        while index < limit {
            if tokens.is(index, "{") {
                return Body::Block(index);
            }
            if !self.is_java() && tokens.is_arrow(index) {
                return Body::Expression(index);
            }
            let is_next = tokens.leads_line(index)
                && tokens.is_reserved(index)
                && !matches!(tokens.text(index), "throws" | "base" | "this");
            if !has_header || tokens.is(index, ";") || tokens.closes(index) || is_next {
                break;
            }
            index = tokens.after(index);
        }
        Body::None
    }

    /// `public <T> T name(...)` の `<`。
    pub(super) fn java_generic_method(&mut self, angle: usize) -> usize {
        let tokens = self.tokens;
        let next = angle + 1;
        if !self.in_type() {
            return next;
        }
        let Some(start) = tokens.after_angle(angle) else {
            return next;
        };
        let name = if tokens.is(start + 1, "(") {
            Some(start)
        } else {
            tokens.after_type(start)
        };
        let Some(name) = name.filter(|name| tokens.is_free(*name) && tokens.is(name + 1, "("))
        else {
            return start;
        };
        let open = name + 1;
        let body = self.curly_body(tokens.after(open));
        self.function(&Function {
            start: angle,
            name: Some(name),
            is_callable: name != start,
            type_parameters: Some(angle),
            open,
            body,
        })
    }

    /// `delegate int Name(int x);` か、`delegate (int x) { ... }`。
    fn delegate(&mut self, keyword: usize) -> usize {
        let tokens = self.tokens;
        let next = keyword + 1;
        if tokens.is(next, "(") {
            return self.nameless(keyword, next);
        }
        match tokens.after_type(next) {
            Some(name) if tokens.is_free(name) => self.type_declaration(name - 1, name, false),
            _ => next,
        }
    }

    /// `型 名前` の並び。
    fn typed_name(&mut self, start: usize, first: usize) -> usize {
        let tokens = self.tokens;
        let mut name = first;
        let mut is_callable = true;
        if self.in_type() {
            // C# の `void IShape.Draw()`。
            loop {
                let after = tokens.after_angle(name + 1).unwrap_or(name + 1);
                if !tokens.is(after, ".") || !tokens.is_free(after + 1) {
                    break;
                }
                name = after + 1;
                is_callable = false;
            }
        }
        let after_angle = tokens.after_angle(name + 1);
        let open = after_angle.unwrap_or(name + 1);
        if tokens.is(open, "(") {
            let is_statement = matches!(self.frame().kind, FrameKind::Code | FrameKind::Top);
            if !self.in_type() && !is_statement {
                return first;
            }
            let body = self.curly_body(tokens.after(open));
            if !self.in_type() && matches!(body, Body::None) {
                return first;
            }
            return self.function(&Function {
                start,
                name: Some(name),
                is_callable,
                type_parameters: after_angle.map(|_| name + 1),
                open,
                body,
            });
        }
        if !self.ends_declarator(name + 1) {
            return first;
        }
        if self.is_pattern(start) {
            self.pattern_variable(name);
        } else if !is_callable {
            let scope = tokens.end(name)..tokens.end(name);
            self.declare(name, DeclarationKind::Property, scope, false);
        } else if self.in_type() {
            self.variable(name, DeclarationKind::Property);
        } else {
            self.variable(name, DeclarationKind::Variable);
        }
        name + 1
    }

    /// 変数の名前の後に続くものか。
    pub(super) fn ends_declarator(&self, index: usize) -> bool {
        let tokens = self.tokens;
        if tokens.leads_line(index) {
            return true;
        }
        let is_java = self.is_java();
        match tokens.kind(index) {
            None | Some(Kind::HoleEnd) => true,
            Some(Kind::Name) => {
                matches!(tokens.text(index), "in" | "when" | "and" | "or")
            }
            Some(Kind::Symbol) => match tokens.symbol(index) {
                b';' | b',' | b')' | b']' | b'}' => true,
                b'=' => !tokens.is_pair(index, [b'='; 2]),
                b'&' | b'|' => tokens.is_pair(index, [tokens.symbol(index); 2]),
                b':' => is_java || self.owner().in_pattern,
                b'[' => is_java,
                b'-' => is_java && tokens.is_arrow(index),
                b'{' => !is_java && self.in_type(),
                b'?' => self.is_pattern_name(index - 1),
                _ => false,
            },
            _ => false,
        }
    }

    /// `x is Foo foo ?` の `foo` か。
    fn is_pattern_name(&self, name: usize) -> bool {
        (name.saturating_sub(MAX_STEPS / 10)..name)
            .rev()
            .take_while(|index| {
                self.tokens.kind(*index) == Some(Kind::Name)
                    || matches!(self.tokens.symbol(*index), b'.' | b'<' | b'>' | b',')
            })
            .any(|index| matches!(self.tokens.text(index), "is" | "instanceof"))
    }

    // ---- 変数

    /// `start` から始まる `型 名前` が、パターンの変数か。
    fn is_pattern(&self, start: usize) -> bool {
        let tokens = self.tokens;
        let word = |index: usize| {
            start.checked_sub(index).map_or("", |index| {
                if tokens.kind(index) == Some(Kind::Name) {
                    tokens.text(index)
                } else {
                    ""
                }
            })
        };
        let marks = |word: &str| {
            matches!(
                word,
                "is" | "not" | "and" | "or" | "out" | "case" | "instanceof"
            )
        };
        marks(word(1))
            || word(1) == "final" && marks(word(2))
            || self.owner().in_pattern
            || self.frame().kind == FrameKind::Switch
            || matches!(
                self.frame().kind,
                FrameKind::Group {
                    is_header: false,
                    ..
                }
            )
    }

    fn pattern_variable(&mut self, name: usize) {
        let frame = self.frame();
        let end = frame.scope.end;
        let (is_header, leaks) = match frame.kind {
            FrameKind::Group { is_header, leaks } => (is_header, leaks),
            _ => (false, false),
        };
        let owner = frame.owner;
        let declaration = self.declare_until(name, DeclarationKind::Variable, end);
        let is_java = self.is_java();
        let owner = &mut self.frames[owner];
        if owner.in_pattern || owner.kind == FrameKind::Switch {
            owner.in_arm.push(declaration);
        } else if is_header || leaks {
            // 見える範囲は、括弧に入ったときに決めてある。
        } else if is_java || matches!(owner.kind, FrameKind::Type { .. }) {
            owner.in_statement.push(declaration);
        }
    }

    /// C# のクエリの `from x in`・`join y in`・`let z =`・`into g`。
    fn query_variable(&mut self, keyword: usize) -> Option<usize> {
        let tokens = self.tokens;
        let mut name = keyword + 1;
        let is_sign = |index: usize| match tokens.text(keyword) {
            "let" => tokens.is_assignment(index),
            "into" => index > keyword + 1,
            _ => tokens.is_word(index, "in"),
        };
        if !is_sign(name + 1) {
            name = tokens.after_type(name)?;
        }
        if !tokens.is_free(name) || tokens.leads_line(name) || !is_sign(name + 1) {
            return None;
        }
        let end = self.frame().scope.end;
        let is_group = matches!(self.frame().kind, FrameKind::Group { .. });
        if is_group {
            let close = tokens.start(self.frame().close);
            self.declare_until(name, DeclarationKind::Variable, close.min(end));
        } else {
            let declaration = self.declare_until(name, DeclarationKind::Variable, end);
            self.frame_mut().in_statement.push(declaration);
        }
        Some(name + 1)
    }

    /// `is { Length: 1 } name`・`is Point(1, 2) name`。
    fn designation(&mut self, start: usize) {
        let tokens = self.tokens;
        let mut index = start;
        if tokens.is_word(index, "not") {
            index += 1;
        }
        index = tokens.after_type(index).unwrap_or(index);
        let mut has_pattern = false;
        while matches!(tokens.symbol(index), b'(' | b'{' | b'[') && index < start + MAX_STEPS {
            index = tokens.after(index);
            has_pattern = true;
        }
        if has_pattern
            && tokens.is_free(index)
            && !tokens.leads_line(index)
            && !matches!(tokens.text(index), "and" | "or" | "when")
        {
            self.pattern_variable(index);
        }
    }

    /// `var (a, (b, c))`。
    fn curly_destructure(&mut self, open: usize) -> usize {
        let tokens = self.tokens;
        let is_pattern = self.is_pattern(open - 1);
        for index in open + 1..tokens.close(open) {
            let is_first = tokens.is(index - 1, "(") || tokens.is(index - 1, ",");
            if !is_first || !tokens.is_free(index) {
                continue;
            }
            if is_pattern {
                self.pattern_variable(index);
            } else {
                self.variable(index, DeclarationKind::Variable);
            }
        }
        self.frame_mut().declaring = None;
        tokens.after(open)
    }

    // ---- 式と文

    /// `(`。ラムダの引数か、C# の組の型なら、中を読み終える。
    pub(super) fn curly_parenthesis(&mut self, open: usize) -> Option<usize> {
        let tokens = self.tokens;
        let after = tokens.after(open);
        if after == tokens.close(open) {
            return None;
        }
        let is_condition = self.frame().kind == FrameKind::Switch || self.frame().in_pattern;
        if tokens.is_arrow(after) && self.body_arrow != Some(after) && !is_condition {
            let end = self.lambda_end(after + 2);
            self.parameters(open, Parameters::Lambda, end);
            return Some(after + 2);
        }
        // `(int Start, int End)? range`
        let after = tokens.after_type_suffix(after);
        let is_tuple = !self.is_java()
            && self.header.is_none()
            && tokens.is_free(after)
            && !tokens.leads_line(after)
            && self.has_comma(open);
        if is_tuple {
            // `(int, string) Read()`
            let next = self.typed_name(open, after);
            return (next > after).then_some(next);
        }
        None
    }

    fn has_comma(&self, open: usize) -> bool {
        let limit = self.tokens.close(open).min(open + MAX_STEPS);
        let mut index = open + 1;
        while index < limit {
            if self.tokens.is(index, ",") {
                return true;
            }
            index = self.tokens.after(index);
        }
        false
    }

    /// `x => ...`・`x -> ...`。
    fn single_parameter_lambda(&mut self, name: usize) -> Option<usize> {
        let tokens = self.tokens;
        let arrow = name + 1;
        let is_accessor = matches!(tokens.text(name), "get" | "set" | "init" | "add" | "remove")
            && (self.frame().kind == FrameKind::Code
                && (tokens.leads_line(name) || name > 0 && !tokens.is(name - 1, "=")));
        if !tokens.is_arrow(arrow)
            || self.body_arrow == Some(arrow)
            || self.frame().kind == FrameKind::Switch
            || self.frame().in_pattern
            || is_accessor
        {
            return None;
        }
        if tokens.is_free(name) {
            let end = self.lambda_end(arrow + 2);
            self.declare_until(name, DeclarationKind::Variable, end);
        }
        Some(arrow + 2)
    }

    /// `new Type(...) { ... }`。
    fn creation(&mut self, keyword: usize) -> usize {
        let tokens = self.tokens;
        let Some(after) = tokens.after_type(keyword + 1) else {
            return keyword + 1;
        };
        if !self.is_java() && tokens.is_free(after) && !tokens.leads_line(after) {
            // 継承したメンバーを隠す修飾子（`public new int Size`）。
            return keyword + 1;
        }
        if self.is_java() && tokens.is(after, "(") {
            let block = tokens.after(after);
            if tokens.is(block, "{") {
                let kind = FrameKind::Type {
                    name: None,
                    is_enum: false,
                };
                self.bodies.insert(block, kind);
            }
        }
        after
    }

    /// `case`・`default`。前の場合の変数は、ここまで見える。
    fn case(&mut self, index: usize) {
        let tokens = self.tokens;
        let is_label = if tokens.is_word(index, "case") {
            index == 0 || !tokens.is_word(index - 1, "goto")
        } else {
            tokens.is(index + 1, ":") || tokens.is_arrow(index + 1)
        };
        if !is_label || self.frame().kind != FrameKind::Code {
            return;
        }
        let end = tokens.start(index);
        let frame = self.frame_mut();
        frame.in_pattern = true;
        let arm = std::mem::take(&mut frame.in_arm);
        self.end_scopes(&arm, end);
    }

    /// `for (...)` などの、後ろの本体でも使う名前を宣言する括弧。
    fn curly_header(&mut self, keyword: usize) {
        let tokens = self.tokens;
        let open = keyword + 1;
        let is_java = self.is_java();
        let mut leaks = false;
        if tokens.is_word(keyword, "if") {
            // C# では、条件で宣言した名前は、囲むブロックの終わりまで使える。
            if !is_java {
                return;
            }
            let limit = tokens.close(open).min(open + MAX_STEPS);
            leaks = (open..limit).any(|index| tokens.is(index, "!") && !tokens.is(index + 1, "="));
        }
        let after = tokens.after(open);
        let end = if leaks {
            self.frame().scope.end
        } else if tokens.is(after, "{") {
            self.block_scope(after).end
        } else {
            self.statement_end(after)
        };
        self.header = Some((end, leaks));
    }

    /// 引数の名前の番号。
    pub(super) fn curly_parameter(
        &self,
        start: usize,
        close: usize,
        style: Parameters,
    ) -> Option<usize> {
        let tokens = self.tokens;
        let mut index = start;
        while index < close {
            let is_annotation = tokens.kind(index) == Some(Kind::Annotation);
            let is_modifier = matches!(
                tokens.text(index),
                "final" | "ref" | "out" | "in" | "this" | "params" | "scoped" | "readonly"
            );
            if is_annotation && tokens.is(index + 1, "(") {
                index = tokens.after(index + 1);
            } else if is_annotation || is_modifier {
                index += 1;
            } else if tokens.is(index, "[") {
                index = tokens.after(index);
            } else {
                break;
            }
        }
        let is_last = |name: usize| name + 1 >= close || tokens.is(name + 1, ",");
        if style == Parameters::Lambda && tokens.is_free(index) && is_last(index) {
            return (index < close).then_some(index);
        }
        let name = if tokens.is(index, "(") {
            tokens.after_type_suffix(tokens.after(index))
        } else {
            tokens.after_type(index)?
        };
        (name < close && tokens.is_free(name)).then_some(name)
    }

    /// 文の `using (...)`・`using var` でなく、名前空間の `using` か。
    fn is_using_directive(&self, keyword: usize) -> bool {
        let tokens = self.tokens;
        let mut start = keyword + 1;
        if tokens.is_word(start, "static") {
            start += 1;
        }
        let end = self.path_end(start);
        end > start
            && (tokens.is(end, ";")
                || end >= tokens.len()
                || tokens.leads_line(end)
                || end == start + 1 && tokens.is_assignment(end))
    }
}

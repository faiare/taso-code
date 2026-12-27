//! Java と C# の宣言。どちらも `型 名前` の並びで宣言する。

use super::{AssistLanguage, Body, FrameKind, FunctionName, Group, Kind, MAX_STEPS, Reader, Until};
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
                return open.map_or(next, |open| self.function(open, None));
            }
            "this" if !is_java && self.in_type() && tokens.is(next, "[") => {
                return self.function(next, None);
            }
            "from" | "join" | "let" | "into" if !is_java => {
                if let Some(next) = self.query_variable(index) {
                    return next;
                }
            }
            "var" if !is_java && tokens.is(next, "(") => {
                return self.destructure(next);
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
            let name = FunctionName {
                index,
                start: index,
                is_callable: false,
                type_parameters: None,
            };
            return self.function(next, Some(name));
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
        let function = FunctionName {
            index: name,
            start: angle,
            is_callable: name != start,
            type_parameters: Some(angle),
        };
        self.function(name + 1, Some(function))
    }

    /// `delegate int Name(int x);` か、`delegate (int x) { ... }`。
    fn delegate(&mut self, keyword: usize) -> usize {
        let tokens = self.tokens;
        let next = keyword + 1;
        if tokens.is(next, "(") {
            return self.function(next, None);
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
            if !self.in_type() && matches!(self.body(tokens.after(open), false), Body::None) {
                return first;
            }
            let function = FunctionName {
                index: name,
                start,
                is_callable,
                type_parameters: after_angle.map(|_| name + 1),
            };
            return self.function(open, Some(function));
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
    pub(super) fn is_pattern(&self, start: usize) -> bool {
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
            || matches!(self.frame().kind, FrameKind::Group(Group::Plain))
    }

    pub(super) fn pattern_variable(&mut self, name: usize) {
        let frame = self.frame();
        let end = frame.scope.end;
        let is_settled = matches!(frame.kind, FrameKind::Group(Group::Header | Group::Leaking));
        let owner = frame.owner;
        let declaration = self.declare_until(name, DeclarationKind::Variable, end);
        let is_java = self.is_java();
        let owner = &mut self.frames[owner];
        if owner.in_pattern || owner.kind == FrameKind::Switch {
            owner.unsettled.push((declaration, Until::ArmEnd));
        } else if is_settled {
            // 見える範囲は、括弧に入ったときに決めてある。
        } else if is_java || matches!(owner.kind, FrameKind::Type { .. }) {
            owner.unsettled.push((declaration, Until::StatementEnd));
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
        let is_group = matches!(self.frame().kind, FrameKind::Group(_));
        if is_group {
            let close = tokens.start(self.frame().close);
            self.declare_until(name, DeclarationKind::Variable, close.min(end));
        } else {
            let declaration = self.declare_until(name, DeclarationKind::Variable, end);
            self.frame_mut()
                .unsettled
                .push((declaration, Until::StatementEnd));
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
            let end = self.body_end(after + 2, true);
            self.parameters(open, DeclarationKind::Variable, end);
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
            let end = self.body_end(arrow + 2, true);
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
                self.bodies.insert(block, FrameKind::ANONYMOUS);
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
        self.frame_mut().in_pattern = true;
        self.resolve(Until::ArmEnd, tokens.start(index));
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
        } else {
            self.body_end(after, false)
        };
        let group = if leaks { Group::Leaking } else { Group::Header };
        self.header = Some((end, group));
    }

    /// 引数の名前の番号。
    pub(super) fn curly_parameter(
        &self,
        start: usize,
        close: usize,
        is_lambda: bool,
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
        if is_lambda && tokens.is_free(index) && is_last(index) {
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

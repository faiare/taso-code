//! 字句の列を 1 度だけなめて、宣言と見える範囲を読む。
//!
//! 括弧の入れ子は `Frame` の積み重ねで持つ（再帰しないので、深い入れ子でもスタックがあふれない）。
//! 先を見る処理には、必ず長さの上限を付ける。

mod curly;
mod kotlin;

use std::collections::HashMap;
use std::ops::Range;

use super::super::AssistLanguage;
use super::tokens::{Kind, Tokens};
use super::{Declaration, DeclarationKind, Import, Outline};

/// 文や式の終わりなどを探すときに、見る字句の数の上限（括弧の中は数えない）。
const MAX_STEPS: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FrameKind {
    Top,
    Namespace,
    /// 型の本体。`name` は型の名前の番号。
    Type {
        name: Option<usize>,
        is_enum: bool,
    },
    Code,
    /// 矢印の前がラムダの引数でなく、場合分けの条件になる本体（C# の `switch` 式と、Kotlin の `when`）。
    Switch,
    /// `(...)`・`[...]`・文字列の中の式。
    Group {
        /// `for (...)` のように、中で宣言した名前を、後ろの本体で使うか。
        is_header: bool,
        /// パターンの変数を、囲むブロックの終わりまで使えるか（Java の `if (!(x instanceof A a))`）。
        leaks: bool,
    },
}

struct Frame {
    kind: FrameKind,
    close: usize,
    resume: usize,
    /// 括弧でない、いちばん内側の `Frame` の位置。
    owner: usize,
    /// この中の宣言が見える範囲。
    scope: Range<usize>,
    /// 列挙の値の並びの中か。
    in_entries: bool,
    expects_entry: bool,
    /// `case` の条件の中か。
    in_pattern: bool,
    /// `int a = 1, b` のように、`,` の後に続けて宣言できるもの。
    declaring: Option<DeclarationKind>,
    /// 初期化の式が終わってから見える宣言。
    unsettled: Vec<usize>,
    /// 文の終わりまで見える宣言。
    in_statement: Vec<usize>,
    /// 次の `case` か、`switch` 式の次の場合まで見える宣言。
    in_arm: Vec<usize>,
}

/// 宣言の後に続く本体。
#[derive(Clone, Copy, Debug)]
enum Body {
    /// 本体がない。
    None,
    /// `{` の番号。
    Block(usize),
    /// 式の本体の前の、`=` か矢印の番号。
    Expression(usize),
}

/// 引数の並びの読み方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Parameters {
    Function,
    /// 型を省ける。
    Lambda,
    /// Java・C# のレコード。引数がプロパティになる。
    Record,
    /// Kotlin の主コンストラクター。`val` か `var` の付いた引数がプロパティになる。
    KotlinClass,
}

/// 関数の宣言の、読み終えた所。
struct Function {
    /// 宣言の始まり。型引数は、ここから見える。
    start: usize,
    name: Option<usize>,
    /// 修飾せずに呼べるか。
    is_callable: bool,
    /// 名前の前（Java・Kotlin）か後（C#）の `<`。
    type_parameters: Option<usize>,
    /// 引数の `(` か `[`。
    open: usize,
    body: Body,
}

pub fn read(tokens: &Tokens) -> Outline {
    let mut reader = Reader {
        tokens,
        outline: Outline::default(),
        frames: vec![Frame {
            kind: FrameKind::Top,
            close: tokens.len(),
            resume: tokens.len(),
            owner: 0,
            scope: 0..tokens.source.len(),
            in_entries: false,
            expects_entry: false,
            in_pattern: false,
            declaring: None,
            unsettled: Vec::new(),
            in_statement: Vec::new(),
            in_arm: Vec::new(),
        }],
        bodies: HashMap::new(),
        header: None,
        body_arrow: None,
        import_frame: None,
    };
    reader.outline.import_position = reader.first_import_position();
    reader.run();
    let mut outline = reader.outline;
    outline
        .declarations
        .sort_by_key(|declaration| declaration.range.start);
    outline
}

struct Reader<'a> {
    tokens: &'a Tokens<'a>,
    outline: Outline,
    frames: Vec<Frame>,
    /// 先に種類の決まった `{`。
    bodies: HashMap<usize, FrameKind>,
    /// 次の `(` の中で宣言した名前が見える範囲の終わりと、パターンの変数が外でも見えるか。
    header: Option<(usize, bool)>,
    /// 関数の本体の始まりの矢印。ラムダの矢印と取り違えない。
    body_arrow: Option<usize>,
    /// `import` を足す位置を決めた `Frame` の、始まりの位置。
    import_frame: Option<usize>,
}

impl Reader<'_> {
    fn run(&mut self) {
        let mut index = 0;
        loop {
            let frame = self.frame();
            if index >= frame.close {
                if self.frames.len() == 1 {
                    self.leave(index);
                    return;
                }
                index = index.max(frame.resume);
                self.leave(index);
                continue;
            }
            if self.tokens.language == AssistLanguage::Kotlin && self.starts_kotlin_line(index) {
                let start = self
                    .next_line(index - 1)
                    .unwrap_or(self.tokens.start(index));
                self.settle(start);
            }
            index = self.step(index).max(index + 1);
        }
    }

    fn step(&mut self, index: usize) -> usize {
        match self.tokens.kind(index) {
            Some(Kind::Name) if self.tokens.follows_dot(index) => index + 1,
            Some(Kind::Name) => {
                if let Some(next) = self.enum_member(index) {
                    return next;
                }
                match self.tokens.language {
                    AssistLanguage::Kotlin => self.kotlin_word(index),
                    _ => self.curly_word(index),
                }
            }
            Some(Kind::Symbol) => self.symbol(index),
            Some(Kind::HoleStart) => {
                self.enter_group(index);
                index + 1
            }
            Some(Kind::Annotation) if self.tokens.text(index) == "@interface" => {
                self.type_declaration(index, index + 1, false)
            }
            _ => index + 1,
        }
    }

    fn symbol(&mut self, index: usize) -> usize {
        match self.tokens.symbol(index) {
            b'{' => self.enter_block(index),
            b'(' => {
                if self.tokens.language != AssistLanguage::Kotlin
                    && let Some(next) = self.curly_parenthesis(index)
                {
                    return next;
                }
                self.enter_group(index);
            }
            b'[' => self.enter_group(index),
            b';' => {
                let end = self.tokens.end(index);
                self.settle(end);
                self.frame_mut().in_entries = false;
            }
            b',' => return self.comma(index),
            b':' => self.frame_mut().in_pattern = false,
            b'<' if self.tokens.language == AssistLanguage::Java => {
                return self.java_generic_method(index);
            }
            b'-' | b'=' if self.tokens.is_arrow(index) => {
                self.frame_mut().in_pattern = false;
                return index + 2;
            }
            _ => {}
        }
        index + 1
    }

    fn comma(&mut self, index: usize) -> usize {
        let end = self.tokens.end(index);
        let start = self.tokens.start(index);
        let frame = self.frame_mut();
        frame.expects_entry = frame.in_entries;
        let unsettled = std::mem::take(&mut frame.unsettled);
        let arm = if frame.kind == FrameKind::Switch {
            std::mem::take(&mut frame.in_arm)
        } else {
            Vec::new()
        };
        let declaring = frame.declaring;
        self.start_scopes(&unsettled, end);
        self.end_scopes(&arm, start);
        if let Some(kind) = declaring
            && self.tokens.is_free(index + 1)
            && self.ends_declarator(index + 2)
        {
            self.variable(index + 1, kind);
            return index + 2;
        }
        index + 1
    }

    // ---- 括弧の入れ子

    fn frame(&self) -> &Frame {
        &self.frames[self.frames.len() - 1]
    }

    fn frame_mut(&mut self) -> &mut Frame {
        let last = self.frames.len() - 1;
        &mut self.frames[last]
    }

    fn owner(&self) -> &Frame {
        &self.frames[self.frame().owner]
    }

    fn enter(&mut self, index: usize, kind: FrameKind, scope: Range<usize>) {
        let is_group = matches!(kind, FrameKind::Group { .. });
        let owner = if is_group {
            self.frame().owner
        } else {
            self.frames.len()
        };
        let in_entries = matches!(kind, FrameKind::Type { is_enum: true, .. });
        self.frames.push(Frame {
            kind,
            close: self.tokens.close(index),
            resume: self.tokens.resume(index),
            owner,
            scope,
            in_entries,
            expects_entry: in_entries,
            in_pattern: false,
            declaring: None,
            unsettled: Vec::new(),
            in_statement: Vec::new(),
            in_arm: Vec::new(),
        });
    }

    fn enter_group(&mut self, index: usize) {
        let header = self.header.take();
        let parent = self.frame();
        let mut scope = self.tokens.end(index)..parent.scope.end;
        let mut kind = match parent.kind {
            // `if ((x instanceof A a) && ...)`
            kind @ FrameKind::Group { .. } => kind,
            _ => FrameKind::Group {
                is_header: false,
                leaks: false,
            },
        };
        if let Some((end, leaks)) = header {
            scope.end = end;
            kind = FrameKind::Group {
                is_header: true,
                leaks,
            };
        }
        self.enter(index, kind, scope);
    }

    fn enter_block(&mut self, index: usize) {
        let kind = self.bodies.remove(&index).unwrap_or_else(|| {
            if self.frame().in_entries {
                // 列挙の値ごとの本体。
                FrameKind::Type {
                    name: None,
                    is_enum: false,
                }
            } else if self.tokens.language == AssistLanguage::CSharp
                && index > 0
                && self.tokens.is_word(index - 1, "switch")
            {
                FrameKind::Switch
            } else {
                FrameKind::Code
            }
        });
        let mut scope = self.block_scope(index);
        let is_companion = matches!(kind, FrameKind::Type { .. }) && self.is_companion(index);
        if is_companion && matches!(self.frame().kind, FrameKind::Type { .. }) {
            // 伴走オブジェクトのメンバーは、外側の型の中でも修飾せずに使える。
            scope = self.frame().scope.clone();
        }
        self.enter(index, kind, scope);
        if self.tokens.language == AssistLanguage::Kotlin && kind == FrameKind::Code {
            self.kotlin_lambda(index);
        }
    }

    /// `{` の中身の範囲。
    fn block_scope(&self, open: usize) -> Range<usize> {
        let start = self.tokens.end(open);
        start..self.tokens.start(self.tokens.close(open)).max(start)
    }

    fn leave(&mut self, index: usize) {
        let end = self.frame().scope.end;
        let close = self.frame().close;
        let start = if matches!(self.frame().kind, FrameKind::Group { .. }) {
            // `for (var x in items)` の `x` は、括弧の後から見える。
            self.tokens.start(close).min(end)
        } else {
            index
                .min(close)
                .checked_sub(1)
                .and_then(|last| self.next_line(last))
                .map_or(end, |line| line.min(end))
        };
        self.settle(start);
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    // ---- 宣言

    fn declare(
        &mut self,
        name: usize,
        kind: DeclarationKind,
        scope: Range<usize>,
        takes_arguments: bool,
    ) -> usize {
        self.outline.declarations.push(Declaration {
            name: self.tokens.text(name).to_owned(),
            range: self.tokens.start(name)..self.tokens.end(name),
            kind,
            scope: scope.start..scope.end.max(scope.start),
            takes_arguments,
        });
        self.outline.declarations.len() - 1
    }

    /// 名前の後から `end` まで見える宣言。
    fn declare_until(&mut self, name: usize, kind: DeclarationKind, end: usize) -> usize {
        let start = self.tokens.end(name);
        self.declare(name, kind, start..end, false)
    }

    /// フィールドかローカル変数。
    fn variable(&mut self, name: usize, kind: DeclarationKind) {
        let scope = self.frame().scope.clone();
        if kind == DeclarationKind::Property {
            self.declare(name, kind, scope, false);
        } else {
            let declaration = self.declare_until(name, kind, scope.end);
            self.frame_mut().unsettled.push(declaration);
        }
        let can_continue = !matches!(
            self.frame().kind,
            FrameKind::Group {
                is_header: false,
                ..
            } | FrameKind::Switch
        );
        self.frame_mut().declaring = can_continue.then_some(kind);
    }

    /// 文が終わった。`start` は、次の文の始まり。
    fn settle(&mut self, start: usize) {
        let frame = self.frame_mut();
        frame.declaring = None;
        let unsettled = std::mem::take(&mut frame.unsettled);
        let in_statement = std::mem::take(&mut frame.in_statement);
        self.start_scopes(&unsettled, start);
        self.end_scopes(&in_statement, start);
    }

    fn start_scopes(&mut self, declarations: &[usize], start: usize) {
        for index in declarations {
            let scope = &mut self.outline.declarations[*index].scope;
            scope.start = start.clamp(scope.start, scope.end);
        }
    }

    fn end_scopes(&mut self, declarations: &[usize], end: usize) {
        for index in declarations {
            let scope = &mut self.outline.declarations[*index].scope;
            scope.end = end.clamp(scope.start, scope.end);
        }
    }

    /// `<T, R : Any>` の型引数。
    fn type_parameters(&mut self, open: usize, scope: &Range<usize>) {
        let Some(after) = self.tokens.after_angle(open) else {
            return;
        };
        let mut index = open + 1;
        // 上限（`T extends Comparable<T>`）の中か。
        let mut is_bound = false;
        while index + 1 < after {
            let next = self.tokens.symbol(index + 1);
            if self.tokens.is(index, ",") {
                is_bound = false;
            } else if self.tokens.is(index, ":") || self.tokens.is_word(index, "extends") {
                is_bound = true;
            } else if !is_bound
                && self.tokens.is_free(index)
                && (matches!(next, b',' | b':' | b'>') || self.tokens.is_word(index + 1, "extends"))
            {
                self.declare(index, DeclarationKind::TypeParameter, scope.clone(), false);
            }
            index = match self.tokens.after_angle(index) {
                Some(after) => after,
                None => self.tokens.after(index),
            };
        }
    }

    /// `open` の括弧の中の引数。`end` まで見える。
    fn parameters(&mut self, open: usize, style: Parameters, end: usize) {
        let close = self.tokens.close(open);
        let mut index = open + 1;
        while index < close {
            let parameter = if self.tokens.language == AssistLanguage::Kotlin {
                self.kotlin_parameter(index, close)
            } else {
                self.curly_parameter(index, close, style)
                    .map(|name| (name, false))
            };
            if let Some((name, is_property)) = parameter {
                let kind = match style {
                    Parameters::Record => DeclarationKind::Property,
                    Parameters::KotlinClass if is_property => DeclarationKind::Property,
                    Parameters::Lambda => DeclarationKind::Variable,
                    _ => DeclarationKind::Parameter,
                };
                self.declare_until(name, kind, end);
                index = name + 1;
            }
            // 次の `,` まで。既定値と型の中は読まない。
            while index < close && !self.tokens.is(index, ",") {
                index = match self.tokens.after_angle(index) {
                    Some(after) => after,
                    None => self.tokens.after(index),
                };
            }
            index += 1;
        }
    }

    fn function(&mut self, function: &Function) -> usize {
        let tokens = self.tokens;
        let open = function.open;
        let end = match function.body {
            Body::Block(block) => self.block_scope(block).end,
            Body::Expression(sign) => {
                let is_arrow = tokens.is_arrow(sign);
                self.body_arrow = is_arrow.then_some(sign);
                self.statement_end(sign + 1 + usize::from(is_arrow))
            }
            Body::None => tokens.end(tokens.close(open)),
        };
        if let Some(name) = function.name {
            let frame = self.frame().scope.clone();
            let is_local = matches!(self.frame().kind, FrameKind::Code | FrameKind::Switch);
            let scope = if !function.is_callable {
                tokens.end(name)..tokens.end(name)
            } else if is_local && tokens.language != AssistLanguage::CSharp {
                tokens.end(name)..frame.end
            } else {
                frame
            };
            let takes_arguments = tokens.close(open) > open + 1;
            self.declare(name, DeclarationKind::Function, scope, takes_arguments);
        }
        if let Some(angle) = function.type_parameters {
            self.type_parameters(angle, &(tokens.start(function.start)..end));
        }
        self.parameters(open, Parameters::Function, end);
        self.frame_mut().declaring = None;
        tokens.after(open)
    }

    /// 型の宣言。`keyword` は `class` などの語、`name` は名前の番号。
    fn type_declaration(&mut self, keyword: usize, name: usize, is_record: bool) -> usize {
        let tokens = self.tokens;
        if !tokens.is_free(name) || tokens.leads_line(name) {
            return keyword + 1;
        }
        let mut index = name + 1;
        let angle = tokens.after_angle(index).map(|after| {
            let angle = index;
            index = after;
            angle
        });
        let is_kotlin = tokens.language == AssistLanguage::Kotlin;
        if is_kotlin {
            index = self.after_constructor_modifiers(index);
        }
        let open = tokens.is(index, "(").then_some(index);
        let next = open.map_or(index, |open| tokens.after(open));
        let body = self.type_body(next);
        let end = match body {
            Body::Block(block) => {
                let is_enum = tokens.is_word(keyword, "enum")
                    || is_kotlin && keyword > 0 && tokens.is_word(keyword - 1, "enum");
                self.bodies.insert(
                    block,
                    FrameKind::Type {
                        name: Some(name),
                        is_enum,
                    },
                );
                self.block_scope(block).end
            }
            Body::None | Body::Expression(_) => tokens.end(next - 1),
        };
        let mut scope = self.frame().scope.clone();
        if matches!(
            self.frame().kind,
            FrameKind::Code | FrameKind::Switch | FrameKind::Group { .. }
        ) {
            scope.start = tokens.end(name);
        }
        self.declare(name, DeclarationKind::Type, scope, false);
        if let Some(angle) = angle {
            self.type_parameters(angle, &(tokens.end(name)..end));
        }
        if let Some(open) = open {
            let style = if is_kotlin {
                Parameters::KotlinClass
            } else if is_record {
                Parameters::Record
            } else {
                Parameters::Function
            };
            self.parameters(open, style, end);
        }
        self.frame_mut().declaring = None;
        next
    }

    /// 型の名前と引数の後から、本体を探す。
    fn type_body(&self, start: usize) -> Body {
        let tokens = self.tokens;
        let limit = self.frame().close.min(start + MAX_STEPS);
        let mut index = start;
        while index < limit {
            if tokens.is(index, "{") {
                return Body::Block(index);
            }
            let is_next = tokens.is(index, ";")
                || tokens.closes(index)
                || tokens.is_assignment(index)
                || if tokens.language == AssistLanguage::Kotlin {
                    self.starts_kotlin_line(index) && !tokens.is_word(index, "where")
                } else {
                    tokens.leads_line(index)
                        && (tokens.kind(index) == Some(Kind::Annotation)
                            || tokens.is_reserved(index)
                                && !matches!(tokens.text(index), "extends" | "implements"))
                };
            if is_next {
                break;
            }
            index = tokens.after(index);
        }
        Body::None
    }

    /// 列挙の値の並びの中なら、値を読む。
    fn enum_member(&mut self, index: usize) -> Option<usize> {
        let frame = self.frame();
        if !frame.in_entries {
            return None;
        }
        if frame.expects_entry && self.tokens.is_free(index) {
            let scope = frame.scope.clone();
            self.declare(index, DeclarationKind::EnumMember, scope, false);
            self.frame_mut().expects_entry = false;
            return Some(index + 1);
        }
        // C# の `Green = Red + 1`。ほかは、`;` を忘れたメンバー。
        if self.tokens.language != AssistLanguage::CSharp {
            self.frame_mut().in_entries = false;
        }
        None
    }

    // ---- 文と式の終わり

    /// `last` の後の、次の行の始まり。後ろに改行がなければ `None`。
    fn next_line(&self, last: usize) -> Option<usize> {
        let start = self.tokens.end(last);
        let end = self.tokens.start(last + 1);
        let gap = self.tokens.source.get(start..end)?;
        Some(start + gap.find('\n')? + 1)
    }

    /// `last` の行の終わり。後ろに改行がなければ `None`。
    fn line_end(&self, last: usize) -> Option<usize> {
        Some(self.next_line(last)? - 1)
    }

    /// `start` から始まる文の終わりの位置。
    fn statement_end(&self, start: usize) -> usize {
        self.end_after(start, false)
    }

    /// `start` から始まるラムダの本体の終わりの位置。
    fn lambda_end(&self, start: usize) -> usize {
        if self.tokens.is(start, "{") {
            self.block_scope(start).end
        } else {
            self.end_after(start, true)
        }
    }

    fn end_after(&self, start: usize, at_comma: bool) -> usize {
        let tokens = self.tokens;
        let is_kotlin = tokens.language == AssistLanguage::Kotlin;
        let limit = self.frame().close.min(start + MAX_STEPS);
        let mut index = start;
        while index < limit {
            if tokens.is(index, ";") || at_comma && tokens.is(index, ",") {
                return tokens.start(index);
            }
            if tokens.closes(index) || is_kotlin && index > start && self.starts_kotlin_line(index)
            {
                break;
            }
            let is_block = tokens.is(index, "{");
            index = match tokens.after_angle(index) {
                Some(after) => after,
                None => tokens.after(index),
            };
            if is_block && !is_kotlin && !self.continues_after_block(index) {
                return tokens.end(index - 1);
            }
        }
        // Kotlin では、改行で文が終わる。
        let line = (is_kotlin && index > start)
            .then(|| self.line_end(index - 1))
            .flatten();
        line.unwrap_or(tokens.start(index))
    }

    /// `}` の後に、同じ文が続くか。
    fn continues_after_block(&self, index: usize) -> bool {
        match self.tokens.kind(index) {
            Some(Kind::Name) => matches!(
                self.tokens.text(index),
                "else" | "catch" | "finally" | "while" | "when" | "is" | "as" | "and" | "or"
            ),
            Some(Kind::Symbol) => !matches!(self.tokens.symbol(index), b'{' | b'}' | b'@'),
            Some(Kind::HoleEnd) => true,
            _ => false,
        }
    }

    // ---- `package`・`import`

    /// `import` がまだないときに、足す位置。
    fn first_import_position(&self) -> usize {
        let tokens = self.tokens;
        match tokens.language {
            AssistLanguage::Java => 0,
            AssistLanguage::CSharp => {
                // `#nullable enable` などの後。
                let directive = tokens
                    .skipped
                    .iter()
                    .take_while(|range| range.start < tokens.start(0))
                    .filter(|range| tokens.source[range.start..].starts_with('#'))
                    .last();
                directive.map_or(0, |range| self.line_after(range.end))
            }
            AssistLanguage::Kotlin => {
                // `@file:JvmName("Main")` の後。
                let mut index = 0;
                let mut position = 0;
                while tokens.text(index).starts_with("@file") {
                    index += 1;
                    if tokens.is(index, ":") {
                        index += 1;
                    }
                    if tokens.opens(index) {
                        index = tokens.after(index);
                    }
                    position = self.line_after(tokens.end(index - 1));
                }
                position
            }
        }
    }

    /// `offset` の次の行の始まり。
    fn line_after(&self, offset: usize) -> usize {
        let rest = self.tokens.source.get(offset..).unwrap_or_default();
        rest.find('\n')
            .map_or(self.tokens.source.len(), |line| offset + line + 1)
    }

    /// `after` の手前で終わった `import` の後に、次の `import` を足す位置。
    fn position_after(&self, after: usize) -> usize {
        let shares_line = after < self.tokens.len() && !self.tokens.leads_line(after);
        if shares_line {
            // 同じ行に、後ろの文がある。
            let start = self.tokens.start(after);
            let line = self.tokens.source[..start].rfind('\n');
            line.map_or(0, |line| line + 1)
        } else {
            self.line_after(self.tokens.end(after.saturating_sub(1)))
        }
    }

    /// `start` から、同じ行に続く `a.b.c` の後の番号。
    fn path_end(&self, start: usize) -> usize {
        let tokens = self.tokens;
        let mut index = start;
        loop {
            let expects_name = index == start || tokens.follows_dot(index);
            let fits = if expects_name {
                tokens.kind(index) == Some(Kind::Name) || tokens.is(index, "*")
            } else {
                tokens.is(index, ".") || tokens.is(index, "::")
            };
            if !fits || index > start && tokens.leads_line(index) {
                return index;
            }
            index += 1;
        }
    }

    fn path(&self, range: Range<usize>) -> String {
        let path: String = range.map(|index| self.tokens.text(index)).collect();
        path.trim_end_matches('.').to_owned()
    }

    fn package(&mut self, keyword: usize) -> usize {
        let start = keyword + 1;
        if self.tokens.leads_line(start) {
            return start;
        }
        let end = self.path_end(start);
        let path = self.path(start..end);
        if path.is_empty() {
            return start;
        }
        self.outline.package.get_or_insert(path);
        let is_file_scoped = self.tokens.is(end, ";");
        if self.tokens.language == AssistLanguage::CSharp {
            if self.tokens.is(end, "{") {
                self.bodies.insert(end, FrameKind::Namespace);
            }
        } else if self.outline.imports.is_empty() {
            self.outline.import_position = self.position_after(end + usize::from(is_file_scoped));
        }
        end
    }

    /// `import`・`using` の行。`keyword` はその語。
    fn import(&mut self, keyword: usize) -> usize {
        let tokens = self.tokens;
        let mut start = keyword + 1;
        if tokens.is_word(start, "static") {
            start += 1;
        }
        let mut end = self.path_end(start);
        if end == start || tokens.leads_line(start) {
            return keyword + 1;
        }
        let is_kotlin = tokens.language == AssistLanguage::Kotlin;
        let mut alias = None;
        if is_kotlin && tokens.is_word(end, "as") && !tokens.leads_line(end) {
            alias = Some(end + 1).filter(|alias| tokens.is_free(*alias));
            end += 1 + usize::from(alias.is_some());
        } else if tokens.language == AssistLanguage::CSharp && tokens.is_assignment(end) {
            // `using Names = System.Collections.Generic.List<string>;`
            alias = Some(start).filter(|alias| tokens.is_free(*alias));
            while end < tokens.len() && !tokens.is(end, ";") && !tokens.leads_line(end) {
                end += 1;
            }
        } else {
            let path = self.path(start..end);
            let range = tokens.start(keyword)..tokens.end(end - 1);
            self.outline.imports.push(Import { path, range });
        }
        let has_semicolon = tokens.is(end, ";");
        if has_semicolon {
            if alias.is_none()
                && let Some(import) = self.outline.imports.last_mut()
                && import.range.start == tokens.start(keyword)
            {
                import.range.end = tokens.end(end);
            }
            end += 1;
        }
        if let Some(alias) = alias
            && (!is_kotlin || tokens.text(alias).starts_with(char::is_uppercase))
        {
            let scope = self.frame().scope.clone();
            self.declare(alias, DeclarationKind::Type, scope, false);
        }
        // 名前空間の中の `using` には、同じ所のものだけを続ける。
        let frame = self.frame().scope.start;
        if *self.import_frame.get_or_insert(frame) == frame {
            self.outline.import_position = self.position_after(end);
        }
        end
    }
}

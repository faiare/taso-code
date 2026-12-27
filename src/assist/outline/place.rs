//! カーソルの位置で、何を補えるか。
//!
//! カーソルまでの本文だけを読み、手前へたどって決める。たどる長さには、必ず上限を付ける。

use super::super::AssistLanguage;
use super::Place;
use super::tokens::{Kind, Tokens};
use super::words;

const MAX_BACK: usize = 128;

pub fn place_at(source: &str, offset: usize, language: AssistLanguage) -> Place {
    let mut end = offset.min(source.len());
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    // 打ちかけの語に 1 文字を足して読むと、最後の字句の種類が、そのままカーソルの場所になる。
    let mut prefix = String::with_capacity(end + 1);
    prefix.push_str(&source[..end]);
    prefix.push('a');
    let Some(tokens) = Tokens::read(&prefix, language) else {
        return Place::Nothing;
    };
    let is_skipped = tokens
        .skipped
        .last()
        .is_some_and(|range| range.end == prefix.len());
    match tokens.len().checked_sub(1) {
        Some(last) if !is_skipped && tokens.end(last) == prefix.len() => Finder {
            tokens: &tokens,
            last,
        }
        .place(),
        _ => Place::Nothing,
    }
}

struct Finder<'a> {
    tokens: &'a Tokens<'a>,
    /// 打ちかけの語。
    last: usize,
}

impl Finder<'_> {
    fn place(&self) -> Place {
        let tokens = self.tokens;
        let word = tokens.text(self.last);
        match tokens.kind(self.last) {
            Some(Kind::Annotation) => return self.annotation(word),
            // 閉じていない `` `name ``。
            Some(Kind::Name) if !word.starts_with('`') => {}
            _ => return Place::Nothing,
        }
        if let Some(place) = self.import() {
            return place;
        }
        let Some(before) = self.last.checked_sub(1) else {
            return Place::Name;
        };
        if self.is_kotlin_name() {
            return Place::Nothing;
        }
        if tokens.follows_dot(self.last) {
            return self.member(before);
        }
        if self.is_new_name(before) {
            Place::Nothing
        } else {
            Place::Name
        }
    }

    fn is_kotlin(&self) -> bool {
        self.tokens.language == AssistLanguage::Kotlin
    }

    fn annotation(&self, word: &str) -> Place {
        let is_label = self.last > 0
            && self.tokens.kind(self.last - 1) == Some(Kind::Name)
            && self.tokens.end(self.last - 1) == self.tokens.start(self.last);
        if is_label {
            // `return@label`
            return Place::Nothing;
        }
        let mut names = word.trim_start_matches('@').rsplit(['.', ':']);
        names.next();
        match names.next() {
            // `@file:JvmName`・`@get:Rule` は、型の名前。
            Some(qualifier) if !word.contains(':') => Place::Member {
                qualifier: Some(qualifier.to_owned()),
            },
            _ => Place::Name,
        }
    }

    fn member(&self, dot: usize) -> Place {
        let tokens = self.tokens;
        let Some(value) = dot.checked_sub(1) else {
            return Place::Member { qualifier: None };
        };
        if tokens.kind(value) == Some(Kind::Number) {
            return Place::Nothing;
        }
        let is_name = tokens.kind(value) == Some(Kind::Name) && !tokens.is_reserved(value);
        Place::Member {
            qualifier: is_name.then(|| tokens.text(value).trim_start_matches('$').to_owned()),
        }
    }

    /// 行の始まりから `a.b.c` だけが続く、`import` などの行。
    fn import(&self) -> Option<Place> {
        let tokens = self.tokens;
        let mut first = self.last;
        while !tokens.leads_line(first) && first > 0 && !tokens.is(first - 1, ";") {
            let fits = tokens.kind(first) == Some(Kind::Name)
                || matches!(tokens.symbol(first), b'.' | b'*' | b':' | b'=');
            if !fits || self.last - first > MAX_BACK {
                return None;
            }
            first -= 1;
        }
        if tokens.is_word(first, "global") {
            first += 1;
        }
        let is_head = match tokens.language {
            AssistLanguage::Java | AssistLanguage::Kotlin => {
                matches!(tokens.text(first), "import" | "package")
            }
            AssistLanguage::CSharp => {
                matches!(tokens.text(first), "using" | "namespace") && self.is_in_namespace()
            }
        };
        if !is_head || first == self.last {
            return None;
        }
        let mut names = first + 1;
        if tokens.is_word(names, "static") && names < self.last {
            names += 1;
        }
        // 名前が 2 つ並べば、`import a.b as c` か、C# の `using var file`。
        let has_pair = (names..self.last).any(|index| {
            tokens.kind(index) == Some(Kind::Name) && tokens.kind(index + 1) == Some(Kind::Name)
        });
        if !has_pair {
            return Some(Place::Import);
        }
        (tokens.language != AssistLanguage::CSharp).then_some(Place::Nothing)
    }

    /// 名前空間のほかの波括弧の中でないか。
    fn is_in_namespace(&self) -> bool {
        self.tokens
            .open
            .iter()
            .filter(|open| **open < self.last)
            .all(|open| self.header_word(*open, &["namespace"]).is_some())
    }

    /// `{` の前の宣言から、`words` のどれかを探す。
    fn header_word(&self, open: usize, words: &[&str]) -> Option<usize> {
        (open.saturating_sub(MAX_BACK)..open)
            .rev()
            .take_while(|index| !matches!(self.tokens.symbol(*index), b'{' | b'}' | b';'))
            .find(|index| {
                self.tokens.kind(*index) == Some(Kind::Name)
                    && words.contains(&self.tokens.text(*index))
                    && !self.tokens.follows_dot(*index)
            })
    }

    /// `last` を囲む、いちばん内側の括弧。
    fn opener(&self) -> Option<usize> {
        self.tokens
            .open
            .iter()
            .rev()
            .copied()
            .find(|open| *open < self.last)
    }

    /// Kotlin の `fun String.|`・`val <T> |`。拡張の対象の型と名前は見分けられない。
    fn is_kotlin_name(&self) -> bool {
        let tokens = self.tokens;
        if !self.is_kotlin() {
            return false;
        }
        let mut index = self.last;
        while index > 0 && self.last - index < MAX_BACK && !tokens.leads_line(index) {
            index -= 1;
            match tokens.kind(index) {
                Some(Kind::Name) => {
                    if matches!(tokens.text(index), "fun" | "val" | "var") {
                        return !tokens.follows_dot(index);
                    }
                    // `val name by`
                    if tokens.kind(index + 1) == Some(Kind::Name) {
                        return false;
                    }
                }
                Some(Kind::Symbol)
                    if matches!(tokens.symbol(index), b'.' | b'?' | b'<' | b'>' | b',') => {}
                _ => return false,
            }
        }
        false
    }

    /// 新しい名前を付ける所か。`before` は、打ちかけの語の前の字句。
    fn is_new_name(&self, before: usize) -> bool {
        let tokens = self.tokens;
        if tokens.text(before) == "@interface" {
            return true;
        }
        if tokens.leads_line(self.last) && tokens.kind(before) == Some(Kind::Name) {
            // 前の行の、書きかけの文の続きではない。
            return false;
        }
        if tokens.kind(before) == Some(Kind::Name)
            && !tokens.follows_dot(before)
            && self.is_declaration_word(before)
        {
            return true;
        }
        if matches!(tokens.symbol(before), b'<' | b',') && self.is_type_parameter(before) {
            return true;
        }
        if self.is_enum_member(before) {
            return true;
        }
        if self.is_kotlin() {
            return self.is_kotlin_parameter(before);
        }
        self.is_declarator(before) || self.follows_type(before)
    }

    /// 後ろに新しい名前の続く語か。
    fn is_declaration_word(&self, index: usize) -> bool {
        let word = self.tokens.text(index);
        match self.tokens.language {
            AssistLanguage::Java => {
                matches!(word, "class" | "interface" | "enum" | "record")
            }
            AssistLanguage::Kotlin => matches!(
                word,
                "class" | "interface" | "object" | "typealias" | "fun" | "val" | "var"
            ),
            AssistLanguage::CSharp => matches!(
                word,
                "class" | "interface" | "enum" | "struct" | "record" | "let" | "into"
            ),
        }
    }

    /// `class Box<|`・`fun <A, |`・`public <|`。
    fn is_type_parameter(&self, before: usize) -> bool {
        let tokens = self.tokens;
        let Some(angle) = self.angle_before(before) else {
            return false;
        };
        let Some(name) = angle.checked_sub(1) else {
            return false;
        };
        if tokens.kind(name) != Some(Kind::Name) {
            return false;
        }
        if matches!(tokens.text(name), "fun" | "val" | "var") {
            return true;
        }
        if tokens.language == AssistLanguage::Java && tokens.is_reserved(name) {
            return matches!(
                tokens.text(name),
                "public" | "protected" | "private" | "static" | "final" | "abstract" | "default"
            );
        }
        name > 0 && tokens.kind(name - 1) == Some(Kind::Name) && self.is_declaration_word(name - 1)
    }

    /// `index` を囲む、閉じていない `<`。
    fn angle_before(&self, index: usize) -> Option<usize> {
        let tokens = self.tokens;
        let mut depth = 0;
        for index in (index.saturating_sub(MAX_BACK)..=index).rev() {
            match tokens.kind(index)? {
                Kind::Name | Kind::Annotation => {}
                Kind::Symbol => match tokens.symbol(index) {
                    b'>' => depth += 1,
                    b'<' if depth == 0 => return Some(index),
                    b'<' => depth -= 1,
                    b',' | b'.' | b'?' | b':' | b'[' | b']' => {}
                    b'&' if !tokens.is_pair(index, [b'&'; 2]) => {}
                    _ => return None,
                },
                _ => return None,
            }
        }
        None
    }

    fn is_enum_member(&self, before: usize) -> bool {
        let tokens = self.tokens;
        let Some(open) = self.opener().filter(|open| tokens.is(*open, "{")) else {
            return false;
        };
        if before != open && !tokens.is(before, ",") {
            return false;
        }
        let Some(word) = self.header_word(open, &["enum"]) else {
            return false;
        };
        let is_body = word + 1 < open;
        // `;` の後は、ふつうのメンバー。
        let mut index = open + 1;
        while index < before {
            if tokens.is(index, ";") {
                return false;
            }
            index = tokens.after(index);
        }
        is_body
    }

    fn is_kotlin_parameter(&self, before: usize) -> bool {
        let tokens = self.tokens;
        let Some(open) = self.opener().filter(|open| tokens.is(*open, "(")) else {
            return false;
        };
        if before != open && !tokens.is(before, ",") {
            return false;
        }
        let Some(name) = open.checked_sub(1) else {
            return false;
        };
        if matches!(tokens.text(name), "for" | "catch" | "val" | "var" | "fun") {
            return !tokens.follows_dot(name);
        }
        if tokens.is(name, "(") {
            // `for ((a, |`
            return name > 0 && tokens.is_word(name - 1, "for");
        }
        // `fun String.name(|`
        (name.saturating_sub(MAX_BACK)..name)
            .rev()
            .take_while(|index| {
                tokens.kind(*index) == Some(Kind::Name)
                    || matches!(tokens.symbol(*index), b'.' | b'?' | b'<' | b'>' | b',')
            })
            .take_while(|index| !tokens.leads_line(index + 1))
            .any(|index| tokens.is_word(index, "fun"))
    }

    // ---- Java と C#

    /// `int a = 1, |`。
    fn is_declarator(&self, before: usize) -> bool {
        let tokens = self.tokens;
        if !tokens.is(before, ",") {
            return false;
        }
        let open = self.opener();
        if let Some(open) = open {
            let is_for = tokens.is(open, "(") && open > 0 && tokens.is_word(open - 1, "for");
            let is_var = tokens.is(open, "(") && open > 0 && tokens.is_word(open - 1, "var");
            if is_var {
                return true;
            }
            if !is_for && !tokens.is(open, "{") {
                return false;
            }
        }
        // 文の始まりまで戻る。
        let floor = open.map_or(0, |open| open + 1);
        let mut depth = 0_usize;
        let mut start = before;
        while start > floor {
            if before - start > MAX_BACK {
                return false;
            }
            if tokens.closes(start - 1) {
                if depth == 0 && tokens.is(start - 1, "}") && tokens.leads_line(start) {
                    break;
                }
                depth += 1;
            } else if tokens.opens(start - 1) {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && tokens.is(start - 1, ";") {
                break;
            }
            start -= 1;
        }
        while start < before && tokens.is_reserved(start) {
            start += 1;
        }
        tokens
            .after_type(start)
            .is_some_and(|name| name < before && tokens.is_free(name) && !tokens.is(name + 1, "("))
    }

    /// `String |`・`List<String> |`・`foo(int |`。
    fn follows_type(&self, before: usize) -> bool {
        let tokens = self.tokens;
        let language = tokens.language;
        if tokens.leads_line(self.last) {
            return false;
        }
        if tokens.kind(before) == Some(Kind::Name)
            && !tokens.follows_dot(before)
            && words::is_builtin_type(language, tokens.text(before))
        {
            return true;
        }
        let Some(start) = self.type_start(before) else {
            return false;
        };
        let Some(previous) = start.checked_sub(1) else {
            return true;
        };
        match tokens.kind(previous) {
            Some(Kind::Annotation) => true,
            Some(Kind::Name) => {
                matches!(
                    tokens.text(previous),
                    "public"
                        | "private"
                        | "protected"
                        | "internal"
                        | "static"
                        | "final"
                        | "abstract"
                        | "const"
                        | "readonly"
                        | "volatile"
                        | "transient"
                        | "synchronized"
                        | "native"
                        | "default"
                        | "override"
                        | "virtual"
                        | "sealed"
                        | "extern"
                        | "unsafe"
                        | "partial"
                        | "async"
                        | "required"
                        | "event"
                        | "delegate"
                        | "ref"
                        | "out"
                        | "params"
                        | "scoped"
                        | "is"
                        | "instanceof"
                        | "case"
                        | "using"
                ) || tokens.leads_line(start) && !tokens.is_reserved(previous)
            }
            Some(Kind::Symbol) => match tokens.symbol(previous) {
                b';' | b'{' | b'}' => true,
                // `if (...) Foo |`・`@Named("a") Foo |`・`[Key] Foo |`
                b')' | b']' => tokens.leads_line(start) || !self.is_cast(previous),
                // Java の型引数の後（`public <T> List<T> |`）。
                b'>' => language == AssistLanguage::Java,
                b'(' => self.is_parameter_list(previous),
                b',' => self
                    .opener()
                    .is_some_and(|open| tokens.is(open, "(") && self.is_parameter_list(open)),
                _ => false,
            },
            _ => false,
        }
    }

    /// `(Foo) bar` の `)` か。
    fn is_cast(&self, close: usize) -> bool {
        let tokens = self.tokens;
        let open = (close.saturating_sub(MAX_BACK)..close)
            .rev()
            .find(|open| tokens.opens(*open) && tokens.close(*open) == close);
        open.is_none_or(|open| {
            tokens.is(open, "(")
                && !(open > 0
                    && (matches!(tokens.text(open - 1), "if" | "for" | "foreach" | "while")
                        || tokens.kind(open - 1) == Some(Kind::Annotation)))
        })
    }

    /// `end` で終わる型の始まり。型に見えなければ `None`。
    fn type_start(&self, end: usize) -> Option<usize> {
        let tokens = self.tokens;
        let mut index = end;
        let floor = end.saturating_sub(MAX_BACK);
        // `[]`・`?`・`...`・`*`
        loop {
            if tokens.is(index, "?") || tokens.is(index, "...") || tokens.is_pointer(index) {
                index = index.checked_sub(1)?;
            } else if tokens.is(index, "]") && index > 1 {
                index -= 1;
                while tokens.is(index, ",") && index > floor {
                    index -= 1;
                }
                if !tokens.is(index, "[") {
                    return None;
                }
                index = index.checked_sub(1)?;
            } else {
                break;
            }
        }
        loop {
            if tokens.is(index, ">") {
                index = self.angle_before(index.checked_sub(1)?)?.checked_sub(1)?;
            }
            if tokens.kind(index) != Some(Kind::Name) || index < floor {
                return None;
            }
            if !tokens.follows_dot(index) {
                break;
            }
            index = index.checked_sub(2)?;
        }
        words::is_type(tokens.language, tokens.text(index)).then_some(index)
    }

    /// `open` の `(` が、宣言の引数の並びか。
    fn is_parameter_list(&self, open: usize) -> bool {
        let tokens = self.tokens;
        let Some(mut name) = open.checked_sub(1) else {
            return false;
        };
        if matches!(
            tokens.text(name),
            "for" | "foreach" | "catch" | "using" | "try" | "fixed" | "delegate"
        ) {
            return true;
        }
        if tokens.is(name, ">") {
            // C# の `T Read<T>(`。
            let Some(angle) = name.checked_sub(1).and_then(|last| self.angle_before(last)) else {
                return false;
            };
            name = angle.saturating_sub(1);
        }
        if !tokens.is_free(name) || name == 0 || tokens.follows_dot(name) {
            return false;
        }
        let previous = name - 1;
        if tokens.kind(previous) == Some(Kind::Name) && tokens.is_reserved(previous) {
            // コンストラクターと、型の宣言。
            return matches!(
                tokens.text(previous),
                "public" | "private" | "protected" | "internal" | "static" | "class" | "struct"
            );
        }
        if tokens.is_word(previous, "record") {
            return true;
        }
        if self.type_start(previous).is_some() && !tokens.leads_line(name) {
            return true;
        }
        // 修飾子のないコンストラクター。
        let body = tokens
            .open
            .iter()
            .rev()
            .copied()
            .find(|body| *body < open && tokens.is(*body, "{"));
        body.and_then(|body| self.header_word(body, &["class", "struct", "enum", "record"]))
            .is_some_and(|word| tokens.text(word + 1) == tokens.text(name))
    }
}

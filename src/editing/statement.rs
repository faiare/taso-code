//! ステートメント補完。カーソルの行に足りないもの（閉じる引用符と括弧・`;`・ブロック）を補い、
//! 続きを書く位置にカーソルを移す。

use std::ops::Range;

use super::scanner::{Family, Scanner, State, closer};
use super::{Edit, Piece, TextChange, cursor_lines, indent_of, line_end, line_start};

/// 宣言の前に付く語。読み飛ばして、その後の語で種類を決める。
const MODIFIERS: [&str; 30] = [
    "pub",
    "export",
    "default",
    "declare",
    "abstract",
    "final",
    "public",
    "private",
    "protected",
    "static",
    "readonly",
    "async",
    "unsafe",
    "extern",
    "internal",
    "fileprivate",
    "sealed",
    "open",
    "override",
    "virtual",
    "partial",
    "data",
    "inner",
    "inline",
    "suspend",
    "companion",
    "annotation",
    "indirect",
    "mutating",
    "const",
];

/// `cursors` のある行をそれぞれ補完する。補うものがなければ、次の行を作るだけにする。
/// `language_at` は位置の言語、`unit` は 1 段の字下げ。
pub fn complete(
    text: &str,
    cursors: &[usize],
    language_at: impl Fn(usize) -> &'static str,
    unit: &str,
) -> Option<TextChange> {
    let pieces = cursor_lines(text, cursors)
        .into_iter()
        .map(|line| {
            let cursor = cursors[line.members[0]];
            let (edit, cursor) = complete_line(text, cursor, language_at(cursor), unit);
            let selections = line.members.into_iter().map(|ix| (ix, cursor..cursor));
            Piece {
                edit,
                selections: selections.collect(),
            }
        })
        .collect();
    let cursors: Vec<Range<usize>> = cursors.iter().map(|cursor| *cursor..*cursor).collect();
    TextChange::from_pieces(&cursors, pieces)
}

/// `cursor` の行の補完と、その後のカーソルの位置。
fn complete_line(text: &str, cursor: usize, language: &str, unit: &str) -> (Edit, usize) {
    let mut line = Line::read(text, cursor);
    let completion = if let Some(family) = Family::of(language) {
        complete_code(&mut line, family)
    } else if language == "python" {
        complete_python(line.code())
    } else {
        Completion::default()
    };
    line.apply(&completion, unit)
}

/// 行に補うもの。
#[derive(Debug, Default)]
struct Completion {
    /// コードの終わりに足すもの。
    suffix: String,
    /// `suffix` の後にブロックを開いたとき、中の行の後に置くもの（`}` など）。
    block_end: Option<String>,
    /// 次の行を 1 段下げる。
    deeper: bool,
    /// 行の終わりの代わりに、この位置の後に次の行を作る（次の行にある `{` の後）。
    next_line_after: Option<usize>,
}

struct Line<'a> {
    text: &'a str,
    start: usize,
    end: usize,
    /// コメントと空白を除いた、コードの終わり。
    code_end: usize,
}

impl<'a> Line<'a> {
    fn read(text: &'a str, cursor: usize) -> Self {
        let start = line_start(text, cursor);
        let end = line_end(text, cursor);
        Self {
            text,
            start,
            end,
            code_end: start + text[start..end].trim_end().len(),
        }
    }

    fn code(&self) -> &'a str {
        self.text[self.start..self.code_end].trim_start()
    }

    fn apply(&self, completion: &Completion, unit: &str) -> (Edit, usize) {
        let indent = indent_of(&self.text[self.start..self.end]);
        let (range, mut new) = match completion.next_line_after {
            Some(after) => (after..after, String::new()),
            None => (
                self.code_end..self.end,
                format!(
                    "{}{}",
                    completion.suffix,
                    self.text[self.code_end..self.end].trim_end()
                ),
            ),
        };
        new.push('\n');
        new.push_str(indent);
        if completion.deeper || completion.block_end.is_some() {
            new.push_str(unit);
        }
        let cursor = range.start + new.len();
        if let Some(block_end) = &completion.block_end {
            new.push('\n');
            new.push_str(indent);
            new.push_str(block_end);
        }
        (Edit { range, text: new }, cursor)
    }
}

fn complete_python(code: &str) -> Completion {
    const HEADERS: [&str; 14] = [
        "if", "elif", "else", "for", "while", "def", "class", "try", "except", "finally", "with",
        "async", "match", "case",
    ];
    let deeper = code.ends_with(':');
    if !deeper && HEADERS.contains(&first_word(code)) {
        return Completion {
            suffix: ":".into(),
            deeper: true,
            ..Completion::default()
        };
    }
    Completion {
        deeper,
        ..Completion::default()
    }
}

fn complete_code(line: &mut Line, family: Family) -> Completion {
    let text = line.text;
    let mut scanner = Scanner::new(family);
    scanner.advance(text, 0..line.start);
    // 前の行から続く文字列やコメントの中では、補うものが分からない。
    if scanner.state != State::Code {
        return Completion::default();
    }
    let outer = scanner.open.clone();
    scanner.advance(text, line.start..line.end);
    let mut suffix = String::new();
    match scanner.state {
        // コメントは残し、その手前に補う。
        State::LineComment { start } => {
            line.code_end = line.start + text[line.start..start].trim_end().len();
        }
        State::String { quote, raw, .. } => {
            suffix.push(quote);
            suffix.push_str(&"#".repeat(raw.unwrap_or_default()));
        }
        State::BlockComment | State::TextBlock { .. } => return Completion::default(),
        State::Code => {}
    }
    let code = line.code();
    if code.is_empty() {
        return Completion::default();
    }
    let unclosed = unclosed(line, &scanner);
    let context = Context {
        text,
        line_start: line.start,
        family,
        outer: outer.last().copied(),
        next: text[line.end..]
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default(),
        semicolon: match family {
            Family::Kotlin => "",
            Family::Script if omits_semicolons(text, line) => "",
            _ => ";",
        },
    };

    // 行の終わりの `{` が閉じていなければ、ブロックにする。
    if suffix.is_empty() && code.ends_with('{') && unclosed.last() == Some(&'{') {
        let mut block_end = closers(&unclosed);
        if unclosed.len() > 1 || context.is_value(code) {
            block_end.push_str(context.terminator(code));
        }
        return Completion {
            block_end: Some(block_end),
            ..Completion::default()
        };
    }
    suffix.push_str(&closers(&unclosed));
    if suffix.is_empty() && code.ends_with(['{', '(', '[']) {
        return Completion {
            deeper: true,
            ..Completion::default()
        };
    }
    let code = format!("{code}{suffix}");
    if context.is_case(&code) {
        return Completion {
            suffix: suffix + ":",
            deeper: true,
            ..Completion::default()
        };
    }
    if context.starts_block(&code) {
        if context.next.starts_with('{') {
            // ブロックの始まりが次の行にある書き方。補うものがなければ、その中に移る。
            let brace = line.end + text[line.end..].find('{').unwrap_or_default();
            let complete = suffix.is_empty();
            return Completion {
                suffix,
                deeper: complete,
                next_line_after: complete.then(|| line_end(text, brace)),
                ..Completion::default()
            };
        }
        let end = if context.is_value(&code) {
            context.terminator(&code)
        } else {
            ""
        };
        return Completion {
            suffix: suffix + " {",
            block_end: Some(format!("}}{end}")),
            ..Completion::default()
        };
    }
    if !context.is_finished(&code) {
        suffix.push_str(context.terminator(&code));
    }
    Completion {
        suffix,
        ..Completion::default()
    }
}

/// 補う行の周り。
struct Context<'a> {
    text: &'a str,
    /// 補う行の始まり。
    line_start: usize,
    family: Family,
    /// 行を囲む、いちばん内側の括弧。
    outer: Option<(usize, char)>,
    /// 次の、空でない行。
    next: &'a str,
    /// 文の終わりに付けるもの。
    semicolon: &'static str,
}

impl Context<'_> {
    /// 行を囲む括弧の始まりのある行の、括弧の手前まで。
    fn opening(&self) -> &str {
        self.outer.map_or("", |(at, _)| {
            self.text[line_start(self.text, at)..at].trim()
        })
    }

    /// 波括弧の中にあって、その始まりの宣言が `words` のどれかか。
    fn is_inside(&self, words: &[&str]) -> bool {
        self.outer.is_some_and(|(_, open)| open == '{') && words.contains(&keyword(self.opening()))
    }

    /// 終わりに `:` の付く `case`・`default`。
    fn is_case(&self, code: &str) -> bool {
        let has_labels = match self.family {
            Family::Script | Family::Php | Family::C | Family::Cpp => true,
            // `case 1 -> …` は、値まで 1 つの文。
            Family::Java => !code.contains("->"),
            // Swift の列挙の `case red` ではない。
            Family::Kotlin => !self.is_inside(&["enum"]),
            Family::Rust | Family::Css | Family::Json => false,
        };
        has_labels
            && (code == "default" || first_word(code) == "case")
            && !code.ends_with([':', ';', '}'])
    }

    /// 続けてブロックを書く行か。
    fn starts_block(&self, code: &str) -> bool {
        if code.ends_with(['{', '}', ';', ',', ':']) || code.starts_with(['<', '#']) {
            // CSS では、`#` は ID の印。
            return self.family == Family::Css
                && code.starts_with('#')
                && !code.ends_with(['{', '}', ';', ',']);
        }
        let word = keyword(code);
        match self.family {
            Family::Json => false,
            Family::Css => self.starts_css_block(code),
            Family::Rust => {
                let value = code.rsplit_once(" = ").map_or("", |(_, value)| value);
                match word {
                    "struct" => !code.ends_with(')'),
                    "let" => {
                        code.ends_with(" else")
                            || ["match", "if", "loop", "unsafe"].contains(&first_word(value))
                    }
                    "" => code.ends_with("unsafe"),
                    _ => is_header(word, self.family) || code.ends_with("=>"),
                }
            }
            // `} while (x)` は、`do` の終わり。
            Family::C | Family::Cpp | Family::Java | Family::Kotlin
                if code.starts_with('}') && word == "while" =>
            {
                false
            }
            Family::C => {
                is_header(word, self.family) || is_c_type_body(code) || self.is_c_function(code)
            }
            Family::Cpp => {
                is_header(word, self.family) || is_cpp_type_body(code) || self.is_c_function(code)
            }
            Family::Java => match word {
                "using" => code.contains("using ("),
                _ => {
                    is_header(word, self.family)
                        || code.ends_with("->")
                        || code.ends_with("=>")
                        || self.is_java_function(code)
                }
            },
            Family::Kotlin => self.starts_kotlin_block(code, word),
            Family::Script | Family::Php => {
                let bodiless = word == "function"
                    && (code.split_whitespace().any(|word| word == "abstract")
                        || code.starts_with("declare ")
                        || self.is_inside(&["interface"]));
                let value = code
                    .split_once(" = ")
                    .map_or(code, |(_, value)| value)
                    .trim_start_matches("return ");
                let anonymous = match self.family {
                    Family::Script => {
                        code.ends_with("=>")
                            || (keyword(value) == "function" && value.ends_with(')'))
                    }
                    _ => first_word(value) == "match" && value.ends_with(')'),
                };
                let method = self.family == Family::Script
                    && self.is_inside(&["class"])
                    && code.contains('(')
                    && !code.contains(" = ")
                    && !code.starts_with('@')
                    && !code.split_whitespace().any(|word| word == "abstract");
                !bodiless && (is_header(word, self.family) || anonymous || method)
            }
        }
    }

    /// C の関数の定義の始まりか。関数の中の呼び出しと、`extern` の付いた宣言は含まない。
    fn is_c_function(&self, code: &str) -> bool {
        let Some((head, _)) = code.split_once('(') else {
            return false;
        };
        // 型と名前が要る（`MODULE_LICENSE("GPL")` のようなマクロは、名前だけ）。
        let words = head
            .split([' ', '\t', '*', '&'])
            .filter(|word| !word.is_empty());
        let is_cpp = self.family == Family::Cpp;
        let mut end = code;
        if is_cpp {
            while let Some(rest) = ["const", "noexcept", "override", "final"]
                .iter()
                .find_map(|word| end.strip_suffix(word))
            {
                end = rest.trim_end();
            }
        }
        (self.outer.is_none() || is_cpp && self.is_inside(&["namespace"]))
            && end.ends_with(')')
            && !head.contains('=')
            && !["extern", "typedef", "return"].contains(&first_word(code))
            // C++ のコンストラクター（`Point::Point(int x)`）には、型がない。
            && words.count() >= if is_cpp && head.contains("::") { 1 } else { 2 }
    }

    /// Java・C#・Dart のメソッドか関数の定義の始まりか。
    fn is_java_function(&self, code: &str) -> bool {
        let Some((head, rest)) = code.split_once('(') else {
            return false;
        };
        let is_head =
            code.ends_with(')') || code.ends_with(") async") || rest.contains(") throws ");
        if !is_head || head.contains('=') || code.contains("=>") || code.starts_with(['@', '[']) {
            return false;
        }
        let is_abstract = ["abstract", "extern", "external", "native", "partial"]
            .iter()
            .any(|word| head.split_whitespace().any(|other| other == *word));
        if self.outer.is_none() {
            // C# の文と、Dart の関数。
            return !is_abstract
                && head.split_whitespace().count() >= 2
                && !["await", "return", "throw", "new", "yield"].contains(&first_word(code));
        }
        !is_abstract && self.is_inside(&["class", "enum", "record", "struct", "extension", "mixin"])
    }

    /// Kotlin か Swift で、続けてブロックを書く行か。
    fn starts_kotlin_block(&self, code: &str, word: &str) -> bool {
        let after_arguments = code.rsplit_once(')').map_or("", |(_, rest)| rest);
        let value = code.split_once(" = ").map_or("", |(_, value)| value);
        match word {
            "fun" | "func" => {
                !after_arguments.contains('=')
                    && !code.split_whitespace().any(|word| word == "abstract")
                    && !self.is_inside(&["interface", "protocol"])
            }
            // `class Point(val x: Int)` は、中身がなくてよい。
            "class" => !code.ends_with(')') || code.contains(" : "),
            "guard" => code.ends_with(" else"),
            "val" | "var" | "let" | "return" => {
                let value = if word == "return" {
                    &code[word.len()..]
                } else {
                    value
                };
                ["if", "when", "switch", "try"].contains(&first_word(value.trim_start()))
                    && !code.contains(" else ")
            }
            _ => is_header(word, self.family),
        }
    }

    fn starts_css_block(&self, code: &str) -> bool {
        if let Some(rule) = code.strip_prefix('@') {
            return ![
                "import", "use", "forward", "charset", "include", "extend", "apply", "return",
            ]
            .contains(&first_word(rule));
        }
        !is_css_property(code) && self.outer.is_none_or(|(_, open)| open == '{')
    }

    /// 値として使うブロック（`const f = () => {` など）で、閉じた後に文の終わりが要るか。
    fn is_value(&self, code: &str) -> bool {
        let word = keyword(code);
        match self.family {
            Family::Css | Family::Json => false,
            _ if is_header(word, self.family) => false,
            Family::C => is_c_type_body(code) || code.contains(" = "),
            Family::Cpp => is_cpp_type_body(code) || code.contains(" = "),
            Family::Kotlin => false,
            Family::Java if word == "using" && code.ends_with(')') => false,
            _ => is_declaration(code) || code.contains(" = "),
        }
    }

    /// 終わりに何も足さなくてよい行か。
    fn is_finished(&self, code: &str) -> bool {
        if code.ends_with(['{', '}']) {
            return !(self.family != Family::Css
                && code.ends_with('}')
                && (is_declaration(code)
                    || self.separates_with_commas(code)
                    || (matches!(self.family, Family::C | Family::Cpp | Family::Java)
                        && code.contains(" = "))));
        }
        if code.ends_with([';', ',', '(', '[', ':', '.', '=', '&', '|', '%', '\\'])
            || ["=>", "->", "*/"].iter().any(|end| code.ends_with(end))
        {
            return true;
        }
        match self.family {
            Family::Css | Family::Json => false,
            Family::Rust => code.starts_with('#') || continues_from_above(self.next),
            // `template <typename T>` と `[Serializable]`。
            Family::Cpp if code.starts_with("template") => true,
            Family::Java if code.starts_with('[') && code.ends_with(']') => true,
            Family::Script
            | Family::Php
            | Family::C
            | Family::Cpp
            | Family::Java
            | Family::Kotlin => {
                let unfinished = code.ends_with(['+', '-', '*', '/', '?', '<'])
                    && !code.ends_with("++")
                    && !code.ends_with("--");
                unfinished || code.starts_with(['#', '@', '<']) || continues_from_above(self.next)
            }
        }
    }

    /// 終わりに付けるもの。
    fn terminator(&self, code: &str) -> &'static str {
        match (self.family, self.outer) {
            // 引数の区切りは、続きがあるか分からない。
            (Family::Json, None) | (_, Some((_, '('))) => "",
            // 最後の値の後には `,` を書けない。
            (Family::Json, Some(_)) => {
                if self.next.is_empty() || self.next.starts_with(['}', ']']) {
                    ""
                } else {
                    ","
                }
            }
            (Family::Css, _) => ";",
            (_, Some((_, '['))) => ",",
            _ if self.separates_with_commas(code) => ",",
            _ => self.semicolon,
        }
    }

    /// 行を囲む括弧の始まりから、補う行までの間に `;` があるか。
    fn has_semicolon_above(&self) -> bool {
        self.outer
            .is_some_and(|(open, _)| self.text[open..self.line_start].contains(';'))
    }

    /// 項目を `,` で区切る波括弧の中か。
    fn separates_with_commas(&self, code: &str) -> bool {
        if self.outer.is_none_or(|(_, open)| open != '{') {
            return false;
        }
        let opening = self.opening();
        match self.family {
            Family::Css | Family::Json => false,
            Family::Rust => {
                let literal = || {
                    // `Point {` のように、型の名前の後に始まる。
                    let name = opening.rsplit([' ', ':', '(']).next().unwrap_or_default();
                    name.starts_with(char::is_uppercase)
                        && !is_header(keyword(opening), Family::Rust)
                };
                self.is_inside(&["struct", "enum", "union"])
                    || first_word(opening) == "match"
                    || opening.contains("= match ")
                    || (literal() && first_word(code) != "let")
            }
            Family::Script => {
                let declares = ["type", "interface"].contains(&keyword(opening));
                self.is_inside(&["enum"])
                    || (!declares
                        && (opening.ends_with(['=', '(', ',', ':', '['])
                            && !opening.ends_with("=>")
                            || ["return", "default"]
                                .iter()
                                .any(|end| opening.ends_with(end))))
            }
            Family::C | Family::Cpp => {
                opening.ends_with('=')
                    || (opening.split_whitespace().any(|word| word == "enum")
                        && !opening.contains('('))
            }
            // 列挙の値の後に `;` があれば、その後はメソッドなど。
            Family::Java => {
                (self.is_inside(&["enum"]) && !self.has_semicolon_above())
                    || opening.ends_with(" switch")
            }
            Family::Kotlin => opening.contains("enum class") && !self.has_semicolon_above(),
            Family::Php => opening.contains("match (") || opening.contains("match("),
        }
    }
}

/// `class Point : public Base`・`enum class Color` のように、C++ の型の中身が続くか。
fn is_cpp_type_body(code: &str) -> bool {
    let head = code.split_once('{').map_or(code, |(head, _)| head);
    let is_type = ["class", "struct", "union", "enum", "typedef"].contains(&first_word(head));
    if !is_type || head.contains(['(', '=', ';']) {
        return false;
    }
    // `struct point origin` は、変数の宣言。
    let name = head.split_once(" : ").map_or(head, |(name, _)| name);
    let words = name.split_whitespace();
    words
        .filter(|word| !["typedef", "class", "struct", "union", "enum", "final"].contains(word))
        .count()
        <= 1
}

fn closers(open: &[char]) -> String {
    open.iter().rev().map(|open| closer(*open)).collect()
}

fn first_word(code: &str) -> &str {
    let end = code
        .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .unwrap_or(code.len());
    &code[..end]
}

/// 修飾する語と `} else` の `}` を除いた、最初の語。`const` は、続くのが宣言でなければ残す。
fn keyword(code: &str) -> &str {
    let mut code = code.trim_start_matches(['}', ' ']);
    loop {
        let word = first_word(code);
        let mut rest = code[word.len()..].trim_start();
        // `pub(crate)`・`extern "C"`。
        if word == "pub" && rest.starts_with('(') {
            rest = rest
                .split_once(')')
                .map_or("", |(_, rest)| rest.trim_start());
        } else if word == "extern" && rest.starts_with('"') {
            rest = rest[1..]
                .split_once('"')
                .map_or("", |(_, rest)| rest.trim_start());
        }
        let is_modifier = MODIFIERS.contains(&word)
            && (word != "const" || ["fn", "unsafe", "enum"].contains(&first_word(rest)))
            && !rest.starts_with(['=', '(', '.']);
        if !is_modifier {
            return word;
        }
        code = rest;
    }
}

/// C から続く言語に共通の、後ろにブロックが続く語。
const CONTROL: [&str; 6] = ["if", "else", "for", "while", "do", "switch"];

/// 後ろにブロックが続く語か。
fn is_header(word: &str, family: Family) -> bool {
    let words: &[&str] = match family {
        Family::Rust => &[
            "fn", "struct", "enum", "union", "trait", "impl", "if", "else", "for", "while", "loop",
            "match",
        ],
        Family::Script => &[
            "if",
            "else",
            "for",
            "while",
            "do",
            "switch",
            "try",
            "catch",
            "finally",
            "function",
            "class",
            "interface",
            "enum",
            "namespace",
        ],
        Family::Php => &[
            "if",
            "elseif",
            "else",
            "for",
            "foreach",
            "while",
            "do",
            "switch",
            "try",
            "catch",
            "finally",
            "function",
            "class",
            "interface",
            "trait",
            "enum",
        ],
        Family::C => &CONTROL,
        Family::Cpp => &["try", "catch", "namespace"],
        Family::Java => &[
            "foreach",
            "try",
            "catch",
            "finally",
            "class",
            "interface",
            "enum",
            "record",
            "struct",
            "namespace",
            "lock",
            "synchronized",
            "extension",
            "mixin",
        ],
        Family::Kotlin => &[
            "repeat",
            "try",
            "catch",
            "finally",
            "when",
            "class",
            "interface",
            "object",
            "struct",
            "enum",
            "protocol",
            "extension",
            "actor",
            "init",
            "deinit",
            "constructor",
            "subscript",
        ],
        Family::Css | Family::Json => &[],
    };
    let shares_control = matches!(family, Family::Cpp | Family::Java | Family::Kotlin);
    words.contains(&word) || shares_control && CONTROL.contains(&word)
}

/// `struct point`・`typedef enum` のように、C の型の中身が続くか。`{` までを見る。
fn is_c_type_body(code: &str) -> bool {
    let head = code.split_once('{').map_or(code, |(head, _)| head);
    let mut words = head
        .split_whitespace()
        .skip_while(|word| ["typedef", "static", "const"].contains(word));
    let is_type = words
        .next()
        .is_some_and(|word| ["struct", "union", "enum"].contains(&word));
    // `struct point origin` は、変数の宣言。
    let name = words.next().unwrap_or_default();
    is_type && words.next().is_none() && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
}

/// 値を受け取る宣言か、値を返す文か。
fn is_declaration(code: &str) -> bool {
    [
        "let", "const", "var", "static", "return", "type", "use", "import",
    ]
    .contains(&keyword(code))
        // `export { a }`・`export * from "a"`。
        || code.starts_with("export {")
}

/// `color: red`・`$gap: 4px` のような宣言か。
fn is_css_property(code: &str) -> bool {
    code.split_once(':').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .trim_end()
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '$'))
    })
}

/// 前の行の式の続きから始まる行か。
fn continues_from_above(next: &str) -> bool {
    ["->", "?", "&&", "||", "??", "+ ", "- ", "* ", ": ", "= "]
        .iter()
        .any(|start| next.starts_with(start))
        || (next.starts_with('.') && !next.starts_with("..."))
}

/// `;` を書かない流儀のファイルか。`line` は数えない。
fn omits_semicolons(text: &str, line: &Line) -> bool {
    let (mut with, mut without) = (0, 0);
    for other in text[..line.start].lines().chain(text[line.end..].lines()) {
        let other = other.trim();
        if other.ends_with(';') {
            with += 1;
        } else if ["const", "let", "import", "return", "export"].contains(&first_word(other))
            && !other.ends_with(['{', '(', '[', ',', '>', '=', '}'])
        {
            without += 1;
        }
    }
    without > with
}

/// この行で開いて、後の行でも閉じていない括弧。
fn unclosed(line: &Line, at_end: &Scanner) -> Vec<char> {
    let mut opened: Vec<(usize, char)> = at_end
        .open
        .iter()
        .filter(|(at, _)| *at >= line.start)
        .copied()
        .collect();
    let mut after = at_end.clone();
    after.state = State::Code;
    let mut at = line.end;
    while let Some(innermost) = opened.last()
        && let Some(ch) = line.text[at..].chars().next()
    {
        if after.state == State::Code
            && matches!(ch, ')' | ']' | '}')
            && after.open.last() == Some(innermost)
        {
            // 合わない括弧で閉じられるなら、閉じ忘れている。
            if closer(innermost.1) != ch {
                break;
            }
            opened.pop();
        }
        at += after.step(line.text, at, ch);
    }
    opened.into_iter().map(|(_, open)| open).collect()
}

//! 関数・メソッドの補完を確定したときに入れる `()`。
//!
//! rust-analyzer・clangd・gopls・Dart はスニペットで `()` まで返すので、入れてはいけない所でだけ外す。
//! TypeScript・php-taso-lsp・ty は名前しか返さないので、候補の種類とカーソルの前後から決めて足す。
//! 書きかけのコードなので、構文木でなくカーソルの前後の字句だけで判断する。

use gpui_kit::component::input::Rope;
use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, InsertTextFormat, ParameterLabel,
    SignatureHelp,
};

use super::completion_items::{is_word, word_before};

/// カーソルの前と後ろを見る長さ（文字）。
const LOOK_BEHIND: usize = 4096;
const LOOK_AHEAD: usize = 64;

/// 型引数を書くことが多いので、`new` の後でも `()` を入れない TypeScript のクラス。
const GENERIC_CLASSES: [&str; 6] = ["Map", "Set", "WeakMap", "WeakSet", "Promise", "Array"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Syntax {
    Rust,
    /// C と C++。
    C,
    Go,
    /// 関数を値として渡す所は、サーバーが見分ける。
    Dart,
    /// JavaScript と TypeScript。
    Script,
    /// PHP と Blade。
    Php,
    Python,
}

/// 補完する所の前後。
#[derive(Debug)]
pub struct CallSite {
    syntax: Syntax,
    /// 打ちかけの語より前。
    before: String,
    /// カーソルより後ろの、同じ行。
    after: String,
}

impl CallSite {
    /// 呼び出しを扱う言語でなければ `None`。
    pub fn new(text: &Rope, offset: usize, language: &str) -> Option<Self> {
        let syntax = match language {
            "rust" => Syntax::Rust,
            "c" | "cpp" => Syntax::C,
            "go" => Syntax::Go,
            "dart" => Syntax::Dart,
            "typescript" | "tsx" | "javascript" => Syntax::Script,
            "php" | "blade" => Syntax::Php,
            "python" => Syntax::Python,
            _ => return None,
        };
        let start = offset - word_before(text, offset).len();
        let from = text
            .chars_at(start)
            .reversed()
            .take(LOOK_BEHIND)
            .map(char::len_utf8)
            .sum::<usize>();
        let after = text.chars_at(offset);
        Some(Self {
            syntax,
            before: text.slice(start - from..start).to_string(),
            after: after
                .take_while(|ch| *ch != '\n')
                .take(LOOK_AHEAD)
                .collect(),
        })
    }

    /// 引数の始まりにいるので、そこが関数を受け取るかを尋ねる意味があるか。rust-analyzer・gopls・Dart は自分で
    /// 見分け、PHP は名前だけでは関数を渡せない。
    pub fn may_pass_function(&self) -> bool {
        matches!(self.syntax, Syntax::C | Syntax::Script | Syntax::Python)
            && self.path_start().trim_end().ends_with(['(', ','])
    }

    /// `item`（置き換える範囲は付けておく）を、`()` まで入れるスニペットか、名前だけの候補にする。
    /// `detail` は、後から尋ねた候補の説明。`passes_function` は、関数を受け取る引数の所か。
    pub fn complete(
        &self,
        mut item: CompletionItem,
        detail: Option<&str>,
        passes_function: bool,
    ) -> CompletionItem {
        let is_snippet = item.insert_text_format == Some(InsertTextFormat::SNIPPET);
        let Some(new_text) = new_text(&mut item).map(|text| text.clone()) else {
            return item;
        };
        let changed = match self.syntax {
            Syntax::Rust | Syntax::C | Syntax::Go | Syntax::Dart if is_snippet => {
                self.shorten(&item, &new_text, passes_function)
            }
            Syntax::Script | Syntax::Php | Syntax::Python
                if !is_snippet && !new_text.contains('(') =>
            {
                self.is_call(&item, passes_function).then(|| {
                    let detail = detail.or(item.detail.as_deref());
                    let takes = detail.and_then(|detail| takes_arguments(detail, &item.label));
                    call(&escaped(&new_text), takes)
                })
            }
            _ => None,
        };
        if let Some(changed) = changed {
            if let Some(new_text) = self::new_text(&mut item) {
                *new_text = changed;
            }
            item.insert_text_format = Some(InsertTextFormat::SNIPPET);
        }
        item
    }

    /// rust-analyzer・clangd・gopls・Dart のスニペット `snippet` のうち、入れる部分。エディタは入力する場所を
    /// 巡れないので、引数の仮の名前と、文の形（`match $1 {…}`）は入れない。
    fn shorten(
        &self,
        item: &CompletionItem,
        snippet: &str,
        passes_function: bool,
    ) -> Option<String> {
        let kind = item.kind?;
        let is_statement = kind == CompletionItemKind::KEYWORD
            || (self.syntax == Syntax::C && kind == CompletionItemKind::SNIPPET);
        if is_statement {
            let end = snippet.find(['$', ';', '{', '\n']).unwrap_or(snippet.len());
            let word = snippet[..end].trim_end_matches([' ', '(', '"', '<']);
            return Some(word.to_owned());
        }
        let is_callable = matches!(
            kind,
            CompletionItemKind::FUNCTION
                | CompletionItemKind::METHOD
                | CompletionItemKind::CONSTRUCTOR
                | CompletionItemKind::ENUM_MEMBER
        );
        if !is_callable {
            return None;
        }
        let (name, rest) = snippet.split_once('(')?;
        let (arguments, end) = rest.rsplit_once(')')?;
        // トレイトのメソッドの定義（`fn f(&self) {…}`）などは、そのまま入れる。
        if name.contains(['$', '{', '[', ' ']) || !matches!(end, "" | "$0") {
            return None;
        }
        if self.is_called() || (self.syntax == Syntax::C && self.is_c_value(passes_function)) {
            return Some(name.to_owned());
        }
        Some(call(name, Some(!arguments.is_empty())))
    }

    /// すでに `(` が続くか、語の途中なので、`()` を足せないか。
    fn is_called(&self) -> bool {
        self.after.trim_start_matches(' ').starts_with('(')
            || self.after.starts_with("::<")
            || self.after.starts_with(is_word)
            || (self.syntax == Syntax::Script && self.after.starts_with(['<', '`']))
    }

    /// `a.b.` や `App\` のような、名前の前の部分を除いたところ。
    fn path_start(&self) -> &str {
        self.before.trim_end_matches(|ch| {
            is_word(ch)
                || match self.syntax {
                    Syntax::Script => matches!(ch, '.' | '?' | '$' | '#'),
                    Syntax::Php => ch == '\\',
                    Syntax::Python => ch == '.',
                    Syntax::Rust | Syntax::C | Syntax::Go | Syntax::Dart => false,
                }
        })
    }

    /// 名前しか返さないサーバーの候補 `item` が、ここで呼び出すものか。
    fn is_call(&self, item: &CompletionItem, passes_function: bool) -> bool {
        if self.is_called() {
            return false;
        }
        let Some(kind) = item.kind else {
            return false;
        };
        match self.syntax {
            Syntax::Php => self.is_php_call(kind, &item.label),
            Syntax::Python => self.is_python_call(kind, passes_function),
            _ => self.is_script_call(kind, &item.label, passes_function),
        }
    }

    fn is_php_call(&self, kind: CompletionItemKind, name: &str) -> bool {
        let previous = last_word(self.path_start());
        match kind {
            CompletionItemKind::CLASS => previous == "new",
            CompletionItemKind::METHOD => {
                self.before.ends_with("->") || self.before.ends_with("::")
            }
            CompletionItemKind::FUNCTION => {
                !matches!(previous, "function" | "fn" | "new")
                    && !statement(&self.before, &[';', '}', '('])
                        .lines()
                        .any(|line| line.trim_start().starts_with("use "))
            }
            CompletionItemKind::KEYWORD => matches!(name, "isset" | "empty" | "unset"),
            _ => false,
        }
    }

    fn is_python_call(&self, kind: CompletionItemKind, passes_function: bool) -> bool {
        let start = self.path_start();
        let line = self.before.rsplit('\n').next().unwrap_or_default();
        let line = line.trim_start();
        let is_named = line.starts_with('@')
            || matches!(
                line.split(|ch| !is_word(ch)).next(),
                Some("import" | "from" | "def" | "class" | "del" | "global" | "nonlocal")
            );
        // `sorted(names, key=len` のような、関数を渡すことの多い名前付きの引数。
        let is_keyword_argument = start
            .strip_suffix('=')
            .is_some_and(|name| name.ends_with(is_word));
        matches!(
            kind,
            CompletionItemKind::FUNCTION | CompletionItemKind::METHOD
        ) && !passes_function
            && !is_named
            && !is_keyword_argument
            && !is_in_python_import(&self.before)
    }

    fn is_script_call(&self, kind: CompletionItemKind, name: &str, passes_function: bool) -> bool {
        let start = self.path_start();
        let previous = last_word(start);
        if previous == "new" {
            return match kind {
                CompletionItemKind::CLASS | CompletionItemKind::CONSTRUCTOR => true,
                // `Date` など、型の定義では変数になっているもの。
                CompletionItemKind::VARIABLE => {
                    name.starts_with(char::is_uppercase) && !GENERIC_CLASSES.contains(&name)
                }
                _ => false,
            };
        }
        let is_accessed = self.before.ends_with('.') && !self.before.ends_with("..");
        let is_callable = match kind {
            CompletionItemKind::FUNCTION => true,
            // クラスやオブジェクトの中では、定義する名前。
            CompletionItemKind::METHOD => is_accessed,
            _ => false,
        };
        let is_named = matches!(
            previous,
            "function"
                | "class"
                | "interface"
                | "extends"
                | "implements"
                | "typeof"
                | "keyof"
                | "type"
                | "as"
                | "import"
                | "export"
                | "default"
                | "const"
                | "let"
                | "var"
        );
        is_callable
            && !passes_function
            && !is_named
            // JSX のタグ。
            && !start.ends_with(['<', '/'])
            && !is_in_module_names(&self.before)
            && !is_assigned_to_function(start)
            && !is_event_attribute(start)
            && (is_accessed || !is_object_member(start))
    }

    /// C の関数を、呼ばずに値として使う所か。
    fn is_c_value(&self, passes_function: bool) -> bool {
        let before = self.before.trim_end();
        let line = before.rsplit('\n').next().unwrap_or_default();
        let directive = line.trim_start().strip_prefix('#').map(str::trim_start);
        if let Some(directive) = directive {
            return ["ifdef", "ifndef", "undef"].contains(&directive)
                || directive
                    .trim_end_matches('(')
                    .trim_end()
                    .ends_with("defined");
        }
        if let Some(rest) = before.strip_suffix('&') {
            // `a & f()` と `a && f()` は、アドレスでない。
            let rest = rest.trim_end();
            return last_word(rest) == "return"
                || !rest.ends_with(|ch| is_word(ch) || matches!(ch, ')' | ']' | '&'));
        }
        let Some(target) = assigned(line) else {
            return passes_function;
        };
        // `int (*f)(int) = …` と `.open = …`。
        target
            .split_once("(*")
            .is_some_and(|(_, rest)| rest.contains(")("))
            || target
                .rsplit([',', '{'])
                .next()
                .is_some_and(|member| member.trim_start().starts_with('.'))
    }
}

/// 確定すると入る文字。
fn new_text(item: &mut CompletionItem) -> Option<&mut String> {
    Some(match item.text_edit.as_mut()? {
        CompletionTextEdit::Edit(edit) => &mut edit.new_text,
        CompletionTextEdit::InsertAndReplace(edit) => &mut edit.new_text,
    })
}

/// `name` の呼び出し。引数がないと分かっていれば、カーソルを後ろに置く。
pub fn call(name: &str, takes_arguments: Option<bool>) -> String {
    if takes_arguments == Some(false) {
        format!("{name}()$0")
    } else {
        format!("{name}($0)")
    }
}

/// スニペットの中で、そのままの文字になるようにする。
pub fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace('$', "\\$")
}

/// 候補の説明（`function f(a: number): void`・`(method) K.f(): void`・`K::f($a)`）から、引数が
/// あるかを読む。分からなければ `None`。
fn takes_arguments(detail: &str, name: &str) -> Option<bool> {
    // TypeScript 7 は、型引数のあるクラスの引数を答えない。
    if detail.starts_with("constructor ") && detail.ends_with("(): any") {
        return None;
    }
    let is_overloaded = detail.contains(" overload");
    detail.match_indices(name).find_map(|(at, name)| {
        if detail[..at].ends_with(is_word) {
            return None;
        }
        let arguments = after_type_parameters(&detail[at + name.len()..]).strip_prefix('(')?;
        Some(is_overloaded || !arguments.trim_start().starts_with(')'))
    })
}

/// `<T extends () => void>(…)` の `(` から後ろ。
fn after_type_parameters(text: &str) -> &str {
    if !text.starts_with('<') {
        return text;
    }
    let mut depth = 0_usize;
    let mut previous = ' ';
    for (at, ch) in text.char_indices() {
        match ch {
            '<' => depth += 1,
            '>' if previous != '=' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &text[at + 1..];
        }
        previous = ch;
    }
    ""
}

/// 空白を挟んだ前の語。
fn last_word(text: &str) -> &str {
    let text = text.trim_end();
    &text[text.trim_end_matches(is_word).len()..]
}

/// `ends` のどれかより後ろの、書きかけの文。
fn statement<'a>(before: &'a str, ends: &[char]) -> &'a str {
    before.rfind(ends).map_or(before, |at| &before[at + 1..])
}

/// `import { a, b` か `export { a, b` の、名前の並びの中か。
fn is_in_module_names(before: &str) -> bool {
    let statement = statement(before, &[';', '}', '(', ')', '=']);
    let mut lines = statement.split_inclusive('\n').rev();
    let mut len = 0;
    lines.any(|line| {
        len += line.len();
        let line = line.trim_start();
        let starts = ["import ", "import{", "export {", "export{", "export type {"]
            .iter()
            .any(|start| line.starts_with(start));
        // `from "…"` まで書いてあれば、その文は終わっている（`;` を書かないことがある）。
        starts && !statement[statement.len() - len..].contains(['"', '\''])
    })
}

/// Python の、括弧で複数行にした `from a import (b, c` の中か。
fn is_in_python_import(before: &str) -> bool {
    before
        .rsplit_once('(')
        .is_some_and(|(outer, names)| !names.contains(')') && last_word(outer) == "import")
}

/// `… =` で終わる `text` の、代入される側。比較や `+=` なら `None`。
fn assigned(text: &str) -> Option<&str> {
    text.trim_end()
        .strip_suffix('=')
        .filter(|target| !target.ends_with(|ch: char| "=!<>+-*/%&|^?".contains(ch)))
}

/// `const f: (a: number) => void =` の後か。
fn is_assigned_to_function(before: &str) -> bool {
    let line = before.trim_end().rsplit('\n').next().unwrap_or_default();
    assigned(line)
        .and_then(|target| target.split_once(": ("))
        .is_some_and(|(_, kind)| kind.contains("=>"))
}

/// JSX の `onClick={` の後か。
fn is_event_attribute(before: &str) -> bool {
    let Some(name) = before.trim_end().strip_suffix("={").map(last_word) else {
        return false;
    };
    name.strip_prefix("on")
        .is_some_and(|event| event.starts_with(char::is_uppercase))
}

/// `{ a, b` のような、オブジェクトの項目の始まりか。ブロックの中の文と見分けられなければ `false`。
fn is_object_member(before: &str) -> bool {
    let before = before.trim_end();
    if !before.ends_with(['{', ',']) {
        return false;
    }
    let mut depth = 0_usize;
    let open = before.char_indices().rev().find(|(_, ch)| match ch {
        ')' | ']' | '}' => {
            depth += 1;
            false
        }
        '(' | '[' | '{' if depth > 0 => {
            depth -= 1;
            false
        }
        '(' | '[' | '{' => true,
        _ => false,
    });
    let Some((at, '{')) = open else {
        return false;
    };
    let outer = &before[..at];
    // JSX の `value={f` と、テンプレートの `${f`。
    let is_expression = outer.ends_with(['=', '$']);
    !is_expression
        && (before.ends_with(',')
            || outer.trim_end().ends_with(['(', ',', '=', ':', '[', '?'])
            || matches!(
                last_word(outer),
                "return" | "default" | "const" | "let" | "var"
            ))
}

/// 入力している引数が、関数を受け取るか。
pub fn takes_function(help: &SignatureHelp) -> bool {
    let signature = help
        .signatures
        .get(help.active_signature.unwrap_or(0) as usize);
    let Some(signature) = signature else {
        return false;
    };
    let active = signature
        .active_parameter
        .or(help.active_parameter)
        .unwrap_or(0);
    let parameter = signature
        .parameters
        .as_ref()
        .and_then(|parameters| parameters.get(active as usize));
    match parameter.map(|parameter| &parameter.label) {
        Some(ParameterLabel::Simple(label)) => is_function_parameter(label),
        Some(ParameterLabel::LabelOffsets([start, end])) => {
            let units: Vec<u16> = signature.label.encode_utf16().collect();
            units
                .get(*start as usize..*end as usize)
                .is_some_and(|label| is_function_parameter(&String::from_utf16_lossy(label)))
        }
        None => false,
    }
}

/// 引数の宣言 `label` の型が関数か。C は `int (*f)(int)`、TypeScript は `f: (a: number) => void`、
/// Python は `f: (int, /) -> str`。
fn is_function_parameter(label: &str) -> bool {
    let Some((_, kind)) = label.split_once(": ") else {
        return label.contains("(*");
    };
    let name = &kind[..kind.find(|ch| !is_word(ch)).unwrap_or(kind.len())];
    (kind.starts_with(['(', '<']) && (kind.contains("=>") || kind.contains("->")))
        // 名前の付いた型の中身は、答えに入っていない。
        || ["Handler", "Callback", "Listener"].iter().any(|end| name.ends_with(end))
        || name.starts_with("EventListener")
}

#[cfg(test)]
mod tests;

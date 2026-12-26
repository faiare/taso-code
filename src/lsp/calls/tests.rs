//! 関数の候補を確定したときに入る `()` のテスト。候補の形は、実際のサーバーの答えに合わせる。

use gpui_kit::component::input::{Rope, RopeExt as _};
use lsp_types::{
    CompletionItem, CompletionItemKind as Kind, CompletionTextEdit, InsertTextFormat, SignatureHelp,
};
use serde_json::json;

use super::{CallSite, takes_arguments, takes_function};
use crate::lsp::completion_items::{with_edit, without_snippet};

/// `source` の `‸` で `item` を確定した後の本文。カーソルの位置に `‸` を入れる。
fn accept_with(
    language: &str,
    source: &str,
    item: CompletionItem,
    detail: Option<&str>,
    passes_function: bool,
) -> String {
    let offset = source.find('‸').expect("cursor");
    let text = Rope::from(source.replace('‸', ""));
    let site = CallSite::new(&text, offset, language).expect("a language with calls");
    let item = with_edit(item, &text, offset);
    let item = without_snippet(site.complete(item, detail, passes_function), &text);

    let Some(CompletionTextEdit::Edit(edit)) = item.text_edit else {
        panic!("{:?}", item.text_edit);
    };
    let mut result = text.to_string();
    let start = text.position_to_offset(&edit.range.start);
    let end = text.position_to_offset(&edit.range.end);
    // 足すのは、置き換える範囲の直後だけ。
    let tail: String = item
        .additional_text_edits
        .into_iter()
        .flatten()
        .map(|edit| edit.new_text)
        .collect();
    result.replace_range(start..end, &format!("{}‸{tail}", edit.new_text));
    result
}

fn accept(language: &str, source: &str, item: CompletionItem) -> String {
    accept_with(language, source, item, None, false)
}

fn item(kind: Kind, label: &str) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        kind: Some(kind),
        ..Default::default()
    }
}

fn detailed(kind: Kind, label: &str, detail: &str) -> CompletionItem {
    CompletionItem {
        detail: Some(detail.into()),
        ..item(kind, label)
    }
}

fn snippet(kind: Kind, text: &str) -> CompletionItem {
    CompletionItem {
        insert_text: Some(text.into()),
        insert_text_format: Some(InsertTextFormat::SNIPPET),
        ..item(kind, "label")
    }
}

// ---- Rust ----

#[test]
fn rust_calls_are_inserted_without_the_names_of_the_arguments() {
    let two = snippet(Kind::FUNCTION, "add(${1:a}, ${2:b})$0");
    assert_eq!(accept("rust", "    ad‸;", two), "    add(‸);");
    let none = snippet(Kind::METHOD, "len()$0");
    assert_eq!(accept("rust", "v.le‸", none), "v.len()‸");
    let variant = snippet(Kind::ENUM_MEMBER, "Some(${1:()})$0");
    assert_eq!(accept("rust", "So‸", variant), "Some(‸)");
}

#[test]
fn rust_methods_of_a_trait_are_defined_as_they_are() {
    let define = snippet(Kind::METHOD, "fn need(&self, a: i32) -> i32 {\n    $0\n}");
    assert_eq!(
        accept("rust", "  ‸", define),
        "  fn need(&self, a: i32) -> i32 {\n      ‸\n  }"
    );
}

#[test]
fn rust_macros_keep_their_own_brackets() {
    let print = snippet(Kind::FUNCTION, "println!($0)");
    assert_eq!(accept("rust", "pri‸", print), "println!(‸)");
    let vec = snippet(Kind::FUNCTION, "vec![$0]");
    assert_eq!(accept("rust", "ve‸", vec), "vec![‸]");
}

#[test]
fn rust_names_that_the_server_does_not_call_stay_names() {
    // `use` の中・関数を受け取る所・型では、rust-analyzer が名前だけを返す。
    for (source, kind) in [
        ("use std::fs::re‸;", Kind::FUNCTION),
        ("apply(re‸)", Kind::FUNCTION),
        ("let a: re‸", Kind::STRUCT),
    ] {
        let expected = source.replace("re‸", "read‸");
        assert_eq!(accept("rust", source, item(kind, "read")), expected);
    }
}

#[test]
fn keywords_do_not_bring_the_shape_of_the_statement() {
    for (language, kind, text, expected) in [
        ("rust", Kind::KEYWORD, "match $1 {\n    $0\n}", "match‸"),
        ("rust", Kind::KEYWORD, "let mut $1 = $0;", "let mut‸"),
        ("rust", Kind::KEYWORD, "return;", "return‸"),
        ("rust", Kind::KEYWORD, "self::", "self::‸"),
        (
            "c",
            Kind::SNIPPET,
            "while (${1:expression}) {\n$0\n}",
            "while‸",
        ),
        ("c", Kind::SNIPPET, "return $0;", "return‸"),
    ] {
        assert_eq!(accept(language, "‸", snippet(kind, text)), expected);
    }
}

// ---- C ----

const C_CALL: &str = "add(${1:int a}, ${2:char *b})";

#[test]
fn c_calls_and_macros_with_arguments_get_parentheses() {
    let call = |source| accept("c", source, snippet(Kind::FUNCTION, C_CALL));
    assert_eq!(call("  ad‸;"), "  add(‸);");
    assert_eq!(call("  x = ad‸;"), "  x = add(‸);");
    assert_eq!(call("  x = y & ad‸;"), "  x = y & add(‸);");
    assert_eq!(call("  if (y && ad‸)"), "  if (y && add(‸))");
    assert_eq!(call("  f(ad‸)"), "  f(add(‸))");
    let none = snippet(Kind::FUNCTION, "tick()");
    assert_eq!(accept("c", "ti‸", none), "tick()‸");
    let plain = CompletionItem {
        insert_text_format: Some(InsertTextFormat::PLAIN_TEXT),
        ..item(Kind::TEXT, "MAX")
    };
    assert_eq!(accept("c", "MA‸", plain), "MAX‸");
}

#[test]
fn c_functions_used_as_values_are_not_called() {
    for source in [
        "g = &ad‸;",
        "return &ad‸;",
        "int (*g)(int, char *) = ad‸;",
        "struct ops o = { .open = ad‸ };",
        "#ifdef ad‸",
        "#if defined(ad‸",
        "ad‸(1, 0);",
    ] {
        assert_eq!(
            accept("c", source, snippet(Kind::FUNCTION, C_CALL)),
            source.replace("ad‸", "add‸"),
        );
    }
    let passed = snippet(Kind::FUNCTION, C_CALL);
    assert_eq!(
        accept_with("c", "apply(ad‸)", passed, None, true),
        "apply(add‸)"
    );
}

// ---- TypeScript ----

/// `run` という関数の候補を、`source` で確定する。
fn run_function(source: &str) -> String {
    let detail = Some("function run(a: number): void");
    accept_with("tsx", source, item(Kind::FUNCTION, "run"), detail, false)
}

#[test]
fn typescript_calls_place_the_cursor_by_the_arguments() {
    assert_eq!(run_function("ru‸;"), "run(‸);");
    let detail = Some("(method) K.stop(): void");
    let stop = || item(Kind::METHOD, "stop");
    assert_eq!(
        accept_with("typescript", "k.st‸", stop(), detail, false),
        "k.stop()‸"
    );
    assert_eq!(
        accept_with("typescript", "k?.st‸", stop(), detail, false),
        "k?.stop()‸"
    );
    // 引数が分からなければ、間に置く（`)` を打てば抜けられる）。
    assert_eq!(accept("javascript", "k.st‸", stop()), "k.stop(‸)");
}

#[test]
fn typescript_calls_are_made_inside_expressions_and_blocks() {
    for source in [
        "f(ru‸)",
        "const a = ru‸",
        "if (a) { ru‸ }",
        "() => { ru‸ }",
        "() => ru‸",
        "[...ru‸]",
        "`${ru‸}`",
        "<a title={ru‸} />",
        "import a from './a'\nru‸",
        "export { a };\nru‸",
        "a === ru‸",
    ] {
        assert_eq!(
            run_function(source),
            source.replace("ru‸", "run(‸)"),
            "{source}"
        );
    }
}

#[test]
fn typescript_functions_used_as_names_or_values_are_not_called() {
    for source in [
        "ru‸(1)",
        "ru‸<string>(1)",
        "ru‸ner",
        "import { ru‸ } from './a'",
        "import {\n  a,\n  ru‸\n} from './a'",
        "export { a, ru‸ }",
        "export default ru‸",
        "type A = typeof ru‸",
        "function ru‸",
        "<ru‸ />",
        "</ru‸>",
        "<a.ru‸ />",
        "<a onClick={ru‸} />",
        "const f: (a: number) => void = ru‸",
        "f({ a, ru‸ })",
        "const o = { ru‸ }",
        "return { ru‸ }",
        "const { ru‸ } = o",
    ] {
        assert_eq!(
            run_function(source),
            source.replace("ru‸", "run‸"),
            "{source}"
        );
    }
    let passed = item(Kind::FUNCTION, "run");
    assert_eq!(
        accept_with("typescript", "[1].map(ru‸)", passed, None, true),
        "[1].map(run‸)"
    );
}

#[test]
fn typescript_methods_being_defined_are_not_called() {
    for source in ["class A extends B { st‸ }", "const a: B = { st‸ }"] {
        assert_eq!(
            accept("typescript", source, item(Kind::METHOD, "stop")),
            source.replace("st‸", "stop‸")
        );
    }
}

#[test]
fn typescript_classes_are_called_only_after_new() {
    let class = || item(Kind::CLASS, "Klass");
    let new = |detail| accept_with("typescript", "new Kl‸", class(), Some(detail), false);
    assert_eq!(new("constructor Klass(): Klass"), "new Klass()‸");
    assert_eq!(new("constructor Klass<T>(a: T): Klass<T>"), "new Klass(‸)");
    assert_eq!(new("constructor Klass(): any"), "new Klass(‸)");
    assert_eq!(accept("typescript", "let a: Kl‸", class()), "let a: Klass‸");

    let variable = |label| accept("typescript", "new ‸", item(Kind::VARIABLE, label));
    assert_eq!(variable("Date"), "new Date(‸)");
    // 型引数を書く。
    assert_eq!(variable("Map"), "new Map‸");
    // `new a.B` の途中。
    assert_eq!(variable("a"), "new a‸");
}

#[test]
fn a_dollar_in_a_name_is_inserted_as_it_is() {
    let dollar = CompletionItem {
        insert_text: Some("$run".into()),
        ..item(Kind::FUNCTION, "$run")
    };
    assert_eq!(accept("typescript", "$r‸", dollar), "$run(‸)");
}

// ---- PHP ----

#[test]
fn php_calls_place_the_cursor_by_the_arguments() {
    let function = detailed(Kind::FUNCTION, "far", "function App\\far(int $a): int");
    assert_eq!(
        accept("php", "<?php fa‸;", function.clone()),
        "<?php far(‸);"
    );
    assert_eq!(
        accept("blade", "{{ fa‸ }}", function.clone()),
        "{{ far(‸) }}"
    );
    assert_eq!(accept("php", "f(fa‸)", function), "f(far(‸))");
    let none = || detailed(Kind::METHOD, "stop", "App\\K::stop()");
    for source in ["$k->st‸;", "$k?->st‸;", "K::st‸;"] {
        assert_eq!(
            accept("php", source, none()),
            source.replace("st‸", "stop()‸")
        );
    }
    assert_eq!(
        accept("php", "if (iss‸", item(Kind::KEYWORD, "isset")),
        "if (isset(‸)"
    );
    assert_eq!(
        accept("php", "fore‸", item(Kind::KEYWORD, "foreach")),
        "foreach‸"
    );
}

#[test]
fn php_names_are_not_called_in_imports_and_definitions() {
    for source in [
        "<?php\nuse function App\\fa‸;",
        "<?php\nuse function App\\{a, fa‸};",
        "function fa‸",
        "fa‸(1)",
        "fa‸(...)",
    ] {
        let function = detailed(Kind::FUNCTION, "far", "function App\\far(int $a): int");
        assert_eq!(
            accept("php", source, function),
            source.replace("fa‸", "far‸"),
            "{source}"
        );
    }
    let closure = detailed(Kind::FUNCTION, "far", "function far($a)");
    let source = "use A;\n$f = function () use ($x) { fa‸ }";
    assert_eq!(
        accept("php", source, closure),
        source.replace("fa‸", "far(‸)")
    );
}

#[test]
fn php_classes_are_called_only_after_new() {
    let class = || detailed(Kind::CLASS, "User", "App\\User");
    assert_eq!(accept("php", "$a = new Us‸;", class()), "$a = new User(‸);");
    assert_eq!(
        accept("php", "new \\App\\Us‸", class()),
        "new \\App\\User(‸)"
    );
    assert_eq!(accept("php", "Us‸::find()", class()), "User‸::find()");
    assert_eq!(accept("php", "use App\\Us‸;", class()), "use App\\User‸;");
}

// ---- 説明と引数 ----

#[test]
fn whether_there_are_arguments_is_read_from_the_description() {
    for (detail, expected) in [
        ("function run(): void", Some(false)),
        ("function App\\run(): int", Some(false)),
        ("function run<T extends () => void>(a: T): void", Some(true)),
        ("function run<T>(): T", Some(false)),
        ("function run(): void (+1 overload)", Some(true)),
        (
            "function rerun(a: number): void\nfunction run(): void",
            Some(false),
        ),
        ("Add import from \"./run\"", None),
        ("App\\run", None),
    ] {
        assert_eq!(takes_arguments(detail, "run"), expected, "{detail}");
    }
}

fn help(value: serde_json::Value) -> SignatureHelp {
    serde_json::from_value(value).expect("signature help")
}

#[test]
fn a_parameter_of_a_function_type_is_recognized() {
    for (label, expected) in [
        ("callbackfn: (value: number) => unknown", true),
        ("onfulfilled?: ((value: number) => void) | null", true),
        ("handler: TimerHandler", true),
        ("listener: EventListenerOrEventListenerObject", true),
        ("int (*f)(int, char *)", true),
        ("a: number", false),
        ("options: { done: () => void }", false),
        ("int *a", false),
    ] {
        let help = help(json!({
            "signatures": [{"label": format!("f({label})"), "parameters": [{"label": label}]}],
            "activeSignature": 0, "activeParameter": 0
        }));
        assert_eq!(takes_function(&help), expected, "{label}");
    }
}

#[test]
fn the_active_parameter_may_be_given_as_a_range_of_the_signature() {
    let help = |active: u32| {
        help(json!({
            "signatures": [{
                "label": "f(a: number, b: () => void)",
                "parameters": [{"label": [2, 11]}, {"label": [13, 26]}]
            }],
            "activeSignature": 0, "activeParameter": active
        }))
    };
    assert!(!takes_function(&help(0)));
    assert!(takes_function(&help(1)));
    // 宣言より多い引数。
    assert!(!takes_function(&help(2)));
    assert!(!takes_function(&SignatureHelp {
        signatures: Vec::new(),
        active_signature: None,
        active_parameter: None,
    }));
}

// ---- Go ----

#[test]
fn go_calls_are_inserted_without_the_names_of_the_arguments() {
    let print = snippet(Kind::FUNCTION, "Print(${1:})");
    assert_eq!(accept("go", "  Pri‸", print.clone()), "  Print(‸)");
    assert_eq!(accept("go", "  Pri‸(a)", print), "  Print‸(a)");
    let zero = snippet(Kind::METHOD, "zero()");
    assert_eq!(accept("go", "k.ze‸", zero.clone()), "k.zero()‸");
    assert_eq!(accept("go", "k.ze‸()", zero), "k.zero‸()");
}

// ---- Dart ----

#[test]
fn dart_calls_are_inserted_without_the_names_of_the_arguments() {
    let add = snippet(Kind::FUNCTION, "add(${0:a})");
    assert_eq!(accept("dart", "  ad‸;", add.clone()), "  add(‸);");
    assert_eq!(accept("dart", "  ad‸(1);", add), "  add‸(1);");
    let zero = snippet(Kind::METHOD, "zero()");
    assert_eq!(accept("dart", "k.ze‸", zero), "k.zero()‸");
    let named = snippet(
        Kind::CONSTRUCTOR,
        "ErrorText(errors: ${1:errors}, name: ${2:name})",
    );
    assert_eq!(accept("dart", "Err‸", named), "ErrorText(‸)");
    // 値として渡す所では、サーバーがスニペットにしない。
    let passed = item(Kind::FUNCTION, "add");
    assert_eq!(accept("dart", "apply(ad‸)", passed), "apply(add‸)");
}

// ---- C++ ----

#[test]
fn cpp_calls_are_made_in_the_same_way_as_c_calls() {
    let call = |source| accept("cpp", source, snippet(Kind::FUNCTION, C_CALL));
    assert_eq!(call("  ad‸;"), "  add(‸);");
    assert_eq!(call("  x = y & ad‸;"), "  x = y & add(‸);");
    assert_eq!(call("g = &ad‸;"), "g = &add‸;");
    assert_eq!(call("ad‸(1, 0);"), "add‸(1, 0);");
    let passed = snippet(Kind::FUNCTION, C_CALL);
    assert_eq!(
        accept_with("cpp", "apply(ad‸)", passed, None, true),
        "apply(add‸)"
    );
}

// ---- Python ----

fn greet(detail: &str) -> CompletionItem {
    detailed(Kind::FUNCTION, "greet", detail)
}

#[test]
fn python_calls_place_the_cursor_by_the_arguments() {
    let none = || greet("def greet() -> str");
    let one = || greet("def greet(name: str) -> str");
    for source in ["gre‸", "x = gre‸", "print(gre‸)", "    gre‸"] {
        assert_eq!(
            accept("python", source, none()),
            source.replace("gre‸", "greet()‸"),
            "{source}"
        );
        assert_eq!(
            accept("python", source, one()),
            source.replace("gre‸", "greet(‸)"),
            "{source}"
        );
    }
    let method = detailed(Kind::METHOD, "greet", "def greet() -> str");
    assert_eq!(accept("python", "k.gre‸", method), "k.greet()‸");
}

#[test]
fn python_functions_used_as_names_or_values_are_not_called() {
    for source in [
        "from x import gre‸",
        "from x import a, gre‸",
        "import gre‸",
        "def gre‸",
        "    def gre‸",
        "@gre‸",
        "    @gre‸",
        "sorted(names, key=gre‸",
        "gre‸(1)",
    ] {
        assert_eq!(
            accept("python", source, greet("def greet(name: str) -> str")),
            source.replace("gre‸", "greet‸"),
            "{source}"
        );
    }
    let passed = greet("def greet(name: str) -> str");
    assert_eq!(
        accept_with("python", "map(gre‸, names)", passed, None, true),
        "map(greet‸, names)"
    );
}

#[test]
fn python_names_in_a_parenthesized_import_are_not_called() {
    let source = "from x import (\n    a,\n    gre‸\n)";
    assert_eq!(
        accept("python", source, greet("def greet() -> str")),
        source.replace("gre‸", "greet‸")
    );
}

#[test]
fn python_classes_are_not_called() {
    let class = item(Kind::CLASS, "Greeter");
    assert_eq!(accept("python", "x = Gre‸", class), "x = Greeter‸");
}

#[test]
fn a_parameter_of_a_python_callable_type_is_recognized() {
    for (label, expected) in [
        ("func: (_T1, /) -> _S", true),
        ("iterable: Iterable[_T1]", false),
    ] {
        let help = help(json!({
            "signatures": [{"label": format!("map({label})"), "parameters": [{"label": label}]}],
            "activeSignature": 0, "activeParameter": 0
        }));
        assert_eq!(takes_function(&help), expected, "{label}");
    }
}

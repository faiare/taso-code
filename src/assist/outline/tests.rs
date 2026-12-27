use std::fmt::Write as _;
use std::time::{Duration, Instant};

use super::super::AssistLanguage::{self, CSharp, Java, Kotlin};
use super::*;

/// カーソルの位置の印。
const CURSOR: char = '¦';

fn at_cursor(marked: &str) -> (String, usize) {
    let offset = marked.find(CURSOR).unwrap();
    (marked.replace(CURSOR, ""), offset)
}

/// 宣言の一覧。1 行に 1 つ、種類と名前。
fn listed(source: &str, language: AssistLanguage) -> String {
    let mut listed = String::new();
    for declaration in Outline::read(source, language).declarations {
        let kind = match declaration.kind {
            DeclarationKind::Type => "type",
            DeclarationKind::TypeParameter => "type-parameter",
            DeclarationKind::Function if declaration.takes_arguments => "function(…)",
            DeclarationKind::Function => "function()",
            DeclarationKind::Property => "property",
            DeclarationKind::EnumMember => "enum-member",
            DeclarationKind::Parameter => "parameter",
            DeclarationKind::Variable => "variable",
        };
        assert_eq!(&source[declaration.range.clone()], declaration.name);
        writeln!(listed, "{kind} {}", declaration.name).unwrap();
    }
    listed
}

/// 印の位置で見える名前。内側が先。
fn visible(marked: &str, language: AssistLanguage) -> Vec<String> {
    let (source, offset) = at_cursor(marked);
    Outline::read(&source, language)
        .visible_at(offset)
        .into_iter()
        .map(|declaration| declaration.name.clone())
        .collect()
}

#[track_caller]
fn assert_visible(marked: &str, language: AssistLanguage, seen: &[&str], hidden: &[&str]) {
    let names = visible(marked, language);
    for name in seen {
        assert!(
            names.iter().any(|it| it == name),
            "{name} が見えない: {names:?}\n{marked}"
        );
    }
    for name in hidden {
        assert!(
            names.iter().all(|it| it != name),
            "{name} が見える: {names:?}\n{marked}"
        );
    }
}

/// 印の位置の名前の移動先。`行番号:種類` の並び。
fn targets(marked: &str, language: AssistLanguage) -> Vec<(usize, DeclarationKind)> {
    let (source, offset) = at_cursor(marked);
    Outline::read(&source, language)
        .definitions(&source, offset)
        .into_iter()
        .map(|it| (source[..it.range.start].matches('\n').count() + 1, it.kind))
        .collect()
}

fn place(marked: &str, language: AssistLanguage) -> Place {
    let (source, offset) = at_cursor(marked);
    place_at(&source, offset, language)
}

#[track_caller]
fn assert_places(language: AssistLanguage, expected: &Place, cases: &[&str]) {
    for case in cases {
        assert_eq!(place(case, language), *expected, "{case}");
    }
}

fn member(qualifier: &str) -> Place {
    Place::Member {
        qualifier: Some(qualifier.to_owned()),
    }
}

const JAVA: &str = r#"package com.example.app;

import java.util.List;
import java.util.function.*;
import static java.lang.Math.max;

@Entity(name = "users")
public sealed class User<T extends Comparable<T>> extends Base implements Shape permits Admin {
    private static final int MAX_SIZE = 0x1F, MIN = 1;
    private final Map<String, List<int[]>> items = new HashMap<>();

    public User(String name) { this.name = name; }

    @Override
    public <R> R accept(Visitor<R> visitor, final int... rest) throws IOException {
        var text = "it's";
        for (int i = 0, n = 3; i < n; i++) { continue; }
        for (String item : items.keySet()) use(item);
        try (var in = open(); Reader reader = wrap(in)) {
            in.read();
        } catch (IOException | RuntimeException error) {
            throw error;
        }
        BiFunction<Integer, String, String> f = (count, label) -> label + count;
        Runnable task = () -> { int inner = 1; };
        list.forEach(entry -> print(entry));
        if (visitor instanceof Admin admin && !admin.isActive()) return null;
        return switch (kind) {
            case Circle circle -> circle.area();
            case Point(int px, var py) when px > 0 -> px;
            default -> { yield true; }
        };
    }

    abstract int size();
    record Point(int x, int y) {}
    enum Color { RED, GREEN(1) { void paint() {} }; private int code; Color() {} }
    interface Shape { double area(); }
    @interface Marker { String value() default ""; }
}
"#;

#[test]
fn java_declarations() {
    assert_eq!(
        listed(JAVA, Java),
        "type User
type-parameter T
property MAX_SIZE
property MIN
property items
function(…) User
parameter name
type-parameter R
function(…) accept
parameter visitor
parameter rest
variable text
variable i
variable n
variable item
variable in
variable reader
variable error
variable f
variable count
variable label
variable task
variable inner
variable entry
variable admin
variable circle
variable px
variable py
function() size
type Point
property x
property y
type Color
enum-member RED
enum-member GREEN
function() paint
property code
function() Color
type Shape
function() area
type Marker
function() value
"
    );
}

const KOTLIN: &str = r#"@file:JvmName("Main")
package com.example

import kotlin.math.max
import kotlin.collections.List as KList

typealias Handler = (Int) -> Unit
const val LIMIT = 10
val String.shout: String get() = uppercase()

data class User<T>(val name: String, private var age: Int = 1, extra: T) : Base(), Shape {
    companion object { const val MAX = 10L }
    override fun area(scale: Double): Double? = scale * 1.5
    var total: Int
        get() = field
        private set(value) { field = value }
    constructor(id: Long) : this("a")
    init { val ready = true }
}

enum class Color(val code: Int) { RED(1), GREEN(2) { override fun paint() {} }; fun paint() {} }
sealed interface Shape
object Registry { fun <K, V> Map<K, V>.first(): K? = null }

suspend inline fun <reified R> load(crossinline block: suspend () -> R, count: Int = 1): R where R : Any {
    val data = "plain $name and ${items.map { part -> part }}"
    val (left, right: Int) = pair
    for ((index, item) in items.withIndex()) { println(item) }
    for (i in 0..<10) println(i)
    try { run() } catch (error: Exception) { throw error }
    items.fold(0) { sum, (key, value) -> sum + value }
    val shape = object : Shape { val side = 1 }
    fun local(x: Int) = x
    val lazyValue by lazy { 1 }
    return when (val found = data) { is Int -> found; else -> null }
}
"#;

#[test]
fn kotlin_declarations() {
    assert_eq!(
        listed(KOTLIN, Kotlin),
        "type KList
type Handler
property LIMIT
property shout
type User
type-parameter T
property name
property age
parameter extra
property MAX
function(…) area
parameter scale
property total
parameter value
parameter id
variable ready
type Color
property code
enum-member RED
enum-member GREEN
function() paint
function() paint
type Shape
type Registry
type-parameter K
type-parameter V
function() first
type-parameter R
function(…) load
parameter block
parameter count
variable data
variable part
variable left
variable right
variable index
variable item
variable i
variable error
variable sum
variable key
variable value
variable shape
property side
function(…) local
parameter x
variable lazyValue
variable found
"
    );
}

const CSHARP: &str = r#"#nullable enable
using System.Collections.Generic;
using static System.Math;
using Names = System.Collections.Generic.List<string>;
namespace Example.App;

[Obsolete("old"), Serializable]
public partial class User<T>(int seed) : Base, IShape where T : class, new()
{
    private const int MaxSize = 0x1F, Max = 1;
    private readonly List<string> _items = new();
    public string? Name { get; private set; } = null;
    public User Parent => this;
    public event EventHandler<int>? Changed;
    public delegate TResult Map<TResult>(int input);
    public int this[int position] { get => _items[position]; set { } }

    public User(string name) : base(name) => Name = name;
    ~User() { }
    public static User operator +(User a, User b) => a;
    void IShape.Draw(int depth) { }
    public (int Low, int High) Range() => (1, 2);
    public (int Start, int End)? Span { get; }
    private Node* next;
    public new object? Tag => a * b;

    public async Task<TItem> LoadAsync<TItem>([NotNull] TItem first, params int[] values) where TItem : class
    {
        var total = 1;
        foreach (var item in values) { if (item is > 0 and not 5) continue; }
        foreach (var (key, value) in map) Use(key);
        if (Parse(text, out var parsed) && thing is Circle { Radius: var radius } circle) { }
        var (left, right) = pair;
        (int low, string high) = Read();
        using var stream = Open();
        using (var reader = Open()) { }
        try { } catch (IOException error) when (error.Code > 0) { }
        var query = from x in values join y in other on x equals y let z = x + y select new { x, Y = z };
        Func<int, int> twice = n => n * 2;
        Func<int, int, int> add = (a, b) => a + b;
        Action<int> act = delegate (int d) { };
        var kind = shape switch { Square square => square.Side, (var p, _) => p, _ => 0 };
        int Local(int depth) => depth;
        await Task.Delay(1);
        return first;
    }

    public record struct Point(int X, int Y);
    enum Color : byte { Red, Green = Red + 1 }
}
"#;

#[test]
fn csharp_declarations() {
    assert_eq!(
        listed(CSHARP, CSharp),
        "type Names
type User
type-parameter T
parameter seed
property MaxSize
property Max
property _items
property Name
property Parent
property Changed
type Map
type-parameter TResult
parameter input
parameter position
function(…) User
parameter name
parameter a
parameter b
function(…) Draw
parameter depth
function() Range
property Span
property next
property Tag
function(…) LoadAsync
type-parameter TItem
parameter first
parameter values
variable total
variable item
variable key
variable value
variable parsed
variable radius
variable circle
variable left
variable right
variable low
variable high
variable stream
variable reader
variable error
variable query
variable x
variable y
variable z
variable twice
variable n
variable add
variable a
variable b
variable act
parameter d
variable kind
variable square
variable p
function(…) Local
parameter depth
type Point
property X
property Y
type Color
enum-member Red
enum-member Green
"
    );
}

#[test]
fn packages_and_imports() {
    let read = |source: &str, language| {
        let outline = Outline::read(source, language);
        let paths: Vec<_> = outline.imports.iter().map(|it| it.path.clone()).collect();
        let line = source[..outline.import_position].matches('\n').count() + 1;
        (outline.package.unwrap_or_default(), paths.join(" "), line)
    };
    let expected = |package: &str, paths: &str, line| (package.to_owned(), paths.to_owned(), line);

    let java = "java.util.List java.util.function.* java.lang.Math.max";
    assert_eq!(read(JAVA, Java), expected("com.example.app", java, 6));
    // 別名を付けたものは、元の名前では使えない。
    let kotlin = expected("com.example", "kotlin.math.max", 6);
    assert_eq!(read(KOTLIN, Kotlin), kotlin);
    let csharp = expected("Example.App", "System.Collections.Generic System.Math", 5);
    assert_eq!(read(CSHARP, CSharp), csharp);

    assert_eq!(
        read("package a;\n\nclass A {}\n", Java),
        expected("a", "", 2)
    );
    assert_eq!(read("/** A */\nclass A {}\n", Java), expected("", "", 1));
    assert_eq!(
        read("import a.B; class A {}\n", Java),
        expected("", "a.B", 1)
    );
    let annotated = "@file:Suppress(\"a\")\n\nclass A\n";
    assert_eq!(read(annotated, Kotlin), expected("", "", 2));
    assert_eq!(read("package a", Kotlin), expected("a", "", 1));
    let directive = "#nullable enable\nnamespace A;\nclass B {}\n";
    assert_eq!(read(directive, CSharp), expected("A", "", 2));
    let nested = "namespace A.B {\n    using System;\n    class C { }\n}\n";
    assert_eq!(read(nested, CSharp), expected("A.B", "System", 3));
    // 文の `using` は、名前空間ではない。
    assert_eq!(
        read("using var a = b;\nusing (c) { }\n", CSharp),
        expected("", "", 1)
    );

    let outline = Outline::read(JAVA, Java);
    let range = outline.imports[0].range.clone();
    assert_eq!(&JAVA[range], "import java.util.List;");
}

#[test]
fn java_scopes() {
    let body = |code: &str| {
        format!(
            "class A<T> {{\n  int field;\n  void run(int arg) {{\n{code}\n  }}\n  void later() {{ int other; }}\n}}"
        )
    };
    let seen = |code: &str, names: &[&str], hidden: &[&str]| {
        assert_visible(&body(code), Java, names, hidden);
    };
    seen("¦", &["arg", "field", "run", "later", "A", "T"], &["other"]);
    seen("int a = ¦1; int b;", &["arg"], &["a", "b"]);
    seen("int a = 1, b = ¦2;", &["a"], &["b"]);
    seen("int a = 1;\n¦", &["a"], &[]);
    seen("{ int a = 1; } ¦", &[], &["a"]);
    seen("for (int i = 0; ¦i < 1; i++) {}", &["i"], &[]);
    seen("for (int i = 0; i < 1; i++) { ¦ }", &["i"], &[]);
    seen("for (int i = 0; i < 1; i++) use(¦);", &["i"], &[]);
    seen("for (int i = 0; i < 1; i++) {} ¦", &[], &["i"]);
    seen("for (var x : ¦xs) {}", &[], &["x"]);
    seen("try (var in = open()) { ¦ }", &["in"], &[]);
    seen(
        "try (var in = open()) { } catch (E e) { ¦ }",
        &["e"],
        &["in"],
    );
    seen("call(x -> ¦x, 1);", &["x"], &[]);
    seen("call(x -> x, ¦1);", &[], &["x"]);
    seen("call((x, y) -> { ¦ });", &["x", "y"], &[]);
    seen("if (o instanceof B b && ¦) {}", &["b"], &[]);
    seen("if (o instanceof B b) { ¦ }", &["b"], &[]);
    seen("if (o instanceof B b) { } ¦", &[], &["b"]);
    seen("if (!(o instanceof B b)) return; ¦", &["b"], &[]);
    seen("boolean c = o instanceof B b && ¦b.c;", &["b"], &["c"]);
    seen("boolean c = o instanceof B b; ¦", &["c"], &["b"]);
    seen(
        "switch (o) { case B b -> ¦b; case C c -> c; }",
        &["b"],
        &["c"],
    );
    seen(
        "switch (o) { case B b -> b; case C c -> ¦c; }",
        &["c"],
        &["b"],
    );
    seen(
        "new B() { int own; void go() { ¦ } };",
        &["own", "arg"],
        &[],
    );
    seen("class Local { } ¦", &["Local"], &[]);
    assert_visible("class A { A(int a) { } ¦ }", Java, &["A"], &["a"]);
    assert_visible(
        "record P(int x) { int twice() { return ¦; } }",
        Java,
        &["x"],
        &[],
    );
}

#[test]
fn kotlin_scopes() {
    let body = |code: &str| {
        format!(
            "class A(val prop: Int) {{\n  companion object {{ val LIMIT = 1 }}\n  fun run(arg: Int) {{\n{code}\n  }}\n}}\nval top = 1\nfun after() {{ val other = 1 }}"
        )
    };
    let seen = |code: &str, names: &[&str], hidden: &[&str]| {
        assert_visible(&body(code), Kotlin, names, hidden);
    };
    seen(
        "¦",
        &["arg", "prop", "LIMIT", "run", "top", "after"],
        &["other"],
    );
    seen("val a = ¦1", &[], &["a"]);
    seen("val a = 1\n¦", &["a"], &[]);
    seen("val a = 1\n\n// note\n¦\nval b = 1", &["a"], &["b"]);
    seen("val a = one +\n  ¦two", &[], &["a"]);
    seen("val a = one\n  .two(¦)", &[], &["a"]);
    seen("val a = 1; ¦", &["a"], &[]);
    seen("for (x in ¦xs) {}", &[], &["x"]);
    seen("for (x in xs) { ¦ }", &["x"], &[]);
    seen("for (x in xs) use(¦)", &["x"], &[]);
    seen("for (x in xs) use(x)\n¦", &[], &["x"]);
    seen("xs.map { x -> ¦ }", &["x"], &[]);
    seen("xs.map { x -> x } ¦", &[], &["x"]);
    seen("xs.map { x: (Int) -> Int, y -> ¦ }", &["x", "y"], &["Int"]);
    seen("when (val x = arg) { FOO -> ¦ }", &["x"], &["FOO"]);
    seen("when (val x = arg) { else -> 1 }\n¦", &[], &["x"]);
    seen("fun local(p: Int) = ¦p", &["p", "local"], &[]);
    seen("fun local(p: Int) = p\n¦", &["local"], &["p"]);
    seen("val text = \"${xs.map { x -> ¦ }}\"", &["x"], &["text"]);
    seen(
        "val o = object : B { val own = 1; fun go() { ¦ } }",
        &["own"],
        &["o"],
    );
    assert_visible(
        "fun f(p: Int) = p +\n  1\n\n¦\nfun g() {}",
        Kotlin,
        &["f", "g"],
        &["p"],
    );
}

#[test]
fn csharp_scopes() {
    let body = |code: &str| {
        format!(
            "namespace N\n{{\n  class A<T>\n  {{\n    int Field;\n    void Run(int arg)\n    {{\n{code}\n    }}\n    int Twice(int own) => own;\n  }}\n}}"
        )
    };
    let seen = |code: &str, names: &[&str], hidden: &[&str]| {
        assert_visible(&body(code), CSharp, names, hidden);
    };
    seen("¦", &["arg", "Field", "Twice", "A", "T"], &["own"]);
    seen("var a = ¦1;", &[], &["a"]);
    seen("Parse(out var a); ¦", &["a"], &[]);
    seen("if (Parse(out var a)) { } ¦", &["a"], &[]);
    seen("while (Parse(out var a)) { ¦ }", &["a"], &[]);
    seen("while (Parse(out var a)) { } ¦", &[], &["a"]);
    seen("if (o is B b && ¦) { }", &["b"], &[]);
    seen("if (o is not B b) return; ¦", &["b"], &[]);
    seen("foreach (var x in ¦xs) { }", &[], &["x"]);
    seen("foreach (var x in xs) { ¦ }", &["x"], &[]);
    seen("using (var x = O()) { ¦ }", &["x"], &[]);
    seen("using var x = O(); ¦", &["x"], &[]);
    seen("Use(x => ¦x);", &["x"], &[]);
    seen("Use(async (x, y) => { ¦ });", &["x", "y"], &[]);
    seen(
        "var r = o switch { B b => ¦b, C c => c };",
        &["b"],
        &["c", "r"],
    );
    seen("var r = o switch { B b => b, C c => ¦c };", &["c"], &["b"]);
    seen(
        "switch (o) { case B b: ¦ break; case C c: break; }",
        &["b"],
        &["c"],
    );
    seen(
        "switch (o) { case B b: break; case C c: ¦ break; }",
        &["c"],
        &["b"],
    );
    seen(
        "var q = from x in xs where ¦x > 1 select x;",
        &["x"],
        &["q"],
    );
    seen("var q = from x in xs select x; ¦", &["q"], &["x"]);
    seen(
        "var s = $\"{arg} {xs.Select(x => ¦x)}\";",
        &["x", "arg"],
        &["s"],
    );
    seen("¦ Later(1); void Later(int l) { }", &["Later"], &["l"]);
    assert_visible("class A { int F(int own) => ¦own; }", CSharp, &["own"], &[]);
    assert_visible(
        "class A { int F(int own) => own; ¦ }",
        CSharp,
        &["F"],
        &["own"],
    );
    assert_visible(
        "class A { bool F(object o) => o is B b && ¦b.C; int G; }",
        CSharp,
        &["b"],
        &[],
    );
    assert_visible(
        "class A { bool F(object o) => o is B b; ¦ }",
        CSharp,
        &["F"],
        &["b"],
    );
    assert_visible(
        "class A(int seed) { int F() => ¦; }",
        CSharp,
        &["seed"],
        &[],
    );
    assert_visible(
        "var a = 1;\nRun();\n¦\nvoid Run() { }",
        CSharp,
        &["a", "Run"],
        &[],
    );
}

#[test]
fn inner_names_come_first_and_hide_outer_ones() {
    let source =
        "class A {\n int x;\n void f() {}\n void f(int a) {}\n void g(int x) { int y = 1; ¦ }\n}";
    assert_eq!(visible(source, Java), ["y", "x", "f", "g", "A"]);
    assert_eq!(
        targets(&source.replace('¦', "x¦"), Java),
        [(5, DeclarationKind::Parameter)]
    );
    // Kotlin では、同じブロックでも後のものが隠す。
    let source = "fun f(name: String?) {\n val name = name ?: return\n ¦name\n}";
    assert_eq!(targets(source, Kotlin), [(2, DeclarationKind::Variable)]);
    let source = "fun f(name: String?) {\n val name = ¦name ?: return\n}";
    assert_eq!(targets(source, Kotlin), [(1, DeclarationKind::Parameter)]);
}

#[test]
fn definitions_of_names() {
    use DeclarationKind::{EnumMember, Function, Property, Type};
    let java = "class A {
  int size;
  int size() { return ¦; }
  void add(int a) {}
  void add(String a) {}
  A(int size) {}
  enum Color { RED }
}";
    let at = |code: &str| targets(&java.replace(CURSOR, code), Java);
    assert_eq!(at("si¦ze"), [(2, Property)]);
    assert_eq!(at("size¦()"), [(3, Function)]);
    assert_eq!(at("this.size¦"), [(2, Property)]);
    assert_eq!(at("other.size¦()"), [(3, Function)]);
    assert_eq!(at("add¦(1)"), [(4, Function), (5, Function)]);
    assert_eq!(at("new A¦(1)"), [(1, Type)]);
    assert_eq!(at("Color.RED¦"), [(7, EnumMember)]);
    assert_eq!(at("¦missing"), []);
    assert_eq!(at("\"size¦\""), []);
    assert_eq!(at("1; // size¦\n"), []);
    assert_eq!(at("1¦"), []);
    // 引数とローカル変数は、`.` の後の名前ではない。
    assert_eq!(at("b.a¦"), []);
    // 宣言の名前そのもの。
    assert_eq!(targets("class A { A¦(int a) {} }", Java), [(1, Function)]);

    let kotlin = "fun String.shout() = 1\nfun `long name`() {}\nval x = 1\nval y = \"$x¦\"\nval z = `long¦ name`()";
    assert_eq!(
        targets(&kotlin.replacen("long¦", "long", 1), Kotlin),
        [(3, Property)]
    );
    assert_eq!(
        targets(&kotlin.replacen("x¦", "x", 1), Kotlin),
        [(2, Function)]
    );
    assert_eq!(
        targets("fun String.shout() = 1\nval a = \"\".shout¦()", Kotlin),
        [(1, Function)]
    );
    // ローカル関数は、`.` の後の名前ではない。
    assert_eq!(targets("fun f() {\n fun g() {}\n a.g¦()\n}", Kotlin), []);
    // `import` の中は、ほかのファイルの名前。
    assert_eq!(targets("import a.User¦\nclass User", Kotlin), []);
    let csharp = "class A { void F(int @class) { Use(@cla¦ss, $\"{@class}\"); } }";
    assert_eq!(targets(csharp, CSharp).len(), 1);
}

#[test]
fn java_places_without_names() {
    let nothing = Place::Nothing;
    assert_places(
        Java,
        &nothing,
        &[
            "class A¦",
            "class ¦",
            "interface ¦",
            "enum ¦",
            "record ¦",
            "@interface ¦",
            "class A<¦",
            "class A<T, ¦",
            "class A { public <¦",
            "class A { String ¦",
            "class A { private final List<String> na¦",
            "class A { int[] ¦",
            "class A { void f(int ¦",
            "class A { void f(String a, String ¦",
            "class A { A(String ¦",
            "class A { void f() { String ¦",
            "class A { void f() { var ¦",
            "class A { void f() { for (String ¦",
            "class A { void f() { try { } catch (IOException ¦",
            "class A { void f() { if (o instanceof Foo ¦",
            "class A { @Inject Foo ¦",
            "enum E { ¦",
            "enum E { RED, ¦",
            "class A { String s = \"¦",
            "class A { String s = \"a¦\";",
            "// ¦",
            "// a¦\nclass A {}",
            "/* ¦ */",
            "class A { int a = 1¦",
            "class A { double a = 1.¦",
            "class A { char c = '¦",
            "class A { String s = \"\\¦",
            "class A { String s = \"\"\"\n  ¦",
        ],
    );
}

#[test]
fn kotlin_and_csharp_places_without_names() {
    let nothing = Place::Nothing;
    assert_places(
        Kotlin,
        &nothing,
        &[
            "class ¦",
            "enum class ¦",
            "object ¦",
            "typealias ¦",
            "fun ¦",
            "fun na¦",
            "fun String.¦",
            "fun <T> ¦",
            "fun <¦",
            "val ¦",
            "var na¦",
            "class A<¦",
            "class A(val ¦",
            "fun f(¦",
            "fun f(a: Int, ¦",
            "fun f() { for (¦",
            "fun f() { val (a, ¦",
            "fun f() { try { } catch (¦",
            "enum class E { ¦",
            "enum class E { RED, ¦",
            "val a = \"¦",
            "val a = \"text ¦\"",
            "val a = \"\"\"¦",
            "val a = '¦",
            "/* /* */ ¦",
            "// ¦",
            "val a = 1¦",
            "import a.b as ¦",
            "fun f() { return@¦",
            "val a = `na¦",
        ],
    );
    assert_places(
        CSharp,
        &nothing,
        &[
            "class ¦",
            "struct ¦",
            "record ¦",
            "interface ¦",
            "class A { string? ¦",
            "class A { List<int> ¦",
            "class A { public required string ¦",
            "class A { void F(out int ¦",
            "class A { void F() { foreach (var ¦",
            "class A { void F() { Parse(out var ¦",
            "class A { void F() { if (o is Foo ¦",
            "class A { void F() { var ¦",
            "class A { void F() { var (a, ¦",
            "enum E { Red, ¦",
            "class A { string s = @\"¦",
            "class A { string s = $\"{a} ¦\"",
            "#region ¦",
            "#if ¦",
            "/// ¦",
            "class A { decimal a = 1¦",
            "class A { T Read<T>(string ¦",
        ],
    );
}

#[test]
fn places_with_names() {
    let name = Place::Name;
    assert_places(
        Java,
        &name,
        &[
            "¦",
            "pub¦",
            "class A { ¦",
            "class A { public ¦",
            "class A { public static Str¦",
            "class A ¦",
            "class A extends ¦",
            "class A extends B ¦",
            "class A { @¦",
            "class A { void f(¦",
            "class A { void f(int a, ¦",
            "class A { void f() { ¦",
            "class A { void f() { return ¦",
            "class A { void f() { new ¦",
            "class A { void f() { int a = ¦",
            "class A { void f() { g(¦",
            "class A { void f() { g(a, ¦",
            "class A { void f() { if (a ¦",
            "class A { void f() { (Foo) ¦",
            "class A { void f() { for (String s : ¦",
            "class A { void f() { if (a < ¦",
            "class A { void f() { if (a > ¦",
            "class A { List<¦",
            "class A { Map<String, ¦",
            "class A { public <T> ¦",
            "enum E { RED; ¦",
            "class A { String s = \"\" + ¦",
            "/* */ ¦",
            "// a\n¦",
            "class A { void f() throws ¦",
            "class A { void f() { String name ¦",
            "class A { int a = b ? ¦",
            "class A { int[] a = {1, ¦",
            "class A { void f() { foo\n ¦",
        ],
    );
    assert_places(
        Kotlin,
        &name,
        &[
            "¦",
            "class A { ¦",
            "class A : ¦",
            "class A(¦",
            "val a: ¦",
            "val a = ¦",
            "val a ¦",
            "fun f(a: ¦",
            "fun f(): ¦",
            "fun f() = ¦",
            "fun f() { g(¦",
            "fun f() { g(a, ¦",
            "val a = \"$¦\"",
            "val a = \"$na¦\"",
            "val a = \"${¦}\"",
            "val a = \"${b} \" + ¦",
            "fun f() { for (a in ¦",
            "fun f() { a as ¦",
            "fun f() { a ¦",
            "enum class E { RED; ¦",
            "fun f() { val a = 1\n ¦",
            "enum ¦",
        ],
    );
    assert_places(
        CSharp,
        &name,
        &[
            "¦",
            "class A { ¦",
            "class A : ¦",
            "class A { public ¦",
            "class A { void F(¦",
            "class A { void F() { await ¦",
            "class A { void F() { return a ¦",
            "class A { void F() { foreach (var x ¦",
            "class A { void F() { if (o ¦",
            "class A { void F() { if (o is ¦",
            "class A { string s = $\"{¦}\"",
            "class A { void F() { using ¦",
            "class A { P p = new P { X = 1, ¦",
            "class A { E[] a = { E.Red, ¦",
            "class A { int a = b ? ¦",
            "enum E { Red = ¦",
            "class A { void F() { var q = from x in ¦",
        ],
    );
}

#[test]
fn places_after_dots_and_in_imports() {
    assert_places(
        Java,
        &member("Math"),
        &["class A { int a = Math.¦", "class A { int a = Math.ma¦"],
    );
    assert_places(
        Java,
        &member("Math"),
        &["class A { int a = java.lang.Math.¦"],
    );
    assert_places(
        Kotlin,
        &member("Int"),
        &["val a = Int.¦", "val a = \"${Int.¦}\"", "val a = Int::¦"],
    );
    assert_places(
        CSharp,
        &member("Math"),
        &["class A { int a = Math.¦", "var s = $\"{Math.¦"],
    );
    assert_places(CSharp, &member("string"), &["var a = string.¦"]);
    let value = Place::Member { qualifier: None };
    assert_places(
        Java,
        &value,
        &[
            "class A { int a = this.¦",
            "class A { int a = b().¦",
            "class A { int a = \"\".¦",
        ],
    );
    assert_places(Kotlin, &value, &["val a = b?.¦", "val a = b!!.¦"]);

    assert_places(
        Java,
        &Place::Import,
        &[
            "import ¦",
            "import java.ut¦",
            "import static java.¦",
            "package com.¦",
        ],
    );
    assert_places(
        Kotlin,
        &Place::Import,
        &["import ¦", "import kotlin.¦", "package ¦"],
    );
    assert_places(
        CSharp,
        &Place::Import,
        &[
            "using ¦",
            "using System.¦",
            "global using ¦",
            "using static ¦",
            "namespace A.¦",
            "namespace A {\n using ¦",
        ],
    );
}

/// 書きかけでも、前後の宣言を失わない。
#[test]
fn broken_code_keeps_declarations() {
    // 閉じ括弧がない。
    let source = "class A {\n  int before;\n  void f(int a) {\n    if (a > 0) {\n      int b = 1;\n    ¦\n  }\n  void g() {}\n  int after;\n}\nclass B {}\n";
    assert_visible(
        source,
        Java,
        &["before", "a", "f", "g", "after", "A", "B"],
        &[],
    );
    let source = "class A {\n  void f(int a) {\n    if (a > 0) {\n\n  void g() {\n    ¦\n  }\n  int after;\n}\n";
    assert_visible(source, Java, &["f", "g", "after", "A"], &["a"]);
    // 行をまたぐ引数の並びは、本体より深く字下げされている。
    let source = "class A {\n  void f(int a,\n        int b) {\n    int c = 1;\n    if (a > b) {\n    ¦\n  }\n  int after;\n}\n";
    assert_visible(source, Java, &["a", "b", "c", "f", "after"], &[]);
    // 閉じ括弧が余る。
    let source = "class A {\n  void f() {\n    }\n  }\n  void g() { ¦ }\n  int after;\n}\n";
    assert_visible(source, Java, &["f", "g", "after"], &[]);
    // 閉じていない丸括弧。
    let source = "class A {\n  void f() {\n    int x = g(\n    String text = null;\n    ¦\n  }\n  int after;\n}\n";
    assert_visible(source, Java, &["text", "after", "f"], &[]);
    // 打ちかけの文。
    let source = "class A {\n  void f(int a) {\n    foo.\n    int x = 1;\n    String \n    int y = 1;\n    ¦\n  }\n}\n";
    assert_visible(source, Java, &["a", "x", "y"], &["int"]);
    let source = "fun f(a: Int) {\n  val b = g(\n  val c = 1\n  val \n  val d = \"${g(\n  val e = 1\n  ¦\n}\nfun h() {}\n";
    assert_visible(source, Kotlin, &["a", "b", "c", "d", "e", "h"], &[]);
    let source = "class A\n{\n  void F(int a)\n  {\n    if (a > 0)\n    {\n      ¦\n  }\n  void G() { }\n  int after;\n}\n";
    assert_visible(source, CSharp, &["a", "F", "G", "after"], &[]);
    // 本文の途中で終わる。
    assert_visible(
        "class A {\n  int b;\n  void f(int a) {\n    int c = 1;\n    ¦",
        Java,
        &["a", "b", "c", "f"],
        &[],
    );
    assert_visible(
        "fun f(a: Int) {\n  val c = 1\n  ¦",
        Kotlin,
        &["a", "c", "f"],
        &[],
    );
}

/// 言語ごとの見本と、壊れた見本。
fn samples() -> [(AssistLanguage, String); 6] {
    macro_rules! sample {
        ($name:literal) => {
            include_str!(concat!("../../languages/tests/samples/", $name)).to_owned()
        };
    }
    [
        (Java, format!("{JAVA}{}", sample!("java.txt"))),
        (Java, sample!("java.broken.txt")),
        (Kotlin, format!("{KOTLIN}{}", sample!("kotlin.txt"))),
        (Kotlin, sample!("kotlin.broken.txt")),
        (CSharp, format!("{CSHARP}{}", sample!("csharp.txt"))),
        (CSharp, sample!("csharp.broken.txt")),
    ]
}

/// 範囲がすべて、本文の中の文字の境界にあるか。
fn check(source: &str, outline: &Outline) {
    for declaration in &outline.declarations {
        assert_eq!(
            source.get(declaration.range.clone()),
            Some(declaration.name.as_str())
        );
        assert!(
            source.get(declaration.scope.clone()).is_some(),
            "{declaration:?}"
        );
        assert_ne!(declaration.name, "");
    }
    assert!(source.is_char_boundary(outline.import_position));
}

#[test]
fn every_prefix_and_position_is_safe() {
    let threads: Vec<_> = samples()
        .into_iter()
        .flat_map(|(language, source)| (0..4).map(move |part| (language, source.clone(), part)))
        .map(|(language, source, part)| {
            std::thread::spawn(move || {
                let whole = Outline::read(&source, language);
                check(&source, &whole);
                let offsets = (0..=source.len()).filter(|offset| offset % 4 == part);
                for offset in offsets {
                    whole.definitions(&source, offset);
                    whole.visible_at(offset);
                    place_at(&source, offset, language);
                    if let (Some(prefix), Some(suffix)) =
                        (source.get(..offset), source.get(offset..))
                    {
                        let outline = Outline::read(prefix, language);
                        check(prefix, &outline);
                        outline.definitions(prefix, offset);
                        // 前の欠けた本文は、閉じ括弧が余る。
                        if prefix.ends_with(['\n', '{', '(', ' ']) {
                            check(suffix, &Outline::read(suffix, language));
                        }
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

/// 構文木を作らずに読んだ語が、色を付けるときの語と同じ。
#[test]
fn tokens_match_the_grammar() {
    use tree_sitter_tokens::{CSHARP, Dialect, JAVA, KOTLIN};
    for (language, source) in samples() {
        let (dialect, grammar) = match language {
            Java => (Dialect::Java, JAVA),
            Kotlin => (Dialect::Kotlin, KOTLIN),
            CSharp => (Dialect::CSharp, CSHARP),
        };
        // 途中で切れた文字列や、続く日本語も読む。
        for source in [&source, &format!("{source}\n// 名前\nval 名前 = \"値 ${{")] {
            let mut read = Vec::new();
            tree_sitter_tokens::read(source, dialect, |_, range| {
                read.push(range.start as usize..range.end as usize);
            });
            let tree = crate::docker_paths::parse(source, &grammar.into()).unwrap();
            let root = tree.root_node();
            let parsed: Vec<_> = root
                .children(&mut root.walk())
                .map(|node| node.byte_range())
                .collect();
            assert_eq!(read, parsed);
        }
    }
}

/// 同じ形を繰り返しても、時間が長さの二乗で増えない。
#[test]
fn repeated_shapes_stay_linear() {
    let shapes = [
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        "<",
        "a<",
        "a.",
        "a ",
        "(a, b) -> ",
        "x => ",
        "x -> ",
        "for (a b : ",
        "for (a b in c) ",
        "if (",
        "case A a ",
        "class A ",
        "class A<",
        "a, ",
        "int a = 1, ",
        "fun f(",
        "fun a.",
        "val (",
        "{ a, ",
        "\"${",
        "$\"{",
        "`",
        "is {",
        "new A(",
        "[(",
        "([)",
        "{(}",
        "/*",
        "\"",
        "from x in ",
        "}\n",
        "  {\n",
        "void f() => ",
        "enum A {",
    ];
    let threads: Vec<_> = [Java, Kotlin, CSharp]
        .into_iter()
        .map(|language| {
            std::thread::spawn(move || {
                for shape in shapes {
                    let source = shape.repeat(40_000 / shape.len());
                    let started = Instant::now();
                    let outline = Outline::read(&source, language);
                    place_at(&source, source.len(), language);
                    outline.visible_at(source.len());
                    outline.definitions(&source, source.len());
                    let elapsed = started.elapsed();
                    assert!(
                        elapsed < Duration::from_secs(10),
                        "{language:?} {shape:?}: {elapsed:?}"
                    );
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

/// 大きなファイルを読む時間。`cargo test --profile perf outline_speed -- --ignored --nocapture`
#[test]
#[ignore = "計測用"]
fn outline_speed() {
    for (language, source) in [(Java, JAVA), (Kotlin, KOTLIN), (CSharp, CSHARP)] {
        for size in [500_000, 2_000_000] {
            let source = source.repeat(size / source.len());
            let mut times = [Duration::ZERO; 4];
            let started = Instant::now();
            let outline = Outline::read(&source, language);
            times[0] = started.elapsed();
            let started = Instant::now();
            place_at(&source, source.len(), language);
            times[1] = started.elapsed();
            let started = Instant::now();
            outline.visible_at(source.len() / 2);
            times[2] = started.elapsed();
            let started = Instant::now();
            outline.definitions(&source, source.len() / 2);
            times[3] = started.elapsed();
            println!(
                "{language:?} {} KB・宣言 {}: read / place_at / visible_at / definitions = {times:?}",
                source.len() / 1000,
                outline.declarations.len(),
            );
        }
    }
}

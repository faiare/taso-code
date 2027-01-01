//! 変数・型・関数などの名前が、本文の文字の色のまま残らないことを、言語ごとの代表的なコードで確かめる。

use super::{THEME, assert_highlights, assert_uncolored, highlighted};

/// `code` の、数字で始まらない語のすべてに色が付くことを確かめる。`plain` は、色の要らない語。
fn assert_every_name_is_colored(language: &str, code: &str, plain: &[&str]) {
    let highlighter = highlighted(language, code);
    let styles = highlighter.styles(&(0..code.len()), &*THEME);
    let mut uncolored = Vec::new();
    let mut at = 0;
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
    while let Some(start) = code[at..].find(is_word).map(|ix| at + ix) {
        let end = code[start..]
            .find(|ch| !is_word(ch))
            .map_or(code.len(), |ix| start + ix);
        at = end;
        let word = &code[start..end];
        let is_colored = styles
            .iter()
            .filter(|(range, _)| range.start < end && start < range.end)
            .all(|(_, style)| style.color.is_some());
        if !is_colored && !plain.contains(&word) {
            let line = code[..start].matches('\n').count() + 1;
            uncolored.push(format!("{line}: {word}"));
        }
    }
    assert!(uncolored.is_empty(), "{language}: {uncolored:#?}");
}

#[test]
fn rust() {
    let code = r#"//! doc
use std::collections::{HashMap, hash_map::Entry};
use std::{fmt, io::*};
use crate::settings as config;

#[derive(Debug, Clone)]
#[cfg(all(test, feature = "x"))]
pub struct Point<'a, T: Display> {
    pub x: f32,
    label: &'a str,
    items: Vec<T>,
}

pub trait Shape {
    const SIDES: usize;
    type Output;
    fn area(&self, scale: f32) -> Self::Output;
}

enum Kind { Circle(f32), Square { side: f32 }, Empty }

static LIMIT: u32 = 10;

impl<'a, T> Shape for Point<'a, T> where T: Copy {
    fn area(&self, scale: f32) -> f32 {
        let total = self.x * scale;
        let Kind::Square { side } = kind else { return 0.0 };
        let point = Point { x: total, label, items: Vec::new() };
        'outer: loop { break 'outer; }
        let double = |value| value * 2;
        point.items.iter().map(|item| item.size).sum::<f32>();
        println!("{} {}", total, point.label);
        fmt::format(Some(side));
        match kind { Kind::Circle(radius) => radius, Kind::Empty | _ => LIMIT as f32 }
    }
}

macro_rules! twice { ($e:expr) => { $e + $e }; }
mod shapes;
async fn load(path: &Path) -> io::Result<()> { path.read().await? }
"#;
    assert_every_name_is_colored("rust", code, &["_"]);
    assert_highlights(
        "rust",
        code,
        &[
            ("use std::collections", "std", "type"),
            ("struct Point", "Point", "type"),
            ("pub x: f32", "x", "property"),
            ("label: &'a str", "'a", "attribute"),
            ("trait Shape", "Shape", "type"),
            ("const SIDES", "SIDES", "constant"),
            ("fn area", "area", "function"),
            ("&self", "self", "keyword"),
            ("scale: f32", "scale", "variable"),
            ("let total = self.x", "total", "variable"),
            ("let total = self.x", "x", "property"),
            ("Vec::new()", "new", "function"),
            ("Some(side)", "Some", "type"),
            ("|value| value", "value", "variable"),
            ("println!(", "println", "function"),
            ("total, point.label", "total", "variable"),
            ("#[derive(Debug", "derive", "attribute"),
        ],
    );
    assert_uncolored(
        "rust",
        code,
        &[("self.x * scale", " * "), ("x: f32,", ": ")],
    );
}

const SCRIPT: &str = r#"import React, { useState as state } from "react";
import * as path from "node:path";

const LIMIT = 10;
let count = 1, undefinedValue = undefined;
const add = (left, right) => left + right;
const { name, size: width, ...rest } = props;
const [first, second] = list;

export default class Counter extends React.Component {
  #secret = 1;
  static total = 0;
  constructor(options) { super(options); this.options = options; }
  get value() { return this.#secret; }
  handle = async (event) => { event.target.focus(); };
}

function* walk(items) {
  outer: for (const item of items) { if (item.done) continue outer; yield item; }
}
const settings = { name, limit: LIMIT, run() {}, stop: () => null, [count]: true };
console.log(`total ${count + rest.size} yen`, settings?.name, new Map(), /ab+/g);
module.exports = function named(error) { throw new Error(error); };
"#;

#[test]
fn javascript() {
    let code = format!(
        "{SCRIPT}const view = <Panel.Item title=\"a\" onClick={{add}}><b>{{count}}</b></Panel.Item>;\n"
    );
    assert_every_name_is_colored("javascript", &code, &[]);
    script_roles("javascript");
}

fn script_roles(language: &str) {
    assert_highlights(
        language,
        SCRIPT,
        &[
            ("import React", "React", "type"),
            ("{ useState", "useState", "variable"),
            ("const LIMIT", "LIMIT", "constant"),
            ("let count", "count", "variable"),
            ("const add", "add", "function"),
            ("(left, right)", "left", "variable"),
            ("class Counter", "Counter", "type"),
            ("handle = async", "handle", "function"),
            ("event.target", "target", "property"),
            ("limit: LIMIT", "limit", "property"),
            ("stop: () =>", "stop", "function"),
            ("console.log", "log", "function"),
            ("`total ${", "`total ", "string"),
            ("${count +", "count", "variable"),
            ("rest.size}", "size", "property"),
            (" yen`", " yen`", "string"),
            ("new Map()", "Map", "type"),
        ],
    );
    assert_uncolored(
        language,
        SCRIPT,
        &[("left + right", " + "), ("props;", ";")],
    );
}

const TYPES: &str = r#"
interface User<Key extends string = "id"> extends Base {
  readonly id: number;
  name?: string;
  greet(other: User): void;
  onChange: (next: Key) => void;
}
type Pair<A, B> = { left: A; right: B } | null;
type Keys = keyof typeof settings;
enum Color { Red, Green = 2 }
namespace Shapes { export const side = 1; }
abstract class Repository implements Store<User> {
  private readonly users: Map<string, User> = new Map();
  constructor(private api: Api.Client) { super(); }
  abstract find(id: number): Promise<User | undefined>;
  @memo() load = (key: string): Color => Color.Red;
}
declare function parse(text: string): text is Json;
function isUser(value: unknown, extra?: any): value is User { return value as User; }
"#;

#[test]
fn typescript() {
    let code = format!("{SCRIPT}{TYPES}");
    assert_every_name_is_colored("typescript", &code, &[]);
    script_roles("typescript");
    assert_highlights(
        "typescript",
        TYPES,
        &[
            ("interface User", "User", "type"),
            ("readonly id", "id", "property"),
            ("greet(other", "greet", "function"),
            ("greet(other", "other", "variable"),
            ("type Pair", "Pair", "type"),
            ("enum Color", "Color", "type"),
            ("{ Red", "Red", "constant"),
            ("namespace Shapes", "Shapes", "type"),
            ("implements Store", "Store", "type"),
            ("users: Map", "users", "property"),
            ("Api.Client", "Api", "type"),
            ("abstract find", "find", "function"),
            ("load = (", "load", "function"),
            ("@memo", "memo", "attribute"),
            ("(value: unknown", "value", "variable"),
        ],
    );
}

#[test]
fn tsx() {
    let view = r#"
export default function Hello({ title }: Props) {
  const label: string = title;
  return (
    <Layout.Main className="box" {...rest}>
      <HelloWorld<string> label={label} onClick={() => run(label)} />
      <p>text &nbsp;</p>
      <></>
    </Layout.Main>
  );
}
"#;
    let code = format!("{SCRIPT}{TYPES}{view}");
    assert_every_name_is_colored("tsx", &code, &["text"]);
    script_roles("tsx");
    assert_highlights(
        "tsx",
        view,
        &[
            ("function Hello", "Hello", "function"),
            ("{ title }", "title", "variable"),
            ("const label", "label", "variable"),
            ("<HelloWorld", "HelloWorld", "type"),
            ("Layout.Main", "Main", "type"),
            ("</Layout.Main", "Layout", "type"),
            ("className=", "className", "attribute"),
            ("<p>", "p", "tag"),
            ("</p>", "p", "tag"),
        ],
    );
    assert_uncolored("tsx", view, &[("<p>text", "text"), ("<HelloWorld", "<")]);
    // issue の例。
    assert_every_name_is_colored(
        "tsx",
        "export default function Hello() {\n  return <HelloWorld />;\n}\n",
        &[],
    );
}

#[test]
fn php() {
    let code = r#"<?php
declare(strict_types=1);
namespace App\Models;

use App\Contracts\{Shape, Named as HasName};
use function App\helper;
use const App\LIMIT;

#[Attribute(flags: 1)]
interface Shape extends Countable { public function area(float $scale): ?float; }
trait Loud { abstract protected static function shout(); }
enum Suit: string { case Hearts = 'h'; const Wild = self::Hearts; }

final class User extends Model implements Shape, HasName {
    use Loud;
    const TABLE = 'users';
    private ?string $name = null;
    public static int $count = 0;
    public function __construct(private readonly Api $api, array|string ...$rest) {
        parent::__construct();
        $this->name = "Hi {$rest[0]} $name\n";
        self::$count += static::TABLE;
        $user?->profile?->load(depth: 2);
        $hello = "world";
        foreach ($list as $key => $value) { echo $value->title, PHP_EOL; }
        $f = fn (int $x): int => $x * strlen($hello);
        try { throw new \RuntimeException(User::class); } catch (Foo | Bar $e) {}
        if ($e instanceof Shape && $_SERVER['a']) { return App\Models\Post::find(1); }
        return match (true) { default => Suit::Hearts };
    }
}
"#;
    assert_every_name_is_colored("php", code, &["strict_types"]);
    assert_highlights(
        "php",
        code,
        &[
            ("namespace App\\Models", "App", "type"),
            ("interface Shape", "Shape", "type"),
            ("extends Countable", "Countable", "type"),
            ("function area", "area", "function"),
            ("float $scale", "$scale", "variable"),
            ("case Hearts", "Hearts", "constant"),
            ("implements Shape", "Shape", "type"),
            ("const TABLE", "TABLE", "constant"),
            ("private ?string $name", "$name", "property"),
            ("Api $api", "$api", "property"),
            ("$this->name", "$this", "keyword"),
            ("$this->name", "name", "property"),
            ("{$rest[0]", "$rest", "variable"),
            ("self::$count", "$count", "property"),
            ("profile?->load", "profile", "property"),
            ("profile?->load", "load", "function"),
            ("load(depth", "depth", "attribute"),
            ("$hello =", "$hello", "variable"),
            ("PHP_EOL", "PHP_EOL", "constant"),
            ("User::class", "class", "keyword"),
            ("strlen(", "strlen", "function"),
        ],
    );
    assert_uncolored(
        "php",
        code,
        &[("$x * strlen", " * "), ("$this->name", "->")],
    );
    assert_every_name_is_colored("php", "<?php\n$hello = \"world\";\n", &[]);
}

#[test]
fn python() {
    let code = r#"import os.path, numpy as np
from .models import User, load as load_user
from typing import Optional

LIMIT = 10

@app.route("/", methods=["GET"])
@cache
class Point(Base, metaclass=Meta):
    """doc"""
    x: int = 0
    names: list[str] | None = None

    @property
    def size(self, scale: float = 1.0, *args, **kwargs) -> Optional[os.Path]:
        total = self.x * scale
        text = f"size {total + self.x:.2f} px\n"
        for index, (key, value) in enumerate(kwargs.items()):
            print(index, key, sep=text)
        with open(os.path) as handle:
            result = [item.name for item in handle if item not in args]
        try:
            raise ValueError(result)
        except (KeyError, np.Error) as error:
            pass
        return lambda left, right: left + right

async def main():
    global counter
    counter = await User.load(True)
    del counter
"#;
    assert_every_name_is_colored("python", code, &["f"]);
    assert_highlights(
        "python",
        code,
        &[
            ("import os", "os", "type"),
            ("LIMIT =", "LIMIT", "constant"),
            ("@cache", "@cache", "attribute"),
            ("class Point", "Point", "type"),
            ("list[str]", "str", "type"),
            ("def size", "size", "function"),
            ("(self, scale", "self", "keyword"),
            ("(self, scale", "scale", "variable"),
            ("total = self.x", "total", "variable"),
            ("total = self.x", "x", "property"),
            ("\"size {", "size", "string"),
            ("{total +", "total", "variable"),
            (" px", " px", "string"),
            ("sep=text", "sep", "attribute"),
            ("raise ValueError", "ValueError", "type"),
        ],
    );
    assert_uncolored("python", code, &[("self.x * scale", " * ")]);
}

#[test]
fn go() {
    let code = r#"package main

import (
	"fmt"
	str "strings"
)

const Limit, other = 10, iota

type Shape interface {
	Area(scale float64) float64
	fmt.Stringer
}

type Point[T any] struct {
	X, Y  int
	items map[string]T
}

func (p *Point[T]) Area(scale float64) (total float64) {
	result := p.X * int(scale)
	point := &Point[int]{X: result, items: nil}
	var handler func(int) error = func(value int) error { return nil }
outer:
	for index, item := range point.items {
		if _, ok := item.(string); !ok {
			continue outer
		}
		fmt.Println(index, str.ToUpper("a\n"))
	}
	defer close(channel)
	go handler(1)
	switch value := shape.(type) {
	case http.Handler:
		return value
	}
	return
}
"#;
    assert_every_name_is_colored("go", code, &[]);
    assert_highlights(
        "go",
        code,
        &[
            ("const Limit", "Limit", "constant"),
            ("type Shape", "Shape", "type"),
            ("Area(scale", "Area", "function"),
            ("Area(scale", "scale", "variable"),
            ("X, Y", "X", "property"),
            ("result :=", "result", "variable"),
            ("p.X", "p", "variable"),
            ("p.X", "X", "property"),
            ("{X: result", "X", "property"),
            ("fmt.Println", "Println", "function"),
            ("http.Handler", "http", "type"),
        ],
    );
    assert_uncolored("go", code, &[("result := p", ":="), ("X * int", " * ")]);
}

#[test]
fn c() {
    let code = "#ifdef DEBUG\n#endif\n#define MAX(a, b) ((a) > (b) ? (a) : (b))\n\
        typedef struct node { struct node *next; int value; } node_t;\n\
        enum color { Red, Green };\n\
        static int counter = 0, table[MAX_SIZE];\n\
        int sum(const node_t *list, int limit, void (*visit)(int)) {\n    \
        unsigned long total = 0;\n    \
        for (node_t *item = list; item != NULL; item = item->next) {\n        \
        total += item->value * limit;\n        if (total) goto done;\n    }\n\
        done:\n    visit((int)sizeof(total));\n    \
        node_t other = { .value = counter };\n    return total;\n}\n";
    assert_every_name_is_colored("c", code, &[]);
    assert_highlights(
        "c",
        code,
        &[
            ("int counter", "counter", "variable"),
            ("int limit", "limit", "variable"),
            ("total = 0", "total", "variable"),
            ("item->value", "item", "variable"),
            ("item->value", "value", "property"),
            ("int sum(", "sum", "function"),
        ],
    );
}

#[test]
fn bash() {
    let code = "#!/bin/bash\nset -eu\nname=\"world\"\nexport PATH=\"$HOME/bin:$PATH\"\n\
        greet() {\n  local who=$1 other\n  if [[ -n \"$who\" && $name == a* ]]; then\n    \
        printf 'hi %s\\n' \"${who:-$name} $(date)\" >&2\n  fi\n}\n\
        for item in \"${list[@]}\"; do greet \"$item\"; done\ncase $# in *) unset name ;; esac\n";
    assert_every_name_is_colored("bash", code, &["bin", "a"]);
    assert_highlights(
        "bash",
        code,
        &[
            ("name=\"world\"", "name", "variable"),
            ("$HOME", "$HOME", "variable"),
            ("$1", "$1", "variable"),
            ("greet()", "greet", "function"),
            ("for item", "item", "variable"),
            ("(date)", "date", "function"),
            ("set -eu", "-eu", "constant"),
        ],
    );
}

#[test]
fn css() {
    let code = ":root { --main-color: #fff; }\n@import url(\"a.css\");\n\
        @media screen and (min-width: 600px) { a.link:hover, #menu > li::before { color: red; } }\n\
        @keyframes spin { from { opacity: 0; } to { transform: rotate(360deg) scale(1.5); } }\n\
        input[type=\"text\"] { margin: 0 auto !important; color: var(--main-color); animation: spin 2s; }\n";
    assert_every_name_is_colored("css", code, &[]);
    assert_highlights(
        "css",
        code,
        &[
            ("--main-color: #fff", "--main-color", "variable"),
            ("color: red", "color", "property"),
            ("color: red", "red", "constant"),
            ("a.link", "a", "tag"),
            ("600px", "600px", "number"),
            ("#menu", "menu", "property"),
        ],
    );
}

#[test]
fn data_languages() {
    let toml = "title = \"a\"\n[package]\nname = \"b\"\n[[bin.x]]\npath.inner = { a = 1, b = true }\n\"q\" = 2020-01-01\n";
    assert_every_name_is_colored("toml", toml, &[]);
    assert_highlights(
        "toml",
        toml,
        &[
            ("[package]", "package", "type"),
            ("name =", "name", "property"),
        ],
    );
    assert_uncolored("toml", toml, &[("name = ", "=")]);
    let yaml = "# note\nname: value\nlist: &anchor\n  - item\n  - key: 'a'\n    on: true\nref: *anchor\nempty: null\n";
    assert_every_name_is_colored("yaml", yaml, &[]);
    assert_every_name_is_colored("json", "{\"a\": [1, true, null, \"b\\n\"]}\n", &[]);
    let hcl = "resource \"aws_instance\" \"web\" {\n  ami = var.image\n  tags = { Name = local.name }\n  \
        count = length(var.items)\n  text = \"a ${each.value.id} b\"\n  ids = [for item in var.items : item.id if item.on]\n}\n";
    assert_every_name_is_colored("hcl", hcl, &[]);
    assert_highlights(
        "hcl",
        hcl,
        &[
            ("var.image", "var", "variable"),
            ("var.image", "image", "property"),
        ],
    );
    let graphql = "query Find($id: ID!) { user(id: $id) @include(if: true) { ...Parts name: title } }\n\
        fragment Parts on User { id }\ndirective @auth(role: Role = ADMIN) on OBJECT\n\
        enum Role { ADMIN }\nunion Any = A | B\n";
    assert_every_name_is_colored("graphql", graphql, &[]);
    let make = "NAME := app\nifeq ($(NAME),app)\nendif\nbuild: $(OBJECTS) main.o\n\t@echo $(NAME) $@\n.PHONY: build\n";
    assert_every_name_is_colored("make", make, &["app", "main", "o", "build"]);
}

#[test]
fn blade() {
    let code = "@foreach ($users as $user)\n{{ $user->name }} {{ $this->total($user, limit: LIMIT) }}\n\
        {{ App\\Models\\User::find(1)?->name }}\n@endforeach\n";
    assert_every_name_is_colored("blade", code, &[]);
    assert_highlights(
        "blade",
        code,
        &[
            ("$users as", "$users", "variable"),
            ("$user->name", "name", "property"),
            ("$this->total", "$this", "keyword"),
            ("$this->total", "total", "function"),
            ("LIMIT", "LIMIT", "constant"),
        ],
    );
}

const ASTRO: &str = r#"---
import Layout from "../layouts/Layout.astro";
interface Props { title: string; items: Item[]; }
const { title, items, ...rest } = Astro.props;
function label(item: Item): string { return item.name; }
const cond = items.length > 0;
---
<!-- note -->
<Layout title={title}>
  <ul class="list" class:list={["box", { active: cond }]}>
    {items.map((item) => <li data-x={`t ${title}`}>{item.name}</li>)}
    {items.map((group) => (
      <ol>{group.children.map((child) => <li>{label(child)}</li>)}</ol>
    ))}
    {cond && (<p/>)}
    {cond ? <b>{title}</b> : <i>{rest.other}</i>}
  </ul>
  <Counter client:load {...rest} {title} />
</Layout>
<script>
  const button = document.querySelector("button");
  button?.addEventListener("click", () => count(1));
</script>
<style lang="scss" define:vars={{ title }}>
  .list { color: red; }
</style>
"#;

#[test]
fn astro() {
    assert_every_name_is_colored("astro", ASTRO, &[]);
    assert_highlights(
        "astro",
        ASTRO,
        &[
            // フロントマター。
            ("import Layout", "import", "keyword"),
            ("\"../layouts", "../layouts", "string"),
            ("interface Props", "Props", "type"),
            ("title: string", "title", "property"),
            ("const { title", "title", "variable"),
            ("function label", "label", "function"),
            ("const cond", "const", "keyword"),
            // テンプレート。
            ("<!-- note -->", "<!-- note -->", "comment"),
            ("<Layout title", "Layout", "tag"),
            ("</Layout>", "Layout", "tag"),
            ("<ul", "ul", "tag"),
            ("title={title}", "title", "attribute"),
            ("class=\"list\"", "class", "attribute"),
            ("class=\"list\"", "list", "string"),
            ("class:list=", "class:list", "attribute"),
            ("client:load", "client:load", "attribute"),
            ("data-x=", "data-x", "attribute"),
            // 属性の式。
            ("={title}>", "title", "variable"),
            ("[\"box\"", "box", "string"),
            ("active: cond", "active", "property"),
            ("active: cond", "cond", "variable"),
            ("`t ${", "`t ", "string"),
            ("${title}`", "title", "variable"),
            ("{...rest}", "rest", "variable"),
            ("{title} />", "title", "variable"),
            // 要素を挟む式。
            ("items.map((item)", "items", "variable"),
            ("(item) =>", "item", "variable"),
            ("<li data-x", "li", "tag"),
            ("{item.name}</li>", "name", "property"),
            ("group.children", "children", "property"),
            ("{label(child)}", "label", "function"),
            ("{label(child)}", "child", "variable"),
            ("cond && (", "cond", "variable"),
            ("cond ? <b>", "cond", "variable"),
            ("<b>{title}", "title", "variable"),
            ("{rest.other}", "other", "property"),
            // <script> と <style>。
            ("const button", "const", "keyword"),
            ("document.querySelector", "querySelector", "function"),
            ("\"button\"", "button", "string"),
            ("<style", "style", "tag"),
            ("lang=\"scss\"", "lang", "attribute"),
            ("lang=\"scss\"", "scss", "string"),
            ("define:vars", "define:vars", "attribute"),
            ("{{ title }}", "title", "variable"),
            ("color: red", "color", "property"),
            ("color: red", "red", "constant"),
        ],
    );
}

#[test]
fn astro_expressions_are_read_apart_from_each_other() {
    // 書きかけの式があっても、フロントマターとほかの式の色は変わらない。
    let code = "---\nconst total: number = 1;\n---\n<p>{items.map((}</p>\n\
                <p title={`a ${total}`}>{format(total)}</p>\n\
                <p data-x={open(}>{other.size}</p>\n\
                <script>\nconst after = 2;\n</script>\n";
    assert_highlights(
        "astro",
        code,
        &[
            ("const total", "const", "keyword"),
            ("total: number", "total", "variable"),
            ("number =", "number", "type"),
            ("`a ${", "`a ", "string"),
            ("${total}", "total", "variable"),
            ("format(total)", "format", "function"),
            ("format(total)", "total", "variable"),
            ("other.size", "other", "variable"),
            ("other.size", "size", "property"),
            ("const after", "const", "keyword"),
        ],
    );
    // 式を閉じる `}` がなくても、後ろの式は読める。
    let code = "<p>{items.map((\n<p>{run(value)}</p>\n";
    assert_highlights(
        "astro",
        code,
        &[
            ("run(value)", "run", "function"),
            ("run(value)", "value", "variable"),
        ],
    );
}

/// Svelte 5 の書き方。`{@attach …}` は文法が読めないので、入れない。
const SVELTE: &str = r#"<script lang="ts" module>
  export const version: number = 1;
</script>
<script lang="ts">
  import Child from "./Child.svelte";
  let { title, items, ...rest }: Props = $props();
  let count = $state(0);
  function label(item: Item): string { return item.name; }
</script>
<!-- note -->
<Child {title} {...rest} bind:value={count}>
  <ul class="list {title} end" style:color={title}>
    {#if count > 1}
      <li onclick={() => count++}>{title}</li>
    {:else if count}
      <li on:click|once={reset}>{label(items[0])}</li>
    {:else}
      <li>{count}</li>
    {/if}
    {#each items as { id }, index (id)}
      <li data-index={index}>{id}</li>
    {/each}
    {#await load() then ready}{/await}
    {#await pending}
      <p>wait</p>
    {:then result}
      <p>{result.size}</p>
    {:catch error}
      <p>{error.message}</p>
    {/await}
    {#key count}<p>{count}</p>{/key}
    {#snippet row(amount: number)}
      <li>{amount}</li>
    {/snippet}
    {@render row(count)}
    {#each items as item}
      {@const total = item.price * 2}
      <li>{@html item.markup} {total}</li>
    {/each}
  </ul>
</Child>
<style>
  .list { color: red; }
</style>
"#;

#[test]
fn svelte() {
    // `lang="ts"` などの属性の値は文字列、本文の `wait` は色を付けない文。
    assert_every_name_is_colored("svelte", SVELTE, &["wait"]);
    assert_highlights(
        "svelte",
        SVELTE,
        &[
            // <script>。
            ("export const version", "const", "keyword"),
            ("version: number", "number", "type"),
            ("import Child", "import", "keyword"),
            ("\"./Child", "./Child", "string"),
            ("title, items", "title", "variable"),
            ("$props()", "$props", "function"),
            ("$state(0)", "$state", "function"),
            ("function label", "label", "function"),
            // マークアップ。
            ("<!-- note -->", "<!-- note -->", "comment"),
            ("<Child {title}", "Child", "tag"),
            ("</Child>", "Child", "tag"),
            ("<ul", "ul", "tag"),
            ("{title} {...rest}", "title", "variable"),
            ("{...rest}", "rest", "variable"),
            ("bind:value", "bind:value", "attribute"),
            ("={count}>", "count", "variable"),
            ("class=\"list", "class", "attribute"),
            ("\"list {", "list", "string"),
            ("{title} end", "title", "variable"),
            (" end\"", "end", "string"),
            ("style:color", "style:color", "attribute"),
            ("color={title}", "title", "variable"),
            ("onclick=", "onclick", "attribute"),
            ("count++", "count", "variable"),
            ("on:click|once", "on:click|once", "attribute"),
            ("={reset}", "reset", "variable"),
            ("{label(items", "label", "function"),
            ("items[0]", "items", "variable"),
            // ブロック。
            ("#if", "#if", "keyword"),
            ("count > 1", "count", "variable"),
            (":else if", ":else", "keyword"),
            ("{/if}", "/if", "keyword"),
            ("#each items", "#each", "keyword"),
            ("#each items", "items", "variable"),
            (" as { id }", "as", "keyword"),
            ("{ id }", "id", "variable"),
            ("(id)}", "id", "variable"),
            ("{/each}", "/each", "keyword"),
            ("#await load", "#await", "keyword"),
            (":then result", ":then", "keyword"),
            ("result.size", "size", "property"),
            (":catch error", ":catch", "keyword"),
            ("{/await}", "/await", "keyword"),
            ("#key", "#key", "keyword"),
            ("{/key}", "/key", "keyword"),
            ("#snippet", "#snippet", "keyword"),
            ("row(amount", "row", "function"),
            ("{amount}", "amount", "variable"),
            ("{/snippet}", "/snippet", "keyword"),
            ("@render", "@render", "keyword"),
            ("row(count)", "row", "function"),
            ("row(count)", "count", "variable"),
            ("@const", "@const", "keyword"),
            ("item.price", "price", "property"),
            ("@html", "@html", "keyword"),
            ("item.markup", "markup", "property"),
            // <style>。
            ("<style", "style", "tag"),
            ("color: red", "color", "property"),
            ("color: red", "red", "constant"),
        ],
    );
}

#[test]
fn svelte_expressions_are_read_apart_from_each_other() {
    // 書きかけの式があっても、`<script>` とほかの式の色は変わらない。
    let code = "<script lang=\"ts\">\nconst total: number = 1;\n</script>\n\
                <p>{items.map((}</p>\n\
                <p title=\"a {total}\">{format(total)}</p>\n\
                <p data-x={open(}>{other.size}</p>\n\
                <style>\n.a { color: red; }\n</style>\n";
    assert_highlights(
        "svelte",
        code,
        &[
            ("const total", "const", "keyword"),
            ("total: number", "total", "variable"),
            ("number =", "number", "type"),
            ("{total}", "total", "variable"),
            ("format(total)", "format", "function"),
            ("format(total)", "total", "variable"),
            ("other.size", "other", "variable"),
            ("other.size", "size", "property"),
            ("color: red", "color", "property"),
        ],
    );
    // 式を閉じる `}` がなくても、後ろの式は読める。
    let code = "<p>{items.map((\n<p>{run(value)}</p>\n";
    assert_highlights(
        "svelte",
        code,
        &[
            ("run(value)", "run", "function"),
            ("run(value)", "value", "variable"),
        ],
    );
}

/// ほかの言語に埋め込んだコードでも、同じ。
#[test]
fn embedded_code() {
    let code = "<template>\n  <HelloWorld :label=\"title\" @click=\"run(title)\">{{ count + 1 }}</HelloWorld>\n</template>\n\
        <script setup lang=\"ts\">\nconst count = ref<number>(1);\nconst text = `a ${count} b`;\n</script>\n\
        <style>\n.box { color: red; }\n</style>\n";
    assert_every_name_is_colored("vue", code, &[]);
    assert_highlights(
        "vue",
        code,
        &[
            ("count + 1", "count", "variable"),
            ("const count", "count", "variable"),
            ("${count}", "count", "variable"),
            (" b`", "b", "string"),
        ],
    );
    let html = "<script>\nconst total = items.length;\n</script>\n";
    assert_every_name_is_colored("html", html, &[]);
    let markdown = "```rust\nlet total = point.x;\n```\n\n```ts\nconst user: User = load();\n```\n";
    assert_highlights(
        "markdown",
        markdown,
        &[
            ("total", "total", "variable"),
            ("point.x", "x", "property"),
            ("user: User", "User", "type"),
        ],
    );
    let containerfile = "ARG NAME=a\nRUN export TOTAL=1 && echo \"$TOTAL\"\n";
    assert_highlights(
        "containerfile",
        containerfile,
        &[("echo \"$TOTAL\"", "$TOTAL", "variable")],
    );
}

#[test]
fn lua() {
    let code = r#"-- note
local Greeter = {}
local MAX_COUNT <const> = 10

function Greeter.greet(name)
    local text = "hello\n" .. name
    print(text, self, true, nil)
    return text
end

function Greeter:run(items)
    for index, item in ipairs(items) do
        if index > MAX_COUNT then goto done end
        self.total = item.size
        Greeter.greet(item)
        self:run(items)
    end
    ::done::
    return { limit = 2 }
end
"#;
    assert_every_name_is_colored("lua", code, &[]);
    assert_highlights(
        "lua",
        code,
        &[
            ("-- note", "-- note", "comment"),
            ("local Greeter", "local", "keyword"),
            ("local Greeter", "Greeter", "variable"),
            ("local MAX_COUNT", "MAX_COUNT", "constant"),
            ("<const>", "const", "attribute"),
            ("= 10", "10", "number"),
            ("function Greeter.greet", "function", "keyword"),
            ("Greeter.greet(name)", "greet", "function"),
            ("greet(name)", "name", "variable"),
            ("\"hello", "hello", "string"),
            ("\\n", "\\n", "string.escape"),
            ("print(text", "print", "function"),
            ("print(text", "text", "variable"),
            ("text, self", "self", "keyword"),
            ("true, nil", "true", "boolean"),
            ("true, nil", "nil", "constant"),
            ("return text", "return", "keyword"),
            ("\nend", "end", "keyword"),
            ("Greeter:run", "run", "function"),
            ("for index", "for", "keyword"),
            (" in ipairs", "in", "keyword"),
            ("ipairs(items)", "ipairs", "function"),
            ("goto done", "goto", "keyword"),
            ("goto done", "done", "attribute"),
            ("::done::", "done", "attribute"),
            ("self.total", "self", "keyword"),
            ("self.total", "total", "property"),
            ("item.size", "size", "property"),
            ("Greeter.greet(item)", "greet", "function"),
            ("self:run", "run", "function"),
            ("limit = 2", "limit", "property"),
        ],
    );
}

#[test]
fn proto() {
    let code = r#"// note
syntax = "proto3";
package shop.v1;
import "google/protobuf/timestamp.proto";
option go_package = "shop/v1";

/* block */
message Item {
  reserved "old_name";
  int32 count = 1;
  google.protobuf.Timestamp created_at = 2;
  repeated Status history = 3 [deprecated = true];
  map<string, Item> children = 4;
}

enum Status {
  STATUS_UNKNOWN = 0;
}

service Shop {
  rpc GetItem (Item) returns (stream Item);
}
"#;
    assert_every_name_is_colored("proto", code, &[]);
    assert_highlights(
        "proto",
        code,
        &[
            ("// note", "// note", "comment"),
            ("/* block */", "block", "comment"),
            ("syntax =", "syntax", "keyword"),
            ("\"proto3\"", "proto3", "string"),
            ("package shop", "package", "keyword"),
            ("shop.v1;", "shop", "type"),
            ("shop.v1;", "v1", "type"),
            ("import \"", "import", "keyword"),
            ("timestamp.proto", "timestamp", "string"),
            ("option go_package", "option", "keyword"),
            ("go_package =", "go_package", "attribute"),
            ("message Item", "message", "keyword"),
            ("message Item", "Item", "type"),
            ("reserved \"", "reserved", "keyword"),
            ("\"old_name\"", "old_name", "string"),
            ("int32 count", "int32", "type"),
            ("int32 count", "count", "property"),
            ("= 1;", "1", "number"),
            ("google.protobuf.Timestamp", "google", "type"),
            ("protobuf.Timestamp", "protobuf", "type"),
            ("Timestamp created_at", "Timestamp", "type"),
            ("created_at", "created_at", "property"),
            ("repeated Status", "repeated", "keyword"),
            ("repeated Status", "Status", "type"),
            ("Status history", "history", "property"),
            ("[deprecated", "deprecated", "attribute"),
            ("= true", "true", "boolean"),
            ("map<string, Item>", "map", "keyword"),
            ("map<string, Item>", "string", "type"),
            ("map<string, Item>", "Item", "type"),
            ("enum Status", "enum", "keyword"),
            ("enum Status", "Status", "type"),
            ("STATUS_UNKNOWN", "STATUS_UNKNOWN", "constant"),
            ("service Shop", "service", "keyword"),
            ("service Shop", "Shop", "type"),
            ("rpc GetItem", "rpc", "keyword"),
            ("rpc GetItem", "GetItem", "function"),
            ("(Item)", "Item", "type"),
            ("returns (", "returns", "keyword"),
            ("stream Item", "stream", "keyword"),
            ("stream Item", "Item", "type"),
        ],
    );
    assert_uncolored(
        "proto",
        code,
        &[
            ("shop.v1;", "."),
            ("google.protobuf", "."),
            ("protobuf.Timestamp", "."),
        ],
    );
}

#[test]
fn cmake() {
    let code = r#"# note
#[[ block ]]
cmake_minimum_required(VERSION 3.19)
project(demo LANGUAGES CXX)
set(SOURCES main.cpp "util.cpp")
option(WITH_TESTS "tests" ON)

function(add_demo name)
  if(NOT name STREQUAL "x" AND WITH_TESTS)
    add_executable(${name} ${SOURCES})
  elseif(name OR WITH_TESTS)
  else()
  endif()
endfunction()

foreach(item IN LISTS SOURCES)
  target_link_libraries(demo PRIVATE ${item})
endforeach()
"#;
    assert_highlights(
        "cmake",
        code,
        &[
            ("# note", "# note", "comment"),
            ("#[[ block ]]", "block", "comment"),
            (
                "cmake_minimum_required",
                "cmake_minimum_required",
                "function",
            ),
            ("VERSION 3.19", "VERSION", "constant"),
            ("VERSION 3.19", "3.19", "number"),
            ("project(demo", "project", "function"),
            ("project(demo", "demo", "string"),
            ("set(SOURCES", "set", "function"),
            ("set(SOURCES", "SOURCES", "variable"),
            ("main.cpp", "main.cpp", "string"),
            ("\"util.cpp\"", "util.cpp", "string"),
            ("\"tests\" ON", "ON", "boolean"),
            ("function(add_demo", "function", "keyword"),
            ("if(NOT", "if", "keyword"),
            ("if(NOT", "NOT", "keyword"),
            ("name STREQUAL", "STREQUAL", "keyword"),
            ("AND WITH_TESTS", "AND", "keyword"),
            ("add_executable(", "add_executable", "function"),
            ("${name}", "name", "variable"),
            ("${SOURCES}", "SOURCES", "variable"),
            ("elseif(", "elseif", "keyword"),
            ("name OR", "OR", "keyword"),
            ("else()", "else", "keyword"),
            ("endif()", "endif", "keyword"),
            ("endfunction()", "endfunction", "keyword"),
            ("foreach(item", "foreach", "keyword"),
            ("demo PRIVATE", "PRIVATE", "constant"),
            ("${item}", "item", "variable"),
            ("endforeach()", "endforeach", "keyword"),
        ],
    );
}

#[test]
fn erb() {
    // `do |item|`・`end`・`unless` は Ruby だけの書き方で、JavaScript として読むと色が変わる。
    let code = r#"<ul class="list">
  <%# note %>
  <% @items.each do |item| %>
    <li data-id="<%= item.id %>"><%= item.name %></li>
  <% end %>
  <% unless @empty %>
    <p>none</p>
  <% end -%>
</ul>
"#;
    assert_highlights(
        "erb",
        code,
        &[
            ("<% @items", "<%", "keyword"),
            ("| %>", "%>", "keyword"),
            ("<%= item.id", "<%=", "keyword"),
            ("<%# note", "note", "comment"),
            (" do |item|", "do", "keyword"),
            ("<% end %>", "end", "keyword"),
            ("unless @empty", "unless", "keyword"),
            ("<% end -%>", "-%>", "keyword"),
            ("<ul", "ul", "tag"),
            ("class=", "class", "attribute"),
            ("\"list\"", "list", "string"),
            ("<li", "li", "tag"),
            ("data-id", "data-id", "attribute"),
            // 閉じるタグは、間にコードを挟んでも色が付く。
            ("</li>", "li", "tag"),
            ("<p>", "p", "tag"),
            ("</ul>", "ul", "tag"),
        ],
    );
}

#[test]
fn ejs() {
    let code = r#"<ul class="list">
  <%# note %>
  <% if (user) { %>
    <li data-id="<%- user.id %>"><%= user.name %></li>
  <% } else { %>
    <% const total = count(items); %>
  <% } %>
</ul>
"#;
    assert_highlights(
        "ejs",
        code,
        &[
            ("<% if", "<%", "keyword"),
            ("{ %>", "%>", "keyword"),
            ("<%# note", "note", "comment"),
            ("if (user)", "if", "keyword"),
            ("} else {", "else", "keyword"),
            ("const total", "const", "keyword"),
            ("const total", "total", "variable"),
            ("count(items)", "count", "function"),
            ("user.name", "name", "property"),
            ("<ul", "ul", "tag"),
            ("class=", "class", "attribute"),
            ("\"list\"", "list", "string"),
            ("</li>", "li", "tag"),
            ("</ul>", "ul", "tag"),
        ],
    );
}

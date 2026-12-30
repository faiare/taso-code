//! PHP（PHPUnit と Pest）。結果は、どちらも `TeamCity` の形のファイルに 1 行ずつ書かせる。
//!
//! 名前は、PHPUnit なら「クラス・メソッド（・データの名前）」、Pest なら「空・まとまり…・名前」と並べる。

mod in_container;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use tree_sitter::Node;

use super::{
    Case, Found, Framework, Kind, Location, MAX_NODE_DEPTH, Report, Request, Scope, Status,
    TestRef, children, escape_pattern, files, find_in, relative, shell_line, text, utf8,
};
use crate::localization::tr;
use crate::run_configurations::DebugTarget;
use crate::test_runs::containers::{Connected, Container};

pub struct Php;

const PEST: &str = "vendor/bin/pest";
const PHPUNIT: &str = "vendor/bin/phpunit";
/// Pest が、テストの名前から作るメソッドの頭。
const EVALUABLE: &str = "__pest_evaluable_";
const DATA_SET: &str = " with data set ";

impl Framework for Php {
    fn file_types(&self) -> &'static [&'static str] {
        &["php"]
    }

    fn find(&self, _: &Path, source: &str, root: Node) -> Vec<Found> {
        let mut found = Vec::new();
        find_statements(root, source, "", &mut found);
        find_calls(root, source, &[], &mut found);
        found.sort_by_key(|item| item.line);
        found
    }

    fn is_project(&self, directory: &Path) -> bool {
        [PEST, PHPUNIT]
            .iter()
            .any(|it| directory.join(it).is_file())
    }

    fn missing(&self) -> &'static str {
        tr!(
            "vendor/bin に phpunit も pest も見つかりません。composer install で入れてください。",
            "Neither phpunit nor pest was found in vendor/bin. Install them with composer install.",
            "vendor/bin에서 phpunit과 pest를 찾을 수 없습니다. composer install로 설치하세요."
        )
    }

    fn containers(&self, root: &Path, directory: &Path) -> Option<Vec<Container>> {
        Some(in_container::find(root, directory))
    }

    fn writes_report(&self) -> bool {
        true
    }

    fn command(&self, request: &Request) -> Result<String> {
        let report = match &request.container {
            Some(_) => in_container::REPORT,
            None => utf8(&request.report)?,
        };
        let arguments = arguments(request)?;
        let mut words = vec![program(&request.directory), "--log-teamcity", report];
        words.extend(arguments.iter().map(String::as_str));
        match &request.container {
            Some(container) => container.command(&words, &request.report),
            None => shell_line(words),
        }
    }

    fn debug(&self, request: &Request) -> Result<DebugTarget> {
        let arguments = arguments(request)?;
        if let Some(container) = &request.container {
            return in_container::debug(container, program(&request.directory), &arguments);
        }
        let arguments = shell_line(arguments.iter().map(String::as_str))?;
        let values = [
            ("mode", "script"),
            ("program", program(&request.directory)),
            ("args", &arguments),
        ];
        Ok(DebugTarget {
            language: "php".into(),
            values: values
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .into(),
        })
    }

    fn read(&self, request: &Request, text: &str) -> Report {
        read(&request.directory, request.container.as_deref(), text)
    }

    fn is_same(&self, found: &TestRef, test: &TestRef) -> bool {
        // PHPUnit のデータの名前は、書いた所にはない。
        let is_pest = test.path.first().is_some_and(String::is_empty);
        let path = if is_pest {
            &test.path[..]
        } else {
            &test.path[..test.path.len().min(2)]
        };
        found.path == path
    }
}

fn program(directory: &Path) -> &'static str {
    if directory.join(PEST).is_file() {
        PEST
    } else {
        PHPUNIT
    }
}

/// 動かす範囲を表す引数。
fn arguments(request: &Request) -> Result<Vec<String>> {
    let directory = &request.directory;
    let mut words = Vec::new();
    if let Scope::Tests(tests) = &request.scope {
        let mut patterns = Vec::new();
        for test in tests {
            patterns.push(pattern(test));
        }
        words.extend(["--filter".into(), format!("/({})$/", patterns.join("|"))]);
    }
    // 古い PHPUnit は、ファイルを 1 つしか受け取らない。いくつもあれば、クラスの名前だけで絞る。
    if let [file] = files(&request.scope)[..] {
        words.push(match &request.container {
            Some(container) if !file.starts_with(directory) => in_container::path(container, file)?,
            _ => relative(directory, file)?.to_owned(),
        });
    } else if request.scope == Scope::Project && !is_configured(directory) {
        if !directory.join("tests").is_dir() {
            bail!(tr!(
                "phpunit.xml がないので、どのテストを動かすかが分かりません",
                "Without phpunit.xml, there's no way to tell which tests to run",
                "phpunit.xml이 없어 어떤 테스트를 실행할지 알 수 없습니다"
            ));
        }
        words.push("tests".into());
    }
    Ok(words)
}

fn is_configured(directory: &Path) -> bool {
    ["phpunit.xml", "phpunit.dist.xml", "phpunit.xml.dist"]
        .iter()
        .any(|name| directory.join(name).is_file())
}

/// `test` だけに当たる正規表現。終わりの `$` は付けない。
fn pattern(test: &TestRef) -> String {
    let mut pattern = String::new();
    match &test.path[..] {
        [pest, names @ ..] if pest.is_empty() => {
            // Pest は、見せる名前に照らす。
            if let Some(class) = test.file.as_deref().and_then(class_word) {
                pattern.push_str(&class);
            }
            pattern.push_str("::");
            let last = names.len().saturating_sub(1);
            for (ix, name) in names.iter().enumerate() {
                let is_group = ix < last || test.kind == Kind::Group;
                if is_group {
                    pattern.push('`');
                }
                if test.file.is_none() {
                    // 書いた所が見つからず、名前が崩れたまま。
                    pattern.push_str(&loosened(name));
                } else {
                    escape_pattern(name, &mut pattern);
                }
                if is_group {
                    pattern.push_str("` → ");
                }
            }
            pattern.push_str(if test.kind == Kind::Group {
                ".*"
            } else {
                "( with .*)?"
            });
        }
        [class, rest @ ..] => {
            pattern.push('^');
            escape_pattern(class, &mut pattern);
            pattern.push_str("::");
            match rest {
                [] => pattern.push_str(".*"),
                [method] => {
                    escape_pattern(method, &mut pattern);
                    pattern.push_str("( with data set .*)?");
                }
                [method, data, ..] => {
                    escape_pattern(method, &mut pattern);
                    pattern.push_str(DATA_SET);
                    escape_pattern(data, &mut pattern);
                }
            }
        }
        [] => {}
    }
    pattern
}

/// Pest が `file` から作るクラスの、最後の名前。
fn class_word(file: &Path) -> Option<String> {
    let word = sanitized(file.file_stem()?.to_str()?);
    (!word.is_empty()).then_some(word)
}

fn sanitized(name: &str) -> String {
    name.chars().filter(|ch| ch.is_alphanumeric()).collect()
}

/// 記号と空白が `_` になった名前に、元の名前が当たる正規表現。
fn loosened(name: &str) -> String {
    let words: Vec<&str> = name.split('_').filter(|word| !word.is_empty()).collect();
    format!(".*{}.*", words.join(".+"))
}

/// クラスのテストを探す。
fn find_statements(node: Node, source: &str, namespace: &str, found: &mut Vec<Found>) {
    let mut namespace = namespace.to_owned();
    for item in children(node) {
        match item.kind() {
            "namespace_definition" => {
                let name = item.child_by_field_name("name");
                let name = name.map_or("", |name| text(name, source)).to_owned();
                match item.child_by_field_name("body") {
                    Some(body) => find_statements(body, source, &name, found),
                    None => namespace = name,
                }
            }
            "class_declaration" => find_methods(item, source, &namespace, found),
            _ => {}
        }
    }
}

fn find_methods(class: Node, source: &str, namespace: &str, found: &mut Vec<Found>) {
    let parts = children(class);
    // 継承のないものはテストでなく、抽象クラスは、それだけでは動かない。
    let is_case = parts.iter().any(|part| part.kind() == "base_clause")
        && !parts.iter().any(|part| part.kind() == "abstract_modifier");
    let (Some(name), Some(body)) = (
        class.child_by_field_name("name"),
        class.child_by_field_name("body"),
    ) else {
        return;
    };
    if !is_case {
        return;
    }
    let mut full = namespace.to_owned();
    if !full.is_empty() {
        full.push('\\');
    }
    full.push_str(text(name, source));
    let mut methods = Vec::new();
    let mut comment = None;
    for item in children(body) {
        if item.kind() == "comment" {
            comment = Some(item);
            continue;
        }
        let comment = comment.take();
        if item.kind() != "method_declaration" {
            continue;
        }
        let Some(method) = item.child_by_field_name("name") else {
            continue;
        };
        let is_hidden = children(item)
            .iter()
            .any(|part| part.kind() == "visibility_modifier" && text(*part, source) != "public");
        let is_marked = item
            .child_by_field_name("attributes")
            .is_some_and(|attributes| {
                text(attributes, source)
                    .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                    .any(|word| word == "Test")
            });
        let is_annotated = comment.is_some_and(|comment| {
            text(comment, source)
                .split(|ch: char| ch.is_whitespace() || ch == '*')
                .any(|word| word == "@test")
        });
        let word = text(method, source);
        if !is_hidden && (word.starts_with("test") || is_marked || is_annotated) {
            let path = vec![full.clone(), word.to_owned()];
            methods.push(Found::new(item, method, path, Kind::Test));
        }
    }
    if !methods.is_empty() {
        found.push(Found::new(class, name, vec![full], Kind::Group));
        found.append(&mut methods);
    }
}

/// Pest の `it('…')`・`test('…')`・`describe('…')` を探す。
fn find_calls(node: Node, source: &str, groups: &[String], found: &mut Vec<Found>) {
    if groups.len() > MAX_NODE_DEPTH {
        return;
    }
    for statement in children(node) {
        if statement.kind() != "expression_statement" {
            continue;
        }
        // `it('…')->with([…])->skip()` の、いちばん内側の呼び出し。
        let mut call = statement.named_child(0);
        while let Some(inner) = call.filter(|call| call.kind() == "member_call_expression") {
            call = inner.child_by_field_name("object");
        }
        let Some(call) = call.filter(|call| call.kind() == "function_call_expression") else {
            continue;
        };
        let (Some(function), Some(arguments)) = (
            call.child_by_field_name("function"),
            call.child_by_field_name("arguments"),
        ) else {
            continue;
        };
        let function_name = text(function, source).trim_start_matches('\\');
        if !matches!(function_name, "it" | "test" | "todo" | "describe") {
            continue;
        }
        let arguments = children(arguments);
        let Some(title) = arguments
            .first()
            .and_then(|argument| argument.named_child(0))
            .and_then(|value| literal(value, source))
        else {
            continue;
        };
        let mut path = groups.to_vec();
        if path.is_empty() {
            path.push(String::new());
        }
        if function_name == "describe" {
            path.push(title);
            let body = arguments
                .get(1)
                .and_then(|argument| argument.named_child(0))
                .and_then(|closure| closure.child_by_field_name("body"));
            let mut inner = Vec::new();
            if let Some(body) = body {
                find_calls(body, source, &path, &mut inner);
            }
            if !inner.is_empty() {
                found.push(Found::new(statement, function, path, Kind::Group));
                found.append(&mut inner);
            }
        } else {
            path.push(if function_name == "it" {
                format!("it {title}")
            } else {
                title
            });
            found.push(Found::new(statement, function, path, Kind::Test));
        }
    }
}

/// 変数の入っていない文字列の値。
fn literal(node: Node, source: &str) -> Option<String> {
    let written = text(node, source);
    let (quote, special) = match node.kind() {
        "string" => ('\'', ['\'', '\\']),
        "encapsed_string" => ('"', ['"', '\\']),
        _ => return None,
    };
    let inner = written.strip_prefix(quote)?.strip_suffix(quote)?;
    if quote == '"' && inner.contains('$') {
        return None;
    }
    let mut value = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        match chars.next_if(|next| ch == '\\' && special.contains(next)) {
            Some(next) => value.push(next),
            None => value.push(ch),
        }
    }
    Some(value)
}

/// Pest が `path`（[`Found`] の名前）から作るメソッドの名前。
fn evaluable(path: &[String]) -> String {
    let names = path.get(1..).unwrap_or_default();
    let Some((name, groups)) = names.split_last() else {
        return String::new();
    };
    let mut shown = String::new();
    for group in groups {
        shown.push('`');
        shown.push_str(group);
        shown.push_str("` → ");
    }
    shown.push_str(name);
    let mut method = EVALUABLE.to_owned();
    for ch in shown.chars() {
        match ch {
            '_' => method.push_str("__"),
            _ if ch.is_ascii_alphanumeric() || !ch.is_ascii() => method.push(ch),
            _ => method.push('_'),
        }
    }
    method
}

/// Pest の `class`（`P\Tests\Unit\ThingTest`）を書いたファイル。
fn pest_file(directory: &Path, class: &str) -> Option<PathBuf> {
    let names: Vec<&str> = class.strip_prefix("P\\")?.split('\\').collect();
    let mut path = directory.to_path_buf();
    for (ix, wanted) in names.iter().enumerate() {
        let is_last = ix + 1 == names.len();
        let mut entries: Vec<PathBuf> = fs::read_dir(&path)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|entry| {
                let name = entry.file_name().and_then(|name| name.to_str());
                let name = match name {
                    Some(name) if is_last => name.strip_suffix(".php"),
                    name => name,
                };
                name.is_some_and(|name| {
                    let name = sanitized(name);
                    // 最初の名前だけは、頭が大文字に変わっている。
                    name == *wanted || ix == 0 && name.eq_ignore_ascii_case(wanted)
                })
            })
            .collect();
        entries.sort();
        path = entries.into_iter().next()?;
    }
    path.is_file().then_some(path)
}

/// `TeamCity` の形の結果を読む。`container` の中で動かしたなら、中のパスを手元のものに直す。
fn read(directory: &Path, container: Option<&Connected>, text: &str) -> Report {
    let mut reader = Reader {
        directory,
        container,
        sources: Vec::new(),
        report: Report::default(),
    };
    let mut running: Option<Case> = None;
    for line in text.lines() {
        let Some(message) = message(line) else {
            continue;
        };
        match message.name {
            "testStarted" => {
                reader.report.cases.extend(running.take());
                running = reader.started(&message);
            }
            "testFailed" | "testIgnored" => {
                let Some(case) = &mut running else { continue };
                let is_failure = message.name == "testFailed";
                case.status = if is_failure {
                    Status::Failed
                } else {
                    Status::Skipped
                };
                let mut details = message.get("details").unwrap_or_default();
                if let Some(container) = container {
                    details = in_container::local_lines(container, &details);
                }
                if is_failure {
                    let file = case.test.file.as_deref();
                    case.at = failed_at(&details, file, directory);
                }
                case.message = explanation(&message, &details);
            }
            "testFinished" => {
                if let Some(mut case) = running.take() {
                    case.duration = message
                        .get("duration")
                        .and_then(|time| time.parse().ok())
                        .map(Duration::from_millis);
                    reader.report.cases.push(case);
                }
            }
            _ => {}
        }
    }
    // 書いている途中で止めたか、テストの中でプログラムが落ちた。終わったかが分からないものは出さない。
    if let Some(case) = running.filter(|case| case.status != Status::Passed) {
        reader.report.cases.push(case);
    }
    reader.report
}

struct Reader<'a> {
    directory: &'a Path,
    container: Option<&'a Connected>,
    /// クラスごとの、書いたファイルと、その中のテスト。
    sources: Vec<(String, Option<PathBuf>, Vec<Found>)>,
    report: Report,
}

impl Reader<'_> {
    fn started(&mut self, message: &Message) -> Option<Case> {
        let name = message.get("name")?;
        let hint = message.get("locationHint").unwrap_or_default();
        let place = hint.strip_prefix("php_qn://").unwrap_or(&hint);
        let (place, class) = place
            .split_once("::\\")
            .map_or((place, ""), |(place, rest)| {
                (
                    place,
                    rest.split_once("::").map_or(rest, |(class, _)| class),
                )
            });
        let (method, data) = name
            .split_once(DATA_SET)
            .map_or((&*name, None), |(method, data)| (method, Some(data)));
        let (path, test) = if method.starts_with(EVALUABLE) {
            let (file, names) = self.pest(class, method);
            let mut path = vec![file.as_deref().map_or_else(
                || class.trim_start_matches("P\\").to_owned(),
                |file| {
                    let file = file.strip_prefix(self.directory).unwrap_or(file);
                    file.display().to_string()
                },
            )];
            path.extend(names.iter().skip(1).cloned());
            let test = TestRef {
                file,
                path: names,
                kind: Kind::Qualified,
            };
            (path, test)
        } else {
            let mut names = vec![class.to_owned(), method.to_owned()];
            names.extend(data.map(str::to_owned));
            let file = match self.container {
                Some(container) => container.to_local(place),
                None => Some(PathBuf::from(place)),
            };
            let test = TestRef {
                file: file.filter(|file| file.is_file()),
                path: names,
                kind: Kind::Qualified,
            };
            (vec![class.to_owned(), method.to_owned()], test)
        };
        let mut path = path;
        path.extend(data.map(|data| data.trim_matches('"').to_owned()));
        Some(Case {
            path,
            status: Status::Passed,
            duration: None,
            message: None,
            at: None,
            test,
        })
    }

    /// Pest のテストの、書いたファイルと名前。
    fn pest(&mut self, class: &str, method: &str) -> (Option<PathBuf>, Vec<String>) {
        if !self.sources.iter().any(|(name, ..)| name == class) {
            let file = pest_file(self.directory, class);
            let found = file.as_deref().and_then(|file| find_in(&Php, file).ok());
            self.sources
                .push((class.to_owned(), file, found.unwrap_or_default()));
        }
        let source = self.sources.iter().find(|(name, ..)| name == class);
        let found = source.and_then(|(_, file, found)| {
            let same = found
                .iter()
                .find(|it| it.test.kind != Kind::Group && evaluable(&it.test.path) == method)?;
            Some((file.clone(), same.test.path.clone()))
        });
        found.unwrap_or_else(|| {
            let name = method.strip_prefix(EVALUABLE).unwrap_or(method);
            (None, vec![String::new(), name.to_owned()])
        })
    }
}

/// 失敗した所。テストのファイルの行を先に、なければ利用者のファイルの行を選ぶ。
fn failed_at(details: &str, file: Option<&Path>, directory: &Path) -> Option<Location> {
    let vendor = directory.join("vendor");
    let places: Vec<Location> = details
        .lines()
        .filter_map(|line| {
            let (path, line) = line.trim().rsplit_once(':')?;
            Some(Location {
                path: path.into(),
                line: line.parse().ok()?,
            })
        })
        .filter(|place| !place.path.starts_with(&vendor) && place.path.is_file())
        .collect();
    let own = places.iter().find(|place| Some(&*place.path) == file);
    own.or(places.first()).cloned()
}

fn explanation(message: &Message, details: &str) -> Option<String> {
    let mut text = message.get("message").unwrap_or_default();
    // Pest の `todo()` の印。
    if text == "__TODO__" {
        "todo".clone_into(&mut text);
    }
    if let (Some(expected), Some(actual)) = (message.get("expected"), message.get("actual")) {
        text = format!("{text}\n\n- {expected}\n+ {actual}");
    }
    let details = details.trim();
    if !details.is_empty() {
        text = format!("{text}\n\n{details}");
    }
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// `##teamcity[名前 key='値' …]` の 1 行。
struct Message<'a> {
    name: &'a str,
    values: Vec<(&'a str, String)>,
}

impl Message<'_> {
    fn get(&self, key: &str) -> Option<String> {
        let found = self.values.iter().find(|(name, _)| *name == key);
        found.map(|(_, value)| value.clone())
    }
}

/// 途中までしか書かれていない行は `None`。
fn message(line: &str) -> Option<Message<'_>> {
    let body = line.trim().strip_prefix("##teamcity[")?.strip_suffix(']')?;
    let (name, mut rest) = body.split_once(' ')?;
    let mut values = Vec::new();
    while let Some((key, after)) = rest.split_once("='") {
        let mut value = String::new();
        let mut chars = after.char_indices();
        let end = loop {
            match chars.next()? {
                (end, '\'') => break end,
                (_, '|') => match chars.next()?.1 {
                    'n' => value.push('\n'),
                    'r' => {}
                    '0' => {
                        // `|0xABCD` の形の文字。
                        let code: String = chars.by_ref().take(5).skip(1).map(|it| it.1).collect();
                        let code = u32::from_str_radix(&code, 16).ok();
                        value.extend(code.and_then(char::from_u32));
                    }
                    escaped => value.push(escaped),
                },
                (_, ch) => value.push(ch),
            }
        };
        values.push((key.trim(), value));
        rest = &after[end + 1..];
    }
    Some(Message { name, values })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::tests::{found, summary, write};
    use super::super::{Framework, Kind, Request, Scope, Status, TestRef};
    use super::Php;
    use crate::test_runs::containers::tests::connected;

    const CLASS: &str = r"<?php

namespace Tests\Unit;

use PHPUnit\Framework\Attributes\Test;
use PHPUnit\Framework\TestCase;

final class CalcTest extends TestCase
{
    public function test_adds(): void
    {
    }

    #[Test]
    public function marked(): void {}

    /** @test */
    public function annotated(): void {}

    protected function testing_helper(): void {}
    public function helper(): void {}
}

abstract class Base extends TestCase { public function test_no(): void {} }
class Plain { public function test_no(): void {} }
";

    const PEST: &str = r#"<?php

it('adds numbers', function () {
    expect(1 + 1)->toBe(2);
});

test('fails with (parens) & "quotes"', function () {
    expect(1)->toBe(2);
});

describe('group', function () {
    it('works inside', function () { expect(true)->toBeTrue(); });
    it('has rows', function (int $n) { expect($n)->toBeLessThan(2); })->with([1, 2]);
    describe('deeper', function () {
        test('nested', function () { expect(true)->toBeTrue(); });
    });
});

it('is skipped', function () {})->skip('later');
todo('write me');
test("made of $name", fn () => true);
"#;

    fn request(root: &Path, scope: Scope) -> Request {
        Request {
            directory: root.to_path_buf(),
            scope,
            report: "/tmp/a b/report".into(),
            container: None,
        }
    }

    fn test(file: &Path, path: &[&str], kind: Kind) -> TestRef {
        TestRef {
            file: Some(file.to_path_buf()),
            path: path.iter().map(|&it| it.to_owned()).collect(),
            kind,
        }
    }

    fn names(source: &str) -> Vec<(u32, String, Kind)> {
        let found = found(&Php, "a.php", source).into_iter();
        found
            .map(|(line, _, name, kind)| (line, name, kind))
            .collect()
    }

    #[test]
    fn tests_of_both_styles_are_found() {
        let class = |line, name: &str, kind| (line, format!("Tests\\Unit\\CalcTest{name}"), kind);
        assert_eq!(
            names(CLASS),
            [
                class(8, "", Kind::Group),
                class(10, "/test_adds", Kind::Test),
                class(15, "/marked", Kind::Test),
                class(18, "/annotated", Kind::Test),
            ]
        );
        let braced = "<?php namespace A { class B extends C { function testX() {} } }";
        assert_eq!(names(braced)[1].1, "A\\B/testX");
        let pest = |line, name: &str, kind| (line, format!("/{name}"), kind);
        assert_eq!(
            names(PEST),
            [
                pest(3, "it adds numbers", Kind::Test),
                pest(7, "fails with (parens) & \"quotes\"", Kind::Test),
                pest(11, "group", Kind::Group),
                pest(12, "group/it works inside", Kind::Test),
                pest(13, "group/it has rows", Kind::Test),
                pest(14, "group/deeper", Kind::Group),
                pest(15, "group/deeper/nested", Kind::Test),
                pest(19, "it is skipped", Kind::Test),
                pest(20, "write me", Kind::Test),
            ]
        );
    }

    #[test]
    fn commands_filter_by_the_whole_name() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, &[("vendor/bin/phpunit", ""), ("tests/a", "")]);
        let run = |scope| Php.command(&request(root, scope)).unwrap();
        let start = "vendor/bin/phpunit --log-teamcity '/tmp/a b/report'";
        assert_eq!(run(Scope::Project), format!("{start} tests"));
        write(root, &[("phpunit.xml", "")]);
        assert_eq!(run(Scope::Project), start);

        let file = root.join("tests/CalcTest.php");
        assert_eq!(
            run(Scope::File(file.clone())),
            format!("{start} tests/CalcTest.php")
        );
        let class = "Tests\\CalcTest";
        let one = test(&file, &[class, "test_a"], Kind::Test);
        assert_eq!(
            run(Scope::Tests(vec![one])),
            format!(
                "{start} --filter '/(^Tests'\\\\\\\\'CalcTest::test_a( with data set .*)?)$/' \
                 tests/CalcTest.php"
            )
        );
        let row = test(&file, &[class, "test_a", "\"x|y\""], Kind::Qualified);
        let other = test(&root.join("tests/B.php"), &["B"], Kind::Group);
        let both = Php
            .debug(&request(root, Scope::Tests(vec![row, other])))
            .unwrap();
        assert_eq!(both.language, "php");
        assert_eq!(both.values["program"], "vendor/bin/phpunit");
        assert_eq!(
            both.values["args"],
            "--filter '/(^Tests'\\\\\\\\'CalcTest::test_a with data set \"x'\\\\'|y\"|^B::.*)$/'"
        );

        write(root, &[("vendor/bin/pest", "")]);
        let file = root.join("tests/my-thing_Test.php");
        let nested = test(&file, &["", "group", "it works"], Kind::Test);
        let group = test(&file, &["", "group", "deeper"], Kind::Group);
        let command = run(Scope::Tests(vec![nested, group]));
        assert!(command.starts_with("vendor/bin/pest "), "{command}");
        assert!(
            command.contains(
                "/(mythingTest::`group` → it works( with .*)?|\
                 mythingTest::`group` → `deeper` → .*)$/"
            ),
            "{command}"
        );
    }

    /// 置き場所を `root` に替えた、本物の結果。
    fn sample(text: &str, root: &Path) -> String {
        text.replace("/work", root.to_str().unwrap())
    }

    #[test]
    fn results_of_every_version_are_read() {
        use Status::{Failed, Passed, Skipped};

        crate::languages::grammars::init();
        for (text, has_pest) in [
            (include_str!("samples/phpunit9.txt"), false),
            (include_str!("samples/phpunit12.txt"), false),
            (include_str!("samples/pest.txt"), true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            write(
                dir.path(),
                &[
                    ("tests/Unit/CalcTest.php", CLASS),
                    ("tests/Unit/ThingTest.php", PEST),
                ],
            );
            let text = sample(text, dir.path());
            let report = Php.read(&request(dir.path(), Scope::Project), &text);
            let unit = |name: &str| format!("Tests\\Unit\\CalcTest/{name}");
            let mut expected = vec![
                (unit("test_adds"), Passed, None),
                (unit("test_fails"), Failed, Some(17)),
                (unit("test_skipped"), Skipped, None),
                (unit("test_rows/same"), Passed, None),
                (unit("test_rows/it's 'odd' #2"), Failed, Some(29)),
                (unit("test_rows/#0"), Passed, None),
                (unit("test_throws"), Failed, Some(39)),
                (unit("test_incomplete"), Skipped, None),
            ];
            if has_pest {
                let pest = |name: &str| format!("tests/Unit/ThingTest.php/{name}");
                expected.extend([
                    (pest("it adds numbers"), Passed, None),
                    (pest("fails with (parens) & \"quotes\""), Failed, Some(8)),
                    (pest("group/it works inside"), Passed, None),
                    (pest("group/it has rows/(1)"), Passed, None),
                    (pest("group/it has rows/(2)"), Failed, Some(13)),
                    (pest("group/deeper/nested"), Passed, None),
                    (pest("it is skipped"), Skipped, None),
                    (pest("write me"), Skipped, None),
                ]);
            }
            assert_eq!(summary(&report), expected);
            let failed = &report.cases[1];
            let message = failed.message.as_deref().unwrap();
            assert!(
                message.contains("- 'a|b[\"x\"]\\nc'") || message.contains("\n- '"),
                "{message}"
            );
            assert!(report.cases.iter().all(|case| case.duration.is_some()));
            // 通ったものも、書いた行を探せる。
            let at = Php.locate(&report.cases[0].test).unwrap();
            assert_eq!(at.line, 10);
            if has_pest {
                assert_eq!(Php.locate(&report.cases[11].test).unwrap().line, 13);
            }
            // 途中まで書かれたもの。
            let partial = &text[..text.find("name='test_skipped'").unwrap()];
            let report = Php.read(&request(dir.path(), Scope::Project), partial);
            assert_eq!(report.cases.len(), 2);
        }
    }

    #[test]
    fn results_in_a_container_lead_to_local_files_and_run_again() {
        crate::languages::grammars::init();
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        write(
            &root,
            &[
                ("api/tests/Unit/CalcTest.php", CLASS),
                ("api/tests/Unit/ThingTest.php", PEST),
                ("api/vendor/bin/pest", ""),
            ],
        );
        let api = root.join("api");
        let container = connected(&api, &[(&root, "/srv/my app")]).unwrap();
        let text = include_str!("samples/pest.txt").replace("/work", "/srv/my app/api");
        let request = Request {
            container: Some(container.into()),
            ..request(&api, Scope::Project)
        };
        let report = Php.read(&request, &text);
        let local = Php.read(
            &Request {
                container: None,
                ..request.clone()
            },
            &sample(include_str!("samples/pest.txt"), &api),
        );
        // 手元で動かしたときと、同じ木・行・もう一度動かすときの名前になる。
        assert_eq!(report, local);
        assert!(report.cases[1].at.as_ref().unwrap().path.starts_with(&api));

        let failed = report.cases.iter().filter(|it| it.status == Status::Failed);
        let again = Request {
            scope: Scope::Tests(failed.map(|case| case.test.clone()).collect()),
            ..request
        };
        let command = Php.command(&again).unwrap();
        assert!(
            command.contains(" -w '/srv/my app/api' app sh "),
            "{command}"
        );
        assert!(command.contains(" vendor/bin/pest --log-teamcity php://fd/3 "));
        assert!(!command.contains("api/tests"), "{command}");
    }

    #[test]
    fn a_pest_test_whose_source_is_gone_keeps_the_name_it_was_given() {
        let dir = tempfile::tempdir().unwrap();
        let line = "##teamcity[testStarted name='__pest_evaluable_it_has__one' \
                    locationHint='php_qn://x eval()|'d code::\\P\\Tests\\Gone::y']\n\
                    ##teamcity[testFailed name='x' message='|0x3042||' details='']";
        let report = Php.read(&request(dir.path(), Scope::Project), line);
        assert_eq!(
            summary(&report),
            [("Tests\\Gone/it_has__one".into(), Status::Failed, None)]
        );
        assert_eq!(report.cases[0].message.as_deref(), Some("あ|"));
        assert_eq!(
            super::pattern(&report.cases[0].test),
            "::.*it.+has.+one.*( with .*)?"
        );
    }
}

//! JavaScript と TypeScript（Vitest と Jest）。結果は、どちらも同じ形の JSON のファイルに書かせる。
//! ファイルは、すべて終わったときに書かれる。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::Value;
use tree_sitter::Node;

use super::{
    Case, Found, Framework, Kind, Location, MAX_NODE_DEPTH, Report, Request, Scope, Status,
    TestRef, children, escape_pattern, files, relative, shell_line, text, utf8,
};
use crate::localization::{tr, tr_format};
use crate::run_configurations::DebugTarget;
use crate::test_runs::plain_text;

pub struct JavaScript;

/// 動かすまで決まらない所を表す、名前の中の文字。
const ANY: char = '…';

/// 名前が同じ関数を持つ、ほかのテストの道具。
const OTHERS: [&str; 3] = ["@playwright/test", "node:test", "bun:test"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Vitest,
    Jest,
}

impl Tool {
    const ALL: [Self; 2] = [Self::Vitest, Self::Jest];

    fn name(self) -> &'static str {
        match self {
            Self::Vitest => "vitest",
            Self::Jest => "jest",
        }
    }

    /// `node` で動かすファイル。
    fn script(self) -> &'static str {
        match self {
            Self::Vitest => "node_modules/vitest/vitest.mjs",
            Self::Jest => "node_modules/jest/bin/jest.js",
        }
    }

    /// `directory` の `package.json` に書かれているか、そこに入っているもの。
    fn of(directory: &Path) -> Option<Self> {
        let manifest = fs::read_to_string(directory.join("package.json")).ok()?;
        let manifest: Value = serde_json::from_str(&manifest).ok()?;
        let is_listed = |tool: &Self| {
            ["devDependencies", "dependencies"]
                .iter()
                .any(|key| manifest[key].get(tool.name()).is_some())
        };
        let is_installed = |tool: &Self| directory.join(tool.script()).is_file();
        Self::ALL
            .into_iter()
            .find(is_listed)
            .or_else(|| Self::ALL.into_iter().find(is_installed))
    }
}

impl Framework for JavaScript {
    fn file_types(&self) -> &'static [&'static str] {
        &["javascript", "typescript", "tsx"]
    }

    fn find(&self, _: &Path, source: &str, root: Node) -> Vec<Found> {
        let is_other = children(root).iter().any(|item| {
            item.kind() == "import_statement"
                && item.child_by_field_name("source").is_some_and(|module| {
                    let module = text(module, source);
                    OTHERS.contains(&module.trim_matches(['"', '\'']))
                })
        });
        let mut found = Vec::new();
        if !is_other {
            find_calls(root, source, &[], &mut found);
        }
        found
    }

    fn is_project(&self, directory: &Path) -> bool {
        Tool::of(directory).is_some()
    }

    fn missing(&self) -> &'static str {
        tr!(
            "このファイルの上に、vitest か jest を使う package.json が見つかりません",
            "No package.json that uses vitest or jest was found above this file",
            "이 파일의 상위에서 vitest나 jest를 사용하는 package.json을 찾을 수 없습니다"
        )
    }

    fn writes_report(&self) -> bool {
        true
    }

    fn command(&self, request: &Request) -> Result<String> {
        let directory = &request.directory;
        let tool = Tool::of(directory).context(self.missing())?;
        let report = utf8(&request.report)?;
        let mut words = vec!["node".to_owned(), script(tool, directory)?];
        match tool {
            Tool::Vitest => words.extend([
                "run".into(),
                "--reporter=default".into(),
                "--reporter=json".into(),
                format!("--outputFile.json={report}"),
            ]),
            Tool::Jest => words.extend([
                "--json".into(),
                format!("--outputFile={report}"),
                "--testLocationInResults".into(),
            ]),
        }
        words.extend(selection(tool, request)?);
        shell_line(words.iter().map(String::as_str))
    }

    fn debug(&self, request: &Request) -> Result<DebugTarget> {
        let tool = Tool::of(&request.directory).context(self.missing())?;
        let program = script(tool, &request.directory)?;
        // 止まっている間に、時間切れで失敗にしない。ほかのファイルも同時に進めない。
        let mut words: Vec<String> = match tool {
            Tool::Vitest => &[
                "run",
                "--no-file-parallelism",
                "--testTimeout=0",
                "--hookTimeout=0",
            ][..],
            Tool::Jest => &["--runInBand", "--testTimeout=86400000"],
        }
        .iter()
        .map(|&word| word.to_owned())
        .collect();
        words.extend(selection(tool, request)?);
        let arguments = shell_line(words.iter().map(String::as_str))?;
        let values = [
            ("mode", "file"),
            ("program", &program),
            ("args", &arguments),
        ];
        Ok(DebugTarget {
            language: "node".into(),
            values: values
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .into(),
        })
    }

    fn read(&self, request: &Request, text: &str) -> Report {
        // 書いている途中のものは、まだ読めない。
        let json: Value = serde_json::from_str(text).unwrap_or_default();
        let mut report = Report::default();
        for file in json["testResults"].as_array().into_iter().flatten() {
            read_file(request, file, &mut report);
        }
        report
    }

    fn is_same(&self, found: &TestRef, test: &TestRef) -> bool {
        found.path.len() == test.path.len() && covers(&found.path, &test.path)
    }
}

/// 動かすファイルの、`directory` から見たパス。まとめて入れるモノレポでは、上のディレクトリにある。
fn script(tool: Tool, directory: &Path) -> Result<String> {
    let depth = directory
        .ancestors()
        .position(|dir| dir.join(tool.script()).is_file())
        .with_context(|| {
            let name = tool.name();
            tr_format!(
                "{name} が node_modules に入っていません。パッケージを入れてから、もう一度行ってください。",
                "{name} isn't installed in node_modules. Install the packages and try again.",
                "{name}이(가) node_modules에 설치되어 있지 않습니다. 패키지를 설치한 뒤 다시 시도하세요."
            )
        })?;
    Ok(format!("{}{}", "../".repeat(depth), tool.script()))
}

/// 動かす範囲を表す引数。
fn selection(tool: Tool, request: &Request) -> Result<Vec<String>> {
    let mut words = Vec::new();
    if let Scope::Tests(tests) = &request.scope {
        // 読み込めなかったファイルは、名前がないので、ファイルごと動かす。
        let patterns: Option<Vec<String>> = tests
            .iter()
            .map(|test| (!test.path.is_empty()).then(|| pattern(test)))
            .collect();
        if let Some(patterns) = patterns {
            words.extend(["-t".into(), format!("^({})", patterns.join("|"))]);
        }
    }
    let files: Result<Vec<String>> = files(&request.scope)
        .into_iter()
        .map(|file| relative(&request.directory, file).map(str::to_owned))
        .collect();
    let files = files?;
    if tool == Tool::Jest && !files.is_empty() {
        words.push("--runTestsByPath".into());
    }
    words.extend(files);
    Ok(words)
}

/// `test` に当たる正規表現。まとまりとの間は、Vitest 5 では ` > `、ほかでは空白でつながる。
fn pattern(test: &TestRef) -> String {
    let mut pattern = String::new();
    for (ix, name) in test.path.iter().enumerate() {
        if ix > 0 {
            pattern.push_str("( > | )");
        }
        for (ix, part) in name.split(ANY).enumerate() {
            if ix > 0 {
                pattern.push_str(".*");
            }
            escape_pattern(part, &mut pattern);
        }
    }
    pattern.push_str(if test.kind == Kind::Group {
        "( > | )"
    } else {
        "$"
    });
    pattern
}

/// `found` の名前（[`ANY`] を含みうる）が、`path` の初めの名前に当たるか。
fn covers(found: &[String], path: &[String]) -> bool {
    found.len() <= path.len()
        && found
            .iter()
            .zip(path)
            .all(|(found, name)| fits(found, name))
}

fn fits(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split(ANY);
    let Some(mut rest) = parts.next().and_then(|first| name.strip_prefix(first)) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

/// `describe`・`it`・`test` の呼び出しを、文から探す。
fn find_calls(node: Node, source: &str, groups: &[String], found: &mut Vec<Found>) {
    if groups.len() > MAX_NODE_DEPTH {
        return;
    }
    for statement in children(node) {
        let Some(call) = statement.named_child(0).filter(|call| {
            statement.kind() == "expression_statement" && call.kind() == "call_expression"
        }) else {
            continue;
        };
        let (Some(function), Some(arguments)) = (
            call.child_by_field_name("function"),
            call.child_by_field_name("arguments"),
        ) else {
            continue;
        };
        let Some((name, is_each)) = called(function, source) else {
            continue;
        };
        let is_group = matches!(name, "describe" | "suite" | "fdescribe" | "xdescribe");
        if !is_group && !matches!(name, "it" | "test" | "fit" | "xit" | "xtest") {
            continue;
        }
        let arguments = children(arguments);
        let Some(title) = arguments.first().and_then(|first| title(*first, source)) else {
            continue;
        };
        let mut path = groups.to_vec();
        path.push(if is_each { filled(&title) } else { title });
        let is_template = path.iter().any(|name| name.contains(ANY));
        if is_group {
            let body = arguments
                .iter()
                .filter_map(|argument| argument.child_by_field_name("body"))
                .find(|body| body.kind() == "statement_block");
            let mut inner = Vec::new();
            if let Some(body) = body {
                find_calls(body, source, &path, &mut inner);
            }
            if !inner.is_empty() {
                found.push(Found::new(statement, function, path, Kind::Group));
                found.append(&mut inner);
            }
        } else {
            let kind = if is_template {
                Kind::Template
            } else {
                Kind::Test
            };
            found.push(Found::new(statement, function, path, kind));
        }
    }
}

/// 呼んでいるものの、いちばん左の名前と、`each` などで値を渡しているか（`it.skip.each([…])`）。
fn called<'a>(function: Node, source: &'a str) -> Option<(&'a str, bool)> {
    let mut node = function;
    let mut is_each = false;
    loop {
        match node.kind() {
            "identifier" => return Some((text(node, source), is_each)),
            "member_expression" => {
                let property = text(node.child_by_field_name("property")?, source);
                is_each |= matches!(property, "each" | "for");
                node = node.child_by_field_name("object")?;
            }
            "call_expression" => node = node.child_by_field_name("function")?,
            _ => return None,
        }
    }
}

/// 名前の文字列。埋め込んだ式は [`ANY`] にする。
fn title(node: Node, source: &str) -> Option<String> {
    if !matches!(node.kind(), "string" | "template_string") {
        return None;
    }
    let mut value = String::new();
    // 引用符の内側。
    let mut at = node.start_byte() + 1;
    let end = node.end_byte().checked_sub(1)?;
    for part in children(node) {
        value.push_str(source.get(at..part.start_byte())?);
        at = part.end_byte();
        let written = text(part, source);
        match part.kind() {
            "template_substitution" => value.push(ANY),
            "escape_sequence" => match written.strip_prefix('\\')? {
                rest @ ("'" | "\"" | "`" | "\\" | "$") => value.push_str(rest),
                // 珍しいもの（`\n`・`\u…`）は、値を決めない。
                _ => value.push(ANY),
            },
            _ => value.push_str(written),
        }
    }
    value.push_str(source.get(at..end.max(at))?);
    Some(value)
}

/// `each` の名前の、値が入る所（`%i`・`$name.key`）を [`ANY`] にする。
fn filled(title: &str) -> String {
    let mut value = String::new();
    let mut chars = title.chars().peekable();
    while let Some(ch) = chars.next() {
        match (ch, chars.peek()) {
            ('%', Some('%')) => {
                chars.next();
                value.push('%');
            }
            ('%', Some(next)) if next.is_ascii_alphabetic() || matches!(next, '#' | '$') => {
                chars.next();
                value.push(ANY);
            }
            ('$', Some(next)) if next.is_alphanumeric() || matches!(next, '#' | '_') => {
                while chars
                    .next_if(|ch| ch.is_alphanumeric() || matches!(ch, '#' | '_' | '.'))
                    .is_some()
                {}
                value.push(ANY);
            }
            _ => value.push(ch),
        }
    }
    value
}

/// 1 つのテストのファイルの結果を足す。
fn read_file(request: &Request, json: &Value, report: &mut Report) {
    let Some(file) = json["name"].as_str().map(PathBuf::from) else {
        return;
    };
    let shown = file.strip_prefix(&request.directory).unwrap_or(&file);
    let shown = shown.display().to_string();
    let empty = Vec::new();
    let tests = json["assertionResults"].as_array().unwrap_or(&empty);
    if tests.is_empty() && json["status"] == "failed" {
        let message = json["message"]
            .as_str()
            .map(|text| plain_text(text.as_bytes()));
        let message = message.unwrap_or_default();
        report.cases.push(Case {
            path: vec![shown],
            status: Status::Failed,
            duration: None,
            at: failed_at(&message, &file).or_else(|| {
                Some(Location {
                    path: file.clone(),
                    line: 1,
                })
            }),
            message: Some(message.trim().to_owned()).filter(|text| !text.is_empty()),
            test: TestRef {
                file: Some(file),
                path: Vec::new(),
                kind: Kind::Qualified,
            },
        });
        return;
    }
    for test in tests {
        let Some(title) = test["title"].as_str() else {
            continue;
        };
        let groups = test["ancestorTitles"].as_array().into_iter().flatten();
        let mut names: Vec<String> = groups
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
        names.push(title.to_owned());
        let status = match test["status"].as_str() {
            Some("passed") => Status::Passed,
            Some("failed") => Status::Failed,
            _ => Status::Skipped,
        };
        // 名前で絞ると、当たらなかったものもスキップとして書かれる。
        if status == Status::Skipped && !is_wanted(&request.scope, &names) {
            continue;
        }
        let messages: Vec<String> = test["failureMessages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|text| Some(plain_text(text.as_str()?.as_bytes())))
            .collect();
        let message = messages.join("\n\n");
        let line = test["location"]["line"].as_u64();
        let written = line.and_then(|line| {
            Some(Location {
                path: file.clone(),
                line: u32::try_from(line).ok()?,
            })
        });
        let mut path = vec![shown.clone()];
        path.extend(names.iter().cloned());
        report.cases.push(Case {
            path,
            status,
            duration: test["duration"]
                .as_f64()
                .and_then(|time| Duration::try_from_secs_f64(time / 1000.).ok()),
            at: (status == Status::Failed)
                .then(|| failed_at(&message, &file).or(written))
                .flatten(),
            message: Some(own_lines(&message)).filter(|text| !text.is_empty()),
            test: TestRef {
                file: Some(file.clone()),
                path: names,
                kind: Kind::Qualified,
            },
        });
    }
}

fn is_wanted(scope: &Scope, names: &[String]) -> bool {
    match scope {
        Scope::Tests(tests) => tests.iter().any(|test| {
            covers(&test.path, names)
                && (test.kind == Kind::Group || test.path.len() == names.len())
        }),
        Scope::Project | Scope::File(_) => true,
    }
}

/// スタックの 1 行（`at name (/path/a.js:1:2)`）の場所。
fn frame(line: &str) -> Option<Location> {
    let place = line.trim().strip_prefix("at ")?;
    let place = match place.rsplit_once('(') {
        Some((_, inner)) => inner.strip_suffix(')')?,
        None => place.strip_prefix("async ").unwrap_or(place),
    };
    let (place, _column) = place.rsplit_once(':')?;
    let (path, line) = place.rsplit_once(':')?;
    let path = Path::new(path.strip_prefix("file://").unwrap_or(path));
    path.is_absolute().then_some(Location {
        path: path.to_path_buf(),
        line: line.parse().ok()?,
    })
}

fn is_package(path: &Path) -> bool {
    path.components()
        .any(|part| part.as_os_str() == "node_modules")
}

/// 失敗した所。テストのファイルの行を先に、なければ利用者のファイルの行を選ぶ。
fn failed_at(message: &str, file: &Path) -> Option<Location> {
    let places: Vec<Location> = message
        .lines()
        .filter_map(frame)
        .filter(|place| !is_package(&place.path))
        .collect();
    let own = places.iter().find(|place| place.path == file);
    own.or(places.first()).cloned()
}

/// スタックから、道具の中の行を除く。
fn own_lines(message: &str) -> String {
    let lines: Vec<&str> = message
        .lines()
        .filter(|line| {
            let line = line.trim();
            let is_inner = line == "at new Promise (<anonymous>)"
                || line.starts_with("at ") && line.contains("node:internal/")
                || frame(line).is_some_and(|place| is_package(&place.path));
            !is_inner
        })
        .collect();
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::tests::{found, summary, write};
    use super::super::{Framework, Kind, Request, Scope, Status, TestRef};
    use super::{JavaScript, fits};

    const SOURCE: &str = r#"import { describe, expect, it, test } from "vitest";
test("adds", () => { expect(1 + 1).toBe(2); });
describe("group (a)", () => {
  it("works inside", () => { expect(true).toBe(true); });
  it("fails [x]", () => {
    expect({ a: 1 }).toEqual({ a: 2 });
  });
  it.each([[1, 2], [3, 3]])("row %i is %i", (a, b) => { expect(a).toBe(b); });
  it.skip("later", () => {});
});
describe("math", () => { test("throws", () => { helper(); }); });
test.todo("write me");
function helper() { throw new TypeError("boom"); }
"#;

    fn request(root: &Path, scope: Scope) -> Request {
        Request {
            directory: root.to_path_buf(),
            scope,
            report: "/tmp/r.json".into(),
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

    fn names(file: &str, source: &str) -> Vec<(u32, String, Kind)> {
        let found = found(&JavaScript, file, source).into_iter();
        found
            .map(|(line, _, name, kind)| (line, name, kind))
            .collect()
    }

    #[test]
    fn calls_with_a_written_name_are_tests() {
        let expected = [
            (2, "adds", Kind::Test),
            (3, "group (a)", Kind::Group),
            (4, "group (a)/works inside", Kind::Test),
            (5, "group (a)/fails [x]", Kind::Test),
            (8, "group (a)/row … is …", Kind::Template),
            (9, "group (a)/later", Kind::Test),
            (11, "math", Kind::Group),
            (11, "math/throws", Kind::Test),
            (12, "write me", Kind::Test),
        ]
        .map(|(line, name, kind)| (line, name.to_owned(), kind));
        assert_eq!(names("a.test.js", SOURCE), expected);
        let typed = "describe.each`a\n${1}`('$a.b of 5%%', function () {\n\
                     it(`is ${x as number} it\\'s`, async (): Promise<void> => {});\n});\n\
                     it(name, () => {});";
        for file in ["a.test.ts", "a.test.tsx"] {
            let found = names(file, typed);
            assert_eq!(found[0].1, "… of 5%", "{file}");
            assert_eq!(found[1].1, "… of 5%/is … it's");
            assert_eq!(found.len(), 2);
        }
        let other = SOURCE.replace("vitest", "@playwright/test");
        assert_eq!(names("a.spec.ts", &other), []);
    }

    #[test]
    fn unknown_parts_of_a_name_fit_anything() {
        for (pattern, name, expected) in [
            ("row … is …", "row 1 is 2", true),
            ("row … is …", "row 1 was 2", false),
            ("…", "", true),
            ("a", "ab", false),
            ("…b", "abb", true),
        ] {
            assert_eq!(fits(pattern, name), expected, "{pattern} {name}");
        }
    }

    #[test]
    fn commands_use_the_tool_of_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let web = root.join("packages/web");
        write(
            root,
            &[
                (
                    "packages/web/package.json",
                    r#"{"devDependencies":{"vitest":"^4"}}"#,
                ),
                ("api/package.json", "{}"),
            ],
        );
        let run = |directory: &Path, scope| JavaScript.command(&request(directory, scope));
        let error = run(&web, Scope::Project).unwrap_err().to_string();
        assert!(error.contains("node_modules"), "{error}");
        write(
            root,
            &[
                ("node_modules/vitest/vitest.mjs", ""),
                ("api/node_modules/jest/bin/jest.js", ""),
            ],
        );
        let start = "node ../../node_modules/vitest/vitest.mjs run --reporter=default \
                     --reporter=json --outputFile.json=/tmp/r.json";
        // `=` のある語は、引用符で囲まれる。
        let start = start
            .replace("--reporter=default", "'--reporter=default'")
            .replace("--reporter=json", "'--reporter=json'")
            .replace(
                "--outputFile.json=/tmp/r.json",
                "'--outputFile.json=/tmp/r.json'",
            );
        assert_eq!(run(&web, Scope::Project).unwrap(), start);
        let file = web.join("src/a.test.ts");
        let tests = vec![
            test(&file, &["group (a)", "row … is …"], Kind::Template),
            test(&file, &["math"], Kind::Group),
        ];
        assert_eq!(
            run(&web, Scope::Tests(tests)).unwrap(),
            format!(
                "{start} -t '^(group '\\\\'(a'\\\\')( > | )row .* is .*$|math( > | ))' src/a.test.ts"
            )
        );
        let api = root.join("api");
        let file = api.join("a.test.js");
        assert_eq!(
            run(&api, Scope::File(file.clone())).unwrap(),
            "node node_modules/jest/bin/jest.js --json '--outputFile=/tmp/r.json' \
             --testLocationInResults --runTestsByPath a.test.js"
        );
        // 読み込めなかったファイルは、名前で絞らない。
        let scope = Scope::Tests(vec![test(&file, &[], Kind::Qualified)]);
        let target = JavaScript.debug(&request(&api, scope)).unwrap();
        assert_eq!(target.language, "node");
        assert_eq!(target.values["program"], "node_modules/jest/bin/jest.js");
        assert_eq!(
            target.values["args"],
            "--runInBand '--testTimeout=86400000' --runTestsByPath a.test.js"
        );
    }

    #[test]
    fn results_of_both_tools_are_read() {
        use Status::{Failed, Passed, Skipped};

        crate::languages::grammars::init();
        for (text, first) in [
            (include_str!("samples/vitest4.json"), 1),
            (include_str!("samples/vitest5.json"), 1),
            (include_str!("samples/jest29.json"), 0),
            (include_str!("samples/jest30.json"), 0),
        ] {
            let dir = tempfile::tempdir().unwrap();
            write(dir.path(), &[("src/calc.test.js", SOURCE)]);
            let text = text.replace("/work", dir.path().to_str().unwrap());
            let read = |scope| {
                let mut report = JavaScript.read(&request(dir.path(), scope), &text);
                report.cases.sort_by_key(|case| case.path[0].clone());
                report
            };
            let report = read(Scope::Project);
            let calc = |name: &str| format!("src/calc.test.js/{name}");
            // Jest の見本は、import の 1 行だけ短い。
            let line = |line: u32| Some(line - 1 + first);
            assert_eq!(
                summary(&report),
                [
                    ("src/broken.test.js".into(), Failed, Some(1)),
                    (calc("adds"), Passed, None),
                    (calc("group (a)/works inside"), Passed, None),
                    (calc("group (a)/fails [x]"), Failed, line(6)),
                    (calc("group (a)/row 1 is 2"), Failed, line(8)),
                    (calc("group (a)/row 3 is 3"), Passed, None),
                    (calc("group (a)/later"), Skipped, None),
                    (calc("math/throws"), Failed, line(13)),
                    (calc("write me"), Skipped, None),
                ]
            );
            let message = report.cases[7].message.as_deref().unwrap();
            assert!(message.starts_with("TypeError: boom"), "{message}");
            assert!(!message.contains("node_modules"), "{message}");
            // `each` の 1 つの行は、書いた所の行に戻る。
            assert_eq!(JavaScript.locate(&report.cases[4].test).unwrap().line, 8);

            // 名前で絞ったときの、当たらなかったものは出さない。
            let only = test(Path::new("a"), &["group (a)"], Kind::Group);
            let report = read(Scope::Tests(vec![only]));
            let skipped: Vec<_> = summary(&report)
                .into_iter()
                .filter(|(_, status, _)| *status == Skipped)
                .map(|(name, ..)| name)
                .collect();
            assert_eq!(skipped, [calc("group (a)/later")]);
        }
        let half = JavaScript.read(&request(Path::new("/"), Scope::Project), "{\"testRe");
        assert_eq!(half.cases, []);
    }
}

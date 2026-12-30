//! Rust（`cargo test`）。
//!
//! 安定版には機械向けの出力がないので、端末への出力を読む。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use tree_sitter::Node;

use super::{
    Case, Found, Framework, Kind, Location, MAX_NODE_DEPTH, Report, Request, Scope, Status,
    TestRef, children, find_in, locate_in, no_tests, shell_line, text, walk,
};
use crate::exclusions::ExcludedDirs;
use crate::localization::tr;
use crate::run_configurations::DebugTarget;
use crate::run_configurations::detection::parse::toml_tables;

pub struct Cargo;

const MANIFEST: &str = "Cargo.toml";

/// 1 つの関数から、値ごとのテストを作る属性の名前。
const TEMPLATES: [&str; 4] = ["rstest", "test_case", "test_matrix", "parameterized"];

impl Framework for Cargo {
    fn file_types(&self) -> &'static [&'static str] {
        &["rust"]
    }

    fn find(&self, _: &Path, source: &str, root: Node) -> Vec<Found> {
        let mut found = Vec::new();
        find_items(root, source, &mut Vec::new(), &mut found);
        found
    }

    fn is_project(&self, directory: &Path) -> bool {
        directory.join(MANIFEST).is_file()
    }

    fn missing(&self) -> &'static str {
        tr!(
            "このファイルの上に Cargo.toml が見つかりません",
            "No Cargo.toml was found above this file",
            "이 파일의 상위에서 Cargo.toml을 찾을 수 없습니다"
        )
    }

    fn writes_report(&self) -> bool {
        false
    }

    fn command(&self, request: &Request) -> Result<String> {
        let selection = Selection::of(request)?;
        let mut words = vec!["cargo", "test", "--no-fail-fast"];
        words.extend(selection.cargo.iter().map(String::as_str));
        if !selection.harness.is_empty() {
            words.push("--");
            words.extend(selection.harness.iter().map(String::as_str));
        }
        shell_line(words)
    }

    fn debug(&self, request: &Request) -> Result<DebugTarget> {
        let selection = Selection::of(request)?;
        let cargo = shell_line(selection.cargo.iter().map(String::as_str))?;
        // 止まっている間に、ほかのテストを進めない。
        let harness = selection.harness.iter().map(String::as_str);
        let harness = shell_line(harness.chain(["--test-threads=1"]))?;
        Ok(DebugTarget {
            language: "rust".into(),
            values: [
                ("build", "test"),
                ("cargo-args", &cargo),
                ("args", &harness),
            ]
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .into(),
        })
    }

    fn read(&self, request: &Request, text: &str) -> Report {
        Reader::new(&request.directory).read(text)
    }

    fn is_same(&self, found: &TestRef, test: &TestRef) -> bool {
        match found.kind {
            // 値ごとの名前が、後に付く。
            Kind::Template => test.path.starts_with(&found.path),
            Kind::Test => test.path == found.path,
            _ => false,
        }
    }

    fn locate(&self, test: &TestRef) -> Option<Location> {
        // `file` は、クレートの始まりのファイル。モジュールのファイルを、深いものから探す。
        let root = test.file.as_deref()?;
        let base = root.parent()?;
        (0..test.path.len()).rev().find_map(|depth| {
            let (modules, rest) = test.path.split_at(depth);
            let within = TestRef {
                path: rest.to_vec(),
                ..test.clone()
            };
            let files = match modules.split_last() {
                None => vec![root.to_path_buf()],
                Some((last, parents)) => {
                    let parent = parents
                        .iter()
                        .fold(base.to_path_buf(), |dir, it| dir.join(it));
                    vec![
                        parent.join(format!("{last}.rs")),
                        parent.join(last).join("mod.rs"),
                    ]
                }
            };
            files.iter().find_map(|file| locate_in(self, file, &within))
        })
    }
}

/// `node` の中の関数とモジュールから、テストを `found` に足す。`modules` は、ファイルの中での場所。
fn find_items(node: Node, source: &str, modules: &mut Vec<String>, found: &mut Vec<Found>) {
    if modules.len() > MAX_NODE_DEPTH {
        return;
    }
    let mut attributes: Vec<Node> = Vec::new();
    for item in children(node) {
        match item.kind() {
            "attribute_item" => {
                attributes.push(item);
                continue;
            }
            "line_comment" | "block_comment" => continue,
            _ => {}
        }
        let attributes = std::mem::take(&mut attributes);
        let Some(name) = item.child_by_field_name("name") else {
            continue;
        };
        let mut path = modules.clone();
        path.push(plain_name(text(name, source)).to_owned());
        match item.kind() {
            "function_item" => {
                if let Some(kind) = test_kind(&attributes, source) {
                    let first = attributes.first().copied().unwrap_or(item);
                    let mut test = Found::new(item, name, path, kind);
                    test.lines = super::line_of(first)..=*test.lines.end();
                    found.push(test);
                }
            }
            "mod_item" => {
                let Some(body) = item.child_by_field_name("body") else {
                    continue;
                };
                let at = found.len();
                std::mem::swap(modules, &mut path);
                find_items(body, source, modules, found);
                std::mem::swap(modules, &mut path);
                if found.len() > at {
                    found.insert(at, Found::new(item, name, path, Kind::Group));
                }
            }
            _ => {}
        }
    }
}

/// `r#name` の、テストの名前に出る形。
fn plain_name(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// 関数の属性から決めた種類。テストでなければ `None`。`#[tokio::test]` のように、最後の名前が `test`
/// のものはテストとみなす。
fn test_kind(attributes: &[Node], source: &str) -> Option<Kind> {
    let names: Vec<&str> = attributes
        .iter()
        .filter_map(|item| item.named_child(0)?.named_child(0))
        .filter_map(|path| text(path, source).rsplit("::").next())
        .map(str::trim)
        .collect();
    if names.iter().any(|name| TEMPLATES.contains(name)) {
        Some(Kind::Template)
    } else {
        names.contains(&"test").then_some(Kind::Test)
    }
}

/// `cargo test` に渡す引数と、テストのプログラムに渡す引数。
#[derive(Debug, Default, PartialEq)]
struct Selection {
    cargo: Vec<String>,
    harness: Vec<String>,
}

impl Selection {
    fn of(request: &Request) -> Result<Self> {
        let directory = &request.directory;
        let tests: Vec<TestRef> = match &request.scope {
            Scope::Project => Vec::new(),
            Scope::File(file) => within(file, &[])?,
            Scope::Tests(tests) => {
                let mut all = Vec::new();
                for test in tests {
                    match &test.file {
                        // 名前の一部で絞ると、ほかのモジュールのものも動くので、1 つずつ渡す。
                        Some(file) if test.kind == Kind::Group => {
                            all.extend(within(file, &test.path)?);
                        }
                        _ => all.push(test.clone()),
                    }
                }
                all
            }
        };
        let manifest = fs::read_to_string(directory.join(MANIFEST)).unwrap_or_default();
        if request.scope == Scope::Project || tests.iter().any(|it| it.kind == Kind::Qualified) {
            let is_workspace = toml_tables(&manifest)
                .iter()
                .any(|table| table.name == "workspace");
            let cargo = is_workspace.then(|| "--workspace".to_owned());
            let mut harness = names(&tests, |test| test.path.clone());
            if !harness.is_empty() {
                harness.insert(0, "--exact".into());
            }
            return Ok(Self {
                cargo: cargo.into_iter().collect(),
                harness,
            });
        }
        let Some(file) = tests.first().and_then(|test| test.file.clone()) else {
            bail!(no_tests());
        };
        let target = Target::of(directory, &file, &manifest);
        let mut harness = names(&tests, |test| {
            let modules = target.modules.iter();
            modules.chain(&test.path).cloned().collect()
        });
        if tests.iter().all(|test| test.kind == Kind::Test) {
            harness.insert(0, "--exact".into());
        }
        // 1 つだけ選んだら、`#[ignore]` のものも動かす。
        if tests.len() == 1 {
            harness.push("--include-ignored".into());
        }
        Ok(Self {
            cargo: target.arguments,
            harness,
        })
    }
}

fn names(tests: &[TestRef], path: impl Fn(&TestRef) -> Vec<String>) -> Vec<String> {
    let mut names: Vec<_> = tests.iter().map(|test| path(test).join("::")).collect();
    // 違うクレートの、同じ名前のもの。
    let mut seen = std::collections::HashSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names
}

/// `file` の、`group` の中のテスト。
fn within(file: &Path, group: &[String]) -> Result<Vec<TestRef>> {
    let tests: Vec<_> = find_in(&Cargo, file)?
        .into_iter()
        .filter(|it| it.test.kind != Kind::Group && it.test.path.starts_with(group))
        .map(|it| TestRef {
            file: Some(file.to_path_buf()),
            ..it.test
        })
        .collect();
    if tests.is_empty() {
        bail!(no_tests());
    }
    Ok(tests)
}

/// ファイルの入るクレートと、その中のモジュール。
#[derive(Debug, Default, PartialEq)]
struct Target {
    arguments: Vec<String>,
    modules: Vec<String>,
}

impl Target {
    /// `package` のパッケージの `file`。ファイルの置き場所の慣例で決める。
    fn of(package: &Path, file: &Path, manifest: &str) -> Self {
        let relative = file
            .strip_prefix(package)
            .unwrap_or(file)
            .with_extension("");
        let mut parts: Vec<String> = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect();
        let named = |flag: &str, name: &str| vec![flag.to_owned(), name.to_owned()];
        let directory = if parts.is_empty() {
            String::new()
        } else {
            parts.remove(0)
        };
        let nested = match (directory.as_str(), parts.first().map(String::as_str)) {
            ("src", Some("bin")) if parts.len() > 1 => {
                parts.remove(0);
                Some(("--bin", package.join("src/bin")))
            }
            ("tests", _) => Some(("--test", package.join("tests"))),
            ("examples", _) => Some(("--example", package.join("examples"))),
            ("benches", _) => Some(("--bench", package.join("benches"))),
            _ => None,
        };
        if let Some((flag, base)) = nested {
            let name = parts.first().cloned().unwrap_or_default();
            // `tests/common/mod.rs` のような、クレートでない共有のモジュールは、どれから使うかが
            // 分からない。
            let is_crate = base.join(format!("{name}.rs")).is_file()
                || base.join(&name).join("main.rs").is_file();
            if !is_crate {
                return Self {
                    arguments: Vec::new(),
                    modules: modules(parts),
                };
            }
            parts.remove(0);
            if parts == ["main"] {
                parts.clear();
            }
            return Self {
                arguments: named(flag, &name),
                modules: modules(parts),
            };
        }
        if directory != "src" {
            return Self::default();
        }
        let (lib, main) = (package.join("src/lib.rs"), package.join("src/main.rs"));
        let is_main = match parts.first().map(String::as_str) {
            Some("lib") if parts.len() == 1 => false,
            Some("main") if parts.len() == 1 => true,
            Some(first) => !lib.is_file() || !declares(&lib, first) && declares(&main, first),
            None => false,
        };
        if parts.len() == 1 && matches!(parts[0].as_str(), "lib" | "main") {
            parts.clear();
        }
        let arguments = if !is_main {
            vec!["--lib".to_owned()]
        } else if let Some(name) = main_name(manifest) {
            named("--bin", &name)
        } else {
            Vec::new()
        };
        Self {
            arguments,
            modules: modules(parts),
        }
    }
}

/// `a/b/mod` を `a`・`b` にする。
fn modules(mut parts: Vec<String>) -> Vec<String> {
    parts.pop_if(|last| last == "mod");
    parts
}

/// `file` に、`mod name;` があるか。
fn declares(file: &Path, name: &str) -> bool {
    let source = fs::read_to_string(file).unwrap_or_default();
    source.lines().any(|line| {
        let line = line.split("//").next().unwrap_or_default().trim();
        line.strip_suffix(';')
            .and_then(|line| line.strip_suffix(name))
            .is_some_and(|line| line.trim_end().ends_with("mod") && line.ends_with(' '))
    })
}

/// `src/main.rs` のプログラムの名前。
fn main_name(manifest: &str) -> Option<String> {
    let tables = toml_tables(manifest);
    let declared = tables
        .iter()
        .find(|table| table.name == "bin" && table.get("path") == Some("src/main.rs"))
        .and_then(|table| table.get("name"));
    let package = || {
        let package = tables.iter().find(|table| table.name == "package")?;
        package.get("name")
    };
    declared.or_else(package).map(str::to_owned)
}

/// 出力の読み手。
struct Reader<'a> {
    directory: &'a Path,
    /// パニックの場所の、元になるディレクトリ。
    bases: Vec<PathBuf>,
    /// `src/lib.rs` のような始まりのファイルを探す、パッケージのディレクトリ。要るまで調べない。
    packages: Option<Vec<PathBuf>>,
    report: Report,
}

/// 動いているテストのプログラム。
#[derive(Default)]
struct Suite {
    label: String,
    /// クレートの始まりのファイル。
    root: Option<PathBuf>,
    /// 名前から、`Report::cases` での番号。
    cases: HashMap<String, usize>,
}

impl<'a> Reader<'a> {
    fn new(directory: &'a Path) -> Self {
        let workspace = directory.ancestors().find(|dir| {
            fs::read_to_string(dir.join(MANIFEST)).is_ok_and(|text| {
                toml_tables(&text)
                    .iter()
                    .any(|table| table.name == "workspace")
            })
        });
        let mut bases: Vec<_> = workspace.map(Path::to_path_buf).into_iter().collect();
        bases.push(directory.to_path_buf());
        Self {
            directory,
            bases,
            packages: None,
            report: Report::default(),
        }
    }

    fn read(mut self, text: &str) -> Report {
        let mut suite = Suite::default();
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            if let Some(started) = self.suite(line) {
                suite = started;
            } else if let Some((name, status, reason)) = result(line) {
                self.add(&mut suite, name, status, reason);
            } else if let Some(name) = output_header(line) {
                let mut output = Vec::new();
                while let Some(line) = lines
                    .next_if(|line| output_header(line).is_none() && line.trim_end() != "failures:")
                {
                    output.push(line);
                }
                if let Some(&ix) = suite.cases.get(name) {
                    self.explain(ix, name, &output);
                }
            } else if let Some(time) = finished_in(line)
                && !suite.cases.is_empty()
            {
                let path = vec![suite.label.clone()];
                self.report.durations.push((path, time));
            }
        }
        self.report
    }

    /// `Running unittests src/lib.rs (target/…/app-0123)` か `Doc-tests app` の行。
    fn suite(&mut self, line: &str) -> Option<Suite> {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("Doc-tests ") {
            return Some(Suite {
                label: format!("Doc-tests {name}"),
                ..Suite::default()
            });
        }
        let (source, program) = line
            .strip_prefix("Running ")?
            .strip_suffix(')')?
            .split_once(" (")?;
        let source = source.strip_prefix("unittests ").unwrap_or(source);
        let program = Path::new(program).file_stem()?.to_str()?;
        let name = program.rsplit_once('-').map_or(program, |(name, _)| name);
        Some(Suite {
            label: format!("{name} ({source})"),
            root: self.crate_root(source, name),
            cases: HashMap::new(),
        })
    }

    /// `source`（パッケージからのパス）から始まる、`name` のクレートのファイル。
    fn crate_root(&mut self, source: &str, name: &str) -> Option<PathBuf> {
        let packages = self.packages.get_or_insert_with(|| {
            let mut packages = Vec::new();
            walk(self.directory, &ExcludedDirs::default(), (), |dir, ()| {
                if dir.join(MANIFEST).is_file() {
                    packages.push(dir.to_path_buf());
                }
                Some(())
            });
            packages
        });
        let having: Vec<&PathBuf> = packages
            .iter()
            .filter(|package| package.join(source).is_file())
            .collect();
        let named = having.iter().find(|package| {
            let manifest = fs::read_to_string(package.join(MANIFEST)).unwrap_or_default();
            toml_tables(&manifest).iter().any(|table| {
                matches!(&*table.name, "package" | "lib" | "bin")
                    && table
                        .get("name")
                        .is_some_and(|it| it.replace('-', "_") == name.replace('-', "_"))
            })
        });
        let package = named.or(having.first())?;
        Some(package.join(source))
    }

    fn add(&mut self, suite: &mut Suite, name: &str, status: Status, reason: Option<&str>) {
        let documented = documented(name).map(|(file, line)| (file, line, name));
        let (names, at) = match documented {
            Some((file, line, name)) => (vec![name.to_owned()], self.location(file, line)),
            None => (name.split("::").map(str::to_owned).collect(), None),
        };
        let mut path = vec![suite.label.clone()];
        path.extend(names.iter().cloned());
        suite.cases.insert(name.to_owned(), self.report.cases.len());
        self.report.cases.push(Case {
            path,
            status,
            duration: None,
            message: reason.map(str::to_owned),
            at,
            test: TestRef {
                file: suite.root.clone(),
                path: names,
                kind: Kind::Qualified,
            },
        });
    }

    /// 失敗したテストの出力から、理由と場所を読む。
    fn explain(&mut self, ix: usize, name: &str, output: &[&str]) {
        // ほかのスレッドのパニックを先に出していることがある。
        let own = format!("thread '{name}' ");
        let panicked = |line: &&&str| line.contains(" panicked at ");
        let at = output
            .iter()
            .filter(panicked)
            .rfind(|line| line.starts_with(&own))
            .or_else(|| output.iter().find(panicked))
            .and_then(|line| {
                let place = line
                    .split_once(" panicked at ")?
                    .1
                    .trim_end()
                    .strip_suffix(':')?;
                let (place, _column) = place.rsplit_once(':')?;
                let (file, line) = place.rsplit_once(':')?;
                self.location(file, line.parse().ok()?)
            });
        let mut lines = output.to_vec();
        lines.retain(|line| !line.starts_with("note: run with `RUST_BACKTRACE"));
        let message = lines.join("\n").trim().to_owned();
        let case = &mut self.report.cases[ix];
        // ドキュメントのテストは、一時ファイルの場所を言う。
        if case.at.is_none() {
            case.at = at;
        }
        case.message = (!message.is_empty()).then_some(message);
    }

    fn location(&self, file: &str, line: u32) -> Option<Location> {
        let path = self
            .bases
            .iter()
            .map(|base| base.join(file))
            .find(|path| path.is_file())?;
        Some(Location { path, line })
    }
}

/// `test 名前 ... ok` の行。
fn result(line: &str) -> Option<(&str, Status, Option<&str>)> {
    let (name, result) = line
        .trim_end()
        .strip_prefix("test ")?
        .rsplit_once(" ... ")?;
    let (word, reason) = result
        .split_once(", ")
        .map_or((result, None), |(word, reason)| (word, Some(reason)));
    let status = match word.split(' ').next()? {
        "ok" => Status::Passed,
        "FAILED" => Status::Failed,
        "ignored" => Status::Skipped,
        _ => return None,
    };
    let name = [" - should panic", " - compile fail", " - compile"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name);
    Some((name, status, reason))
}

/// `---- 名前 stdout ----` の行の名前。
fn output_header(line: &str) -> Option<&str> {
    let inner = line
        .trim_end()
        .strip_prefix("---- ")?
        .strip_suffix(" ----")?;
    inner
        .strip_suffix(" stdout")
        .or_else(|| inner.strip_suffix(" stderr"))
}

/// `test result: …; finished in 0.12s` の行の時間。
fn finished_in(line: &str) -> Option<Duration> {
    let line = line.strip_prefix("test result: ")?;
    let (_, time) = line.rsplit_once("finished in ")?;
    let seconds = time.trim_end().strip_suffix('s')?.parse().ok()?;
    Duration::try_from_secs_f64(seconds).ok()
}

/// ドキュメントのテストの名前（`src/lib.rs - two (line 1)`）にある、ファイルと行。
fn documented(name: &str) -> Option<(&str, u32)> {
    let (file, rest) = name.split_once(" - ")?;
    let line = rest.rsplit_once("(line ")?.1.strip_suffix(')')?;
    Some((file, line.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::tests::{found, summary, write};
    use super::super::{Framework, Kind, Request, Scope, Status, TestRef};
    use super::Cargo;
    use crate::test_runs::plain_text;

    const LIB: &str = "\
/// ```
/// assert_eq!(my_app::two(), 2);
/// ```
pub fn two() -> i32 { 2 }

mod inner;

#[cfg(test)]
mod tests {
    #[test]
    fn ok() {}

    #[tokio::test]
    #[ignore = \"slow\"]
    async fn slow() {}

    #[rstest]
    #[case(1)]
    fn rows(#[case] n: i32) {}

    fn helper() {}

    mod deeper {
        #[test]
        fn r#match() {}
    }
}

mod empty { fn nothing() {} }
";

    fn request(root: &Path, scope: Scope) -> Request {
        Request {
            directory: root.to_path_buf(),
            scope,
            report: "/tmp/unused".into(),
            container: None,
        }
    }

    fn test(file: Option<&Path>, path: &[&str], kind: Kind) -> TestRef {
        TestRef {
            file: file.map(Path::to_path_buf),
            path: path.iter().map(|&it| it.to_owned()).collect(),
            kind,
        }
    }

    #[test]
    fn tests_are_functions_with_a_test_attribute_and_the_modules_around_them() {
        let expected = [
            (9, 26, "tests", Kind::Group),
            (11, 11, "tests/ok", Kind::Test),
            (15, 15, "tests/slow", Kind::Test),
            (19, 19, "tests/rows", Kind::Template),
            (23, 26, "tests/deeper", Kind::Group),
            (25, 25, "tests/deeper/match", Kind::Test),
        ]
        .map(|(line, end, name, kind)| (line, end, name.to_owned(), kind));
        let mut read = found(&Cargo, "src/lib.rs", LIB);
        // 範囲の終わりは、閉じる括弧の行。
        assert_eq!(read[0].1, 27);
        read[0].1 = 26;
        assert_eq!(read, expected);
        // 書きかけでも、読める所は読む。
        assert_eq!(
            found(&Cargo, "a.rs", "#[test]\nfn a() {}\n#[test]\nfn b(").first(),
            Some(&(2, 2, "a".into(), Kind::Test))
        );
    }

    #[test]
    fn commands_name_the_target_and_the_whole_path_of_the_test() {
        crate::languages::grammars::init();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let one = "#[test]\nfn it_works() {}\n";
        write(
            root,
            &[
                ("Cargo.toml", "[package]\nname = \"my-app\"\n"),
                ("src/lib.rs", LIB),
                ("src/main.rs", "mod only_main;\nfn main() {}"),
                ("src/inner.rs", ""),
                ("src/inner/a.rs", one),
                ("src/inner/b/mod.rs", one),
                ("src/only_main.rs", one),
                ("src/bin/tool.rs", one),
                ("tests/it.rs", one),
                ("tests/big/main.rs", one),
                ("tests/big/part.rs", one),
                ("tests/common/mod.rs", one),
            ],
        );
        let run = |scope| Cargo.command(&request(root, scope)).unwrap();
        assert_eq!(run(Scope::Project), "cargo test --no-fail-fast");
        for (file, arguments, name) in [
            ("src/inner/a.rs", "--lib ", "inner::a::"),
            ("src/inner/b/mod.rs", "--lib ", "inner::b::"),
            ("src/only_main.rs", "--bin my-app ", "only_main::"),
            ("src/bin/tool.rs", "--bin tool ", ""),
            ("tests/it.rs", "--test it ", ""),
            ("tests/big/main.rs", "--test big ", ""),
            ("tests/big/part.rs", "--test big ", "part::"),
            ("tests/common/mod.rs", "", "common::"),
        ] {
            let expected = format!(
                "cargo test --no-fail-fast {arguments}-- --exact {name}it_works --include-ignored"
            );
            assert_eq!(run(Scope::File(root.join(file))), expected, "{file}");
        }
        let lib = root.join("src/lib.rs");
        let group = test(Some(&lib), &["tests", "deeper"], Kind::Group);
        assert_eq!(
            run(Scope::Tests(vec![group])),
            "cargo test --no-fail-fast --lib -- --exact tests::deeper::match --include-ignored"
        );
        // 値ごとの名前になるものが混じれば、名前の一部で絞る。
        assert_eq!(
            run(Scope::File(lib)),
            "cargo test --no-fail-fast --lib -- \
             tests::ok tests::slow tests::rows tests::deeper::match"
        );
        // 結果から動かし直すものは、全体での名前を使う。
        let failed = [
            test(
                Some(&root.join("src/lib.rs")),
                &["tests", "ok"],
                Kind::Qualified,
            ),
            test(None, &["src/lib.rs - two (line 1)"], Kind::Qualified),
        ];
        assert_eq!(
            run(Scope::Tests(failed.to_vec())),
            "cargo test --no-fail-fast -- --exact tests::ok 'src/lib.rs - two (line 1)'"
        );
        write(root, &[("Cargo.toml", "[workspace]\nmembers = [\"a\"]\n")]);
        assert_eq!(run(Scope::Project), "cargo test --no-fail-fast --workspace");
        let empty = Scope::File(root.join("src/inner.rs"));
        assert!(Cargo.command(&request(root, empty)).is_err());
    }

    #[test]
    fn debugging_builds_the_same_target_and_runs_one_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tests/it.rs");
        write(dir.path(), &[("tests/it.rs", "")]);
        let scope = Scope::Tests(vec![test(Some(&file), &["a"], Kind::Test)]);
        let target = Cargo.debug(&request(dir.path(), scope)).unwrap();
        assert_eq!(target.language, "rust");
        assert_eq!(target.values["cargo-args"], "--test it");
        assert_eq!(
            target.values["args"],
            "--exact a --include-ignored '--test-threads=1'"
        );
    }

    /// `cargo` 1.100 の、端末への出力。
    const OUTPUT: &str = include_str!("samples/cargo.txt");

    #[test]
    fn the_output_of_the_terminal_is_read() {
        use Status::{Failed, Passed, Skipped};

        crate::languages::grammars::init();
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            &[
                ("Cargo.toml", "[package]\nname = \"my-app\""),
                ("src/lib.rs", "mod tests;"),
                ("src/tests.rs", "#[test]\nfn ok() {}\n"),
                ("tests/it.rs", ""),
            ],
        );
        let raw = OUTPUT.replace("^[", "\x1b").replace('\n', "\r\n");
        let text = plain_text(raw.as_bytes());
        let report = Cargo.read(&request(dir.path(), Scope::Project), &text);
        let lib = |name: &str| format!("my_app (src/lib.rs)/tests/{name}");
        assert_eq!(
            summary(&report),
            [
                (lib("ok"), Passed, None),
                (lib("slow"), Skipped, None),
                (lib("err"), Failed, None),
                (lib("panics"), Passed, None),
                (lib("panics_wrong"), Failed, Some(19)),
                (lib("bad"), Failed, Some(10)),
                ("my_app (src/main.rs)/in_main".into(), Passed, None),
                ("it (tests/it.rs)/whole".into(), Failed, Some(2)),
                (
                    "Doc-tests my_app/src/lib.rs - two (line 1)".into(),
                    Passed,
                    Some(1)
                ),
            ]
        );
        let message = |ix: usize| report.cases[ix].message.as_deref().unwrap();
        assert_eq!(message(1), "slow");
        assert_eq!(message(2), "Error: \"no\"");
        assert!(message(5).starts_with("noise\n"));
        assert!(
            message(5).ends_with("計算 1\n  left: 2\n right: 3"),
            "{}",
            message(5)
        );
        assert!(message(7).ends_with("multi\nline"));
        assert_eq!(report.durations.len(), 4);
        // 通ったテストも、モジュールのファイルから探せる。
        let at = Cargo.locate(&report.cases[0].test).unwrap();
        assert_eq!((at.path, at.line), (dir.path().join("src/tests.rs"), 2));

        // 途中で止めても、終わった分は残る。
        let partial = &text[..text.find("test tests::err").unwrap()];
        let report = Cargo.read(&request(dir.path(), Scope::Project), partial);
        assert_eq!(report.cases.len(), 2);
    }
}

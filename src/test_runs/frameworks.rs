//! テストを動かせる道具（言語ごと）の定義。
//!
//! 言語を足すときは、`frameworks/<言語>.rs` に [`Framework`] を実装し、[`FRAMEWORKS`] に 1 行足す。
//! 画面と実行の側は、言語を名前で見分けない。言語の違いで分けたくなったら、[`Framework`] に
//! 尋ねることを足す。

mod cargo;
mod javascript;
mod php;

use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui_kit::component::highlighter::LanguageRegistry;
use tree_sitter::Node;

use super::containers::{Connected, Container};
use crate::docker_paths::parse;
use crate::document::LIGHT_BYTES;
use crate::exclusions::ExcludedDirs;
use crate::languages::language_for;
use crate::localization::{tr, tr_format};
use crate::run_configurations::DebugTarget;
use crate::run_configurations::detection::parse::shell_word;

pub static FRAMEWORKS: &[&dyn Framework] = &[&cargo::Cargo, &php::Php, &javascript::JavaScript];

/// 入れ子の節をたどる深さの上限。壊れたコードで、スタックを使い切らない。
const MAX_NODE_DEPTH: usize = 200;
/// 全体を実行するときに、プロジェクトの中を降りる深さ（ルートが 0）と、調べるディレクトリの数の上限。
const MAX_DEPTH: usize = 4;
const MAX_DIRS: usize = 2_000;

pub trait Framework: Sync {
    /// テストを書くファイルの種類（[`crate::languages`] の名前）。
    fn file_types(&self) -> &'static [&'static str];

    /// `source` の中のテスト。書かれた順で、まとまりは中のものより先。制限モードでも呼ぶので、渡された
    /// ものを読むだけにする。
    fn find(&self, path: &Path, source: &str, root: Node) -> Vec<Found>;

    /// `directory` でテストを動かせるか。ファイルを読むだけで決める。
    fn is_project(&self, directory: &Path) -> bool;

    /// [`Self::is_project`] のディレクトリがないときの理由。
    fn missing(&self) -> &'static str;

    /// `directory` のテストを動かせるコンテナ。コンテナの中で動かすことに対応していなければ `None`。
    /// 制限モードでも呼ぶので、`root` の中のファイルを読むだけで決める。
    fn containers(&self, _root: &Path, _directory: &Path) -> Option<Vec<Container>> {
        None
    }

    /// 結果を、端末への出力でなく、[`Request::report`] のファイルから読むか。
    fn writes_report(&self) -> bool;

    /// シェルに渡す 1 行。
    fn command(&self, request: &Request) -> Result<String>;

    /// 同じテストをデバッグする構成。1 つのプログラムとして動かせないなら、理由を返す。
    fn debug(&self, request: &Request) -> Result<DebugTarget>;

    /// 終わった分の結果。`text` は、ファイルの中身か、[`super::plain_text`] で直した出力。途中まで
    /// 書かれたものも渡す。
    fn read(&self, request: &Request, text: &str) -> Report;

    /// `found` が、結果の `test` を書いた所か。
    fn is_same(&self, found: &TestRef, test: &TestRef) -> bool {
        found.path == test.path
    }

    /// テストを書いた所。ディスクを読むので、バックグラウンドで呼ぶ。
    fn locate(&self, test: &TestRef) -> Option<Location> {
        locate_in(self, test.file.as_deref()?, test)
    }
}

/// 保存してある `file` の中の、`test` を書いた所。
fn locate_in(
    framework: &(impl Framework + ?Sized),
    file: &Path,
    test: &TestRef,
) -> Option<Location> {
    let found = find_in(framework, file).ok()?;
    let found = found.iter().find(|it| framework.is_same(&it.test, test))?;
    Some(Location {
        path: file.to_path_buf(),
        line: found.line,
    })
}

/// 保存してある `file` の中のテスト。
fn find_in(framework: &(impl Framework + ?Sized), file: &Path) -> Result<Vec<Found>> {
    let source = fs::read_to_string(file).with_context(|| {
        let file = file.display();
        tr_format!(
            "{file} を読めません",
            "Couldn't read {file}",
            "{file}을(를) 읽을 수 없습니다"
        )
    })?;
    Ok(find(framework, file, language_for(file), &source))
}

/// `file` のテストを動かすディレクトリ。`root` より外は探さない。
pub fn directory_of(framework: &dyn Framework, root: &Path, file: &Path) -> Result<PathBuf> {
    file.ancestors()
        .skip(1)
        .take_while(|directory| directory.starts_with(root))
        .find(|directory| framework.is_project(directory))
        .map(Path::to_path_buf)
        .with_context(|| framework.missing())
}

/// `file` の `line` 行（1 から数える）を囲む、いちばん内側のもの。なければ、ファイルのすべて。
pub fn scope_at(framework: &dyn Framework, file: &Path, line: u32) -> Result<Scope> {
    let found = find_in(framework, file)?;
    let innermost = found
        .iter()
        .rfind(|it| it.lines.contains(&line))
        .map(|it| it.scope(file));
    Ok(innermost.unwrap_or_else(|| Scope::File(file.to_path_buf())))
}

/// `language` のファイルのテストを動かすもの。
pub fn for_language(language: &str) -> Option<&'static dyn Framework> {
    FRAMEWORKS
        .iter()
        .copied()
        .find(|framework| framework.file_types().contains(&language))
}

/// `source` の中のテスト。時間がかかりうるので、バックグラウンドで呼ぶ。
pub fn find(
    framework: &(impl Framework + ?Sized),
    path: &Path,
    language: &str,
    source: &str,
) -> Vec<Found> {
    if source.len() > LIGHT_BYTES {
        return Vec::new();
    }
    let grammar = LanguageRegistry::singleton()
        .language(language)
        .and_then(|config| config.language);
    grammar
        .and_then(|grammar| parse(source, &grammar))
        .map_or_default(|tree| framework.find(path, source, tree.root_node()))
}

/// `root` の中の、テストを動かせるディレクトリ。同じ道具のものの中は、そこからまとめて動かすので
/// 探さない。
pub fn projects(root: &Path, excluded: &ExcludedDirs) -> Vec<(&'static dyn Framework, PathBuf)> {
    let mut found = Vec::new();
    let all: Vec<usize> = (0..FRAMEWORKS.len()).collect();
    walk(root, excluded, all, |directory, wanted| {
        let mut rest = Vec::new();
        for &ix in wanted {
            if FRAMEWORKS[ix].is_project(directory) {
                found.push((FRAMEWORKS[ix], directory.to_path_buf()));
            } else {
                rest.push(ix);
            }
        }
        (!rest.is_empty()).then_some(rest)
    });
    found
}

/// `root` から、浅いディレクトリの順に `visit` を呼ぶ。返した値を、その中のディレクトリに渡す。
/// `None` なら、中に入らない。
fn walk<T: Clone>(
    root: &Path,
    excluded: &ExcludedDirs,
    first: T,
    mut visit: impl FnMut(&Path, &T) -> Option<T>,
) {
    let mut pending = VecDeque::from([(root.to_path_buf(), 0, first)]);
    let mut seen = 0;
    while let Some((directory, depth, value)) = pending.pop_front() {
        seen += 1;
        if seen > MAX_DIRS {
            return;
        }
        let Some(value) = visit(&directory, &value).filter(|_| depth < MAX_DEPTH) else {
            continue;
        };
        // 並びを決めておく。リンクの先には入らない（輪になっていることがある）。
        let names: BTreeSet<_> = fs::read_dir(&directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name())
            .collect();
        for name in names {
            let text = name.to_string_lossy();
            let path = directory.join(&name);
            if !text.starts_with('.')
                && !matches!(&*text, "node_modules" | "vendor" | "target")
                && !excluded.is_excluded_dir(&path)
            {
                pending.push_back((path, depth + 1, value.clone()));
            }
        }
    }
}

/// 動かす範囲。
#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    /// [`Request::directory`] のすべて。
    Project,
    File(PathBuf),
    Tests(Vec<TestRef>),
}

#[derive(Clone, Debug)]
pub struct Request {
    pub directory: PathBuf,
    pub scope: Scope,
    /// 結果を書くファイル。リポジトリの外にある。
    pub report: PathBuf,
    /// 動かすコンテナ。手元で動かすなら `None`。ほかの欄のパスは、どちらでも手元のもの。
    pub container: Option<Arc<Connected>>,
}

/// テストか、そのまとまりの名前。形は言語ごとに決める。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestRef {
    pub file: Option<PathBuf>,
    pub path: Vec<String>,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Test,
    /// 渡した値で名前が変わり、いくつものテストになるもの。
    Template,
    /// 中のテストをまとめて動かすもの。
    Group,
    /// 結果から取った、ファイルによらない全体での名前。
    Qualified,
}

/// エディタのファイルの中で見つけたテスト。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// 名前のある行。1 から数える。
    pub line: u32,
    /// 書かれている範囲。
    pub lines: RangeInclusive<u32>,
    pub test: TestRef,
}

impl Found {
    /// `node` に書かれ、`name` の行に名前のあるもの。
    fn new(node: Node, name: Node, path: Vec<String>, kind: Kind) -> Self {
        Self {
            line: line_of(name),
            lines: line_of(node)..=row(node.end_position().row),
            test: TestRef {
                file: None,
                path,
                kind,
            },
        }
    }

    /// 動かす範囲。`file` は、見つけたファイル。
    pub fn scope(&self, file: &Path) -> Scope {
        Scope::Tests(vec![TestRef {
            file: Some(file.to_path_buf()),
            ..self.test.clone()
        }])
    }
}

fn row(row: usize) -> u32 {
    u32::try_from(row).map_or(u32::MAX, |row| row.saturating_add(1))
}

fn line_of(node: Node) -> u32 {
    row(node.start_position().row)
}

/// ソースの行。1 から数える。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Passed,
    Failed,
    Skipped,
}

/// 1 つのテストの結果。
#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    /// 木での場所。最後が、テストの名前。
    pub path: Vec<String>,
    pub status: Status,
    pub duration: Option<Duration>,
    /// 失敗かスキップの理由。
    pub message: Option<String>,
    /// 失敗した所。
    pub at: Option<Location>,
    /// もう一度動かすときの名前。
    pub test: TestRef,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub cases: Vec<Case>,
    /// テストごとの時間が分からないときの、まとまりの時間。
    pub durations: Vec<(Vec<String>, Duration)>,
}

/// `words` を、シェルの 1 行にする。
pub(super) fn shell_line<'a>(words: impl IntoIterator<Item = &'a str>) -> Result<String> {
    let words: Result<Vec<String>> = words
        .into_iter()
        .map(|word| {
            shell_word(word).with_context(|| {
                let word = word.escape_debug();
                tr_format!(
                    "コマンドに書けない名前です: {word}",
                    "This name can't be used in a command: {word}",
                    "명령에 사용할 수 없는 이름입니다: {word}"
                )
            })
        })
        .collect();
    Ok(words?.join(" "))
}

pub(super) fn utf8(path: &Path) -> Result<&str> {
    path.to_str().with_context(|| {
        let path = path.display();
        tr_format!(
            "パスを引数にできません: {path}",
            "The path can't be used as an argument: {path}",
            "경로를 인수로 사용할 수 없습니다: {path}"
        )
    })
}

/// `directory` で動かすコマンドに渡す、`file` のパス。
fn relative<'a>(directory: &Path, file: &'a Path) -> Result<&'a str> {
    utf8(file.strip_prefix(directory).unwrap_or(file))
}

/// 動かす範囲のファイル。重なりは除く。
fn files(scope: &Scope) -> Vec<&Path> {
    let mut files: Vec<&Path> = match scope {
        Scope::Project => Vec::new(),
        Scope::File(file) => vec![file],
        Scope::Tests(tests) => tests.iter().filter_map(|it| it.file.as_deref()).collect(),
    };
    files.sort_unstable();
    files.dedup();
    files
}

fn no_tests() -> &'static str {
    tr!(
        "このファイルにテストが見つかりません",
        "No tests were found in this file",
        "이 파일에서 테스트를 찾을 수 없습니다"
    )
}

/// 正規表現の、特別な文字を打ち消す。`/` は、`/` で囲む書き方のため。
fn escape_pattern(text: &str, escaped: &mut String) {
    for ch in text.chars() {
        if r"\^$.|?*+()[]{}/".contains(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
}

fn text<'a>(node: Node, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    node.named_children(&mut node.walk()).collect()
}

#[cfg(test)]
pub mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        Framework, Kind, Location, Report, Scope, Status, directory_of, find, for_language,
        projects, scope_at,
    };
    use crate::exclusions::ExcludedDirs;

    /// 見つけたテストの、行・範囲の終わり・名前・種類。
    pub fn found(
        framework: &'static dyn Framework,
        file: &str,
        source: &str,
    ) -> Vec<(u32, u32, String, Kind)> {
        crate::languages::grammars::init();
        let path = Path::new(file);
        find(
            framework,
            path,
            crate::languages::language_for(path),
            source,
        )
        .into_iter()
        .map(|it| {
            (
                it.line,
                *it.lines.end(),
                it.test.path.join("/"),
                it.test.kind,
            )
        })
        .collect()
    }

    /// 結果の、名前・状態・失敗した行。
    pub fn summary(report: &Report) -> Vec<(String, Status, Option<u32>)> {
        let cases = report.cases.iter();
        cases
            .map(|case| {
                let line = case.at.as_ref().map(|at: &Location| at.line);
                (case.path.join("/"), case.status, line)
            })
            .collect()
    }

    pub fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, contents) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
    }

    #[test]
    fn projects_are_found_once_for_each_tool_outside_excluded_directories() {
        let dir = tempfile::tempdir().unwrap();
        let package = r#"{"devDependencies":{"vitest":"4"}}"#;
        write(
            dir.path(),
            &[
                ("Cargo.toml", "[package]\nname=\"a\""),
                ("crates/b/Cargo.toml", "[package]\nname=\"b\""),
                ("web/package.json", package),
                ("web/inner/package.json", package),
                ("node_modules/x/package.json", package),
                ("built/package.json", package),
                ("api/phpunit.xml", ""),
                ("api/vendor/bin/phpunit", ""),
                ("docs/package.json", "{}"),
            ],
        );
        let excluded = ExcludedDirs::of([dir.path().join("built")]);
        let found: Vec<PathBuf> = projects(dir.path(), &excluded)
            .into_iter()
            .map(|(_, path)| path.strip_prefix(dir.path()).unwrap().to_path_buf())
            .collect();
        assert_eq!(found, ["", "api", "web"].map(PathBuf::from));
    }

    #[test]
    fn the_innermost_test_around_the_line_runs_in_the_nearest_project() {
        crate::languages::grammars::init();
        let dir = tempfile::tempdir().unwrap();
        let source =
            "fn a() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn one() {\n    }\n\n}\n";
        write(
            dir.path(),
            &[
                ("Cargo.toml", "[package]\nname=\"a\""),
                ("crates/b/Cargo.toml", "[package]\nname=\"b\""),
                ("crates/b/src/lib.rs", source),
            ],
        );
        let rust = for_language("rust").unwrap();
        let file = dir.path().join("crates/b/src/lib.rs");
        let names = |line| match scope_at(rust, &file, line).unwrap() {
            Scope::Tests(tests) => tests.iter().map(|it| it.path.join("::")).collect(),
            scope => {
                assert_eq!(scope, Scope::File(file.clone()));
                Vec::new()
            }
        };
        assert_eq!(names(1), Vec::<String>::new());
        assert_eq!(names(6), ["tests::one"]);
        assert_eq!(names(7), ["tests"]);

        let near = directory_of(rust, dir.path(), &file).unwrap();
        assert_eq!(near, dir.path().join("crates/b"));
        // 開いているプロジェクトの外では動かさない。
        assert!(directory_of(rust, &dir.path().join("crates/b/src"), &file).is_err());
    }
}

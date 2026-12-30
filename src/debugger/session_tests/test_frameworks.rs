//! テストの道具（`test_runs/frameworks`）が作る構成で、テストの中に止まれることを確かめる。
//!
//! アダプタのほかに、`TASO_TEST_TOOLS` のディレクトリに、道具を入れたプロジェクトが要る
//! （`test_runs/tool_tests.rs`）。

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use gpui_kit::TestAppContext;

use super::node::JS_DEBUG;
use super::php::{PHP_DEBUG, php_command};
use super::{Case, conforms, plan_in, processes};
use crate::test_runs::frameworks::{Request, Scope, for_language, scope_at};
use crate::test_runs::tool_tests::connect;

/// `root` のプロジェクトの `source` の、`line` 行のテストをデバッグする。
fn debugs(
    cx: &mut TestAppContext,
    root: &Path,
    source: PathBuf,
    line: u32,
    installed: Option<&str>,
    names: [&'static str; 2],
) {
    crate::languages::grammars::init();
    let language = crate::languages::language_for(&source);
    let framework = for_language(language).unwrap();
    let request = Request {
        directory: root.to_path_buf(),
        scope: scope_at(framework, &source, line).unwrap(),
        report: PathBuf::new(),
        container: None,
    };
    debugs_request(cx, &request, source, installed, names);
}

fn debugs_request(
    cx: &mut TestAppContext,
    request: &Request,
    source: PathBuf,
    installed: Option<&str>,
    names: [&'static str; 2],
) {
    let root = &request.directory;
    let language = crate::languages::language_for(&source);
    let framework = for_language(language).unwrap();
    let target = framework.debug(request).unwrap();
    let mut values: Vec<(&str, &str)> = target
        .values
        .iter()
        .map(|(key, value)| (&**key, &**value))
        .collect();
    let php = php_command().join(" ");
    if target.language == "php" && request.container.is_none() {
        values.push(("php", &php));
    }
    let case = Case {
        plan: plan_in(root, &target.language, installed, &values),
        source,
        argument: (names[0], "1"),
        sum: (names[1], "3"),
        after_start: None,
    };
    conforms(cx, case);
    assert_eq!(processes(root.to_str().unwrap()), Vec::<String>::new());
}

/// 道具を入れた `name` のプロジェクトに、`source` を一時的に置いて試す。
fn in_tools(
    cx: &mut TestAppContext,
    name: &str,
    suffix: &str,
    source: &str,
    installed: Option<&str>,
    names: [&'static str; 2],
) {
    let tools = std::env::var_os("TASO_TEST_TOOLS").expect("TASO_TEST_TOOLS");
    let root = fs::canonicalize(PathBuf::from(tools).join(name)).unwrap();
    // Pest は、ルートに置いたファイルを受け付けない。
    let nested = root.join("tests/Unit");
    let directory = if nested.is_dir() { &nested } else { &root };
    let mut file = tempfile::Builder::new()
        .prefix("Debug")
        .suffix(suffix)
        .tempfile_in(directory)
        .unwrap();
    let class = file.path().file_stem().unwrap().to_str().unwrap();
    let source = source.replace("CLASS", class);
    file.write_all(source.as_bytes()).unwrap();
    let path = file.path().to_path_buf();
    debugs(cx, &root, path, 7, installed, names);
}

const JAVASCRIPT: &str = "HEAD
function add(a, b) {
  const sum = a + b;
  return sum;
}
describe('group (x)', () => {
  test('adds', () => { expect(add(1, 2)).toBe(3); });
  test('other', () => { add(5, 6); });
});
";

const PHPUNIT: &str = r"<?php
function add(int $a, int $b): int {
    $sum = $a + $b;
    return $sum;
}
class CLASS extends PHPUnit\Framework\TestCase {
    public function test_adds(): void { $this->assertSame(3, add(1, 2)); }
    public function test_other(): void { add(5, 6); }
}
";

#[gpui_kit::test]
#[ignore = "js-debug・Node.js と、TASO_TEST_TOOLS の Vitest を使う"]
fn vitest(cx: &mut TestAppContext) {
    let head = "import { describe, expect, test } from 'vitest';";
    let source = JAVASCRIPT.replace("HEAD", head);
    in_tools(cx, "vitest5", ".test.js", &source, JS_DEBUG, ["a", "sum"]);
}

#[gpui_kit::test]
#[ignore = "js-debug・Node.js と、TASO_TEST_TOOLS の Jest を使う"]
fn jest(cx: &mut TestAppContext) {
    let source = JAVASCRIPT.replace("HEAD", "const { sep } = require('node:path');");
    in_tools(cx, "jest30", ".test.js", &source, JS_DEBUG, ["a", "sum"]);
}

#[gpui_kit::test]
#[ignore = "php-debug・Xdebug・PHP・Node.js と、TASO_TEST_TOOLS の PHPUnit を使う"]
fn phpunit(cx: &mut TestAppContext) {
    in_tools(
        cx,
        "phpunit12",
        "Test.php",
        PHPUNIT,
        PHP_DEBUG,
        ["$a", "$sum"],
    );
}

#[gpui_kit::test]
#[ignore = "php-debug・Xdebug・PHP・Node.js と、TASO_TEST_TOOLS の Pest を使う"]
fn pest(cx: &mut TestAppContext) {
    let source = r"<?php
function add(int $a, int $b): int {
    $sum = $a + $b;
    return $sum;
}
describe('group', function () {
    it('adds', function () { expect(add(1, 2))->toBe(3); });
    it('does more', function () { add(5, 6); });
});
";
    in_tools(cx, "pest5", "Test.php", source, PHP_DEBUG, ["$a", "$sum"]);
}

/// コンテナの中のテストに止まり、変数を読み、終えた後に、中にも何も残らない。
fn debugs_in_container(cx: &mut TestAppContext, project: &str, directory: &str, id: &str) {
    let (root, container) = connect(project, directory, id).unwrap();
    let container = std::sync::Arc::new(container);
    let mut file = tempfile::Builder::new()
        .prefix("Debug")
        .suffix("Test.php")
        .tempfile_in(root.join("tests/Unit"))
        .unwrap();
    // コンテナの利用者が、持ち主とは限らない。
    let readable = std::os::unix::fs::PermissionsExt::from_mode(0o644);
    fs::set_permissions(file.path(), readable).unwrap();
    let class = file
        .path()
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    file.write_all(PHPUNIT.replace("CLASS", &class).as_bytes())
        .unwrap();
    let source = file.path().to_path_buf();
    crate::languages::grammars::init();
    let framework = for_language("php").unwrap();
    let request = Request {
        directory: root.clone(),
        scope: scope_at(framework, &source, 7).unwrap(),
        report: PathBuf::new(),
        container: Some(container.clone()),
    };
    debugs_request(cx, &request, source, PHP_DEBUG, ["$a", "$sum"]);
    let list = "for p in /proc/[0-9]*; do tr '\\0' ' ' <$p/cmdline; echo; done 2>/dev/null";
    crate::test_wait::wait_until(cx, |_| {
        let left = container.output(&[], &["sh", "-c", list]).unwrap();
        !left.contains(&class)
    });
}

#[gpui_kit::test]
#[ignore = "php-debug・Node.js・docker と、TASO_DOCKER_TOOLS を使う"]
fn phpunit_in_a_container(cx: &mut TestAppContext) {
    debugs_in_container(cx, "plain", "apps/phpunit12", "::app");
}

#[gpui_kit::test]
#[ignore = "php-debug・Node.js・docker と、TASO_DOCKER_TOOLS を使う"]
fn phpunit_in_sail(cx: &mut TestAppContext) {
    debugs_in_container(cx, "sail", "", "sail");
}

/// コンテナの中のデバッグを始められない理由。
fn refusal(project: &str, directory: &str, id: &str) -> String {
    let (root, container) = connect(project, directory, id).unwrap();
    let request = Request {
        scope: Scope::File(root.join("tests/Unit/CalcTest.php")),
        directory: root,
        report: PathBuf::new(),
        container: Some(container.into()),
    };
    let error = for_language("php").unwrap().debug(&request).unwrap_err();
    error.to_string()
}

#[test]
#[ignore = "docker と、TASO_DOCKER_TOOLS を使う"]
fn a_container_that_cannot_debug_tells_how_to_fix_it() {
    let error = refusal("alpine", "", "::app");
    assert!(error.contains("docker-php-ext-enable xdebug"), "{error}");
    let error = refusal("plain", "apps/phpunit12", "::cutoff");
    assert!(
        error.contains("host.docker.internal:host-gateway"),
        "{error}"
    );
}

#[gpui_kit::test]
#[ignore = "Cargo と Xcode の lldb-dap を使う"]
fn cargo(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = "\
#[inline(never)]
fn add(a: i32, b: i32) -> i32 {
    let sum = a + b;
    std::hint::black_box(sum)
}
#[test]
fn adds() { assert_eq!(add(1, 2), 3); }
#[test]
fn other() { add(5, 6); }
";
    fs::create_dir(root.join("tests")).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"sample\"\nedition = \"2024\"\n",
    )
    .unwrap();
    let file = root.join("tests/it.rs");
    fs::write(&file, source).unwrap();
    debugs(cx, &root, file, 7, None, ["a", "sum"]);
}

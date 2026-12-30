//! 本物の道具で、コマンドを作ってから結果を読むまでを確かめるテスト。
//!
//! `cargo test test_runs::tool_tests -- --ignored` で実行する。Rust のほかは、`TASO_TEST_TOOLS` の
//! ディレクトリに、道具を入れたプロジェクト（`vitest*`・`jest*`・`phpunit*`・`pest*`）が要る。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::frameworks::{
    self, Framework, Report, Request, Scope, Status, TestRef, directory_of, for_language,
};
use super::plain_text;

fn run(framework: &dyn Framework, directory: &Path, scope: Scope) -> Report {
    let temp = tempfile::tempdir().unwrap();
    let request = Request {
        directory: directory.to_path_buf(),
        scope,
        report: temp.path().join("a report"),
    };
    let command = framework.command(&request).unwrap();
    let output = Command::new("/bin/sh")
        .args(["-c", &format!("{command} 2>&1")])
        .current_dir(directory)
        .output()
        .unwrap();
    let text = if framework.writes_report() {
        fs::read_to_string(&request.report).unwrap_or_default()
    } else {
        plain_text(&output.stdout)
    };
    let report = framework.read(&request, &text);
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(!report.cases.is_empty(), "{command}\n{shown}");
    report
}

/// ファイルのすべて・見つけたもの 1 つずつ・失敗したものだけを動かす。
fn conforms(language: &str, root: &Path, file: &str) {
    crate::languages::grammars::init();
    let framework = for_language(language).unwrap();
    let file = root.join(file);
    let directory = directory_of(framework, root, &file).unwrap();
    let whole = run(framework, &directory, Scope::File(file.clone()));
    let source = fs::read_to_string(&file).unwrap();
    let found = frameworks::find(framework, &file, language, &source);
    assert!(found.len() > 2);
    for item in &found {
        let report = run(framework, &directory, item.scope(&file));
        let expected: Vec<_> = whole
            .cases
            .iter()
            .filter(|case| report.cases.iter().any(|it| it.path == case.path))
            .collect();
        assert_eq!(report.cases.len(), expected.len(), "{item:?}");
        for case in &report.cases {
            let at = framework.locate(&case.test).unwrap();
            assert!(item.lines.contains(&at.line), "{item:?} {case:?}");
        }
    }
    let failed = |report: &Report| -> Vec<Vec<String>> {
        let cases = report.cases.iter();
        cases
            .filter(|case| case.status == Status::Failed)
            .map(|case| case.path.clone())
            .collect()
    };
    let tests: Vec<TestRef> = whole
        .cases
        .iter()
        .filter(|case| case.status == Status::Failed)
        .map(|case| case.test.clone())
        .collect();
    assert!(tests.len() > 1);
    for case in whole.cases.iter().filter(|it| it.status == Status::Failed) {
        assert!(case.message.is_some(), "{case:?}");
    }
    let again = run(framework, &directory, Scope::Tests(tests));
    assert_eq!(failed(&again), failed(&whole));
    let all = run(framework, &directory, Scope::Project);
    assert!(all.cases.len() >= whole.cases.len());
}

/// `name` で始まる、道具を入れたプロジェクト。
fn tools(name: &str) -> Vec<PathBuf> {
    let dir = std::env::var_os("TASO_TEST_TOOLS").expect("TASO_TEST_TOOLS");
    let mut found: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(name))
        .map(|entry| entry.path())
        .collect();
    found.sort();
    assert!(!found.is_empty(), "{name}");
    found
}

#[test]
#[ignore = "cargo でビルドする"]
fn cargo() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let files = [
        (
            "Cargo.toml",
            "[package]\nname = \"my-app\"\nedition = \"2024\"\n",
        ),
        (
            "src/lib.rs",
            "/// ```\n/// assert!(false);\n/// ```\npub fn a() {}\nmod inner;\n",
        ),
        (
            "src/inner.rs",
            "#[cfg(test)]\nmod tests {\n    #[test]\n    fn ok() {}\n    #[test]\n    #[ignore = \"x\"]\n    \
             fn slow() {}\n    #[test]\n    fn bad() {\n        println!(\"noise\");\n        \
             assert_eq!(1, 2);\n    }\n    mod deeper {\n        #[test]\n        fn bad() -> \
             Result<(), String> { Err(\"no\".into()) }\n    }\n}\n",
        ),
        ("tests/it.rs", "#[test]\nfn whole() {}\n"),
    ];
    for (name, contents) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    conforms("rust", &root, "src/inner.rs");
}

#[test]
#[ignore = "TASO_TEST_TOOLS の Vitest を使う"]
fn vitest() {
    for root in tools("vitest") {
        conforms("javascript", &root, "src/calc.test.js");
    }
}

#[test]
#[ignore = "TASO_TEST_TOOLS の Jest を使う"]
fn jest() {
    for root in tools("jest") {
        conforms("javascript", &root, "src/calc.test.js");
    }
}

#[test]
#[ignore = "TASO_TEST_TOOLS の PHPUnit を使う"]
fn phpunit() {
    for root in tools("phpunit") {
        conforms("php", &root, "tests/Unit/CalcTest.php");
    }
}

#[test]
#[ignore = "TASO_TEST_TOOLS の Pest を使う"]
fn pest() {
    for root in tools("pest") {
        conforms("php", &root, "tests/Unit/CalcTest.php");
        conforms("php", &root, "tests/Unit/ThingTest.php");
    }
}

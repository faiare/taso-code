//! 本物の道具で、コマンドを作ってから結果を読むまでを確かめるテスト。
//!
//! `cargo test test_runs::tool_tests -- --ignored` で実行する。Rust のほかは、`TASO_TEST_TOOLS` の
//! ディレクトリに、道具を入れたプロジェクト（`vitest*`・`jest*`・`phpunit*`・`pest*`）が要る。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::containers::{self, Connected};
use super::frameworks::{
    self, Framework, Report, Request, Scope, Status, TestRef, directory_of, for_language,
};
use super::plain_text;
use crate::shutdown::Shutdown;
use crate::terminal::Program;

fn run_in(
    framework: &dyn Framework,
    directory: &Path,
    scope: Scope,
    container: Option<Arc<Connected>>,
) -> Report {
    let temp = tempfile::tempdir().unwrap();
    let request = Request {
        directory: directory.to_path_buf(),
        scope,
        report: temp.path().join("a report"),
        container,
    };
    let command = framework.command(&request).unwrap();
    let mut child = Command::new("/bin/sh")
        .args(["-c", &format!("{command} 2>&1")])
        .current_dir(directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // 標準入力が閉じると、コンテナの中のものは止まる。
    let _stdin = child.stdin.take();
    let output = child.wait_with_output().unwrap();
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
    conforms_in(language, root, file, None);
}

fn conforms_in(language: &str, root: &Path, file: &str, container: Option<&Arc<Connected>>) {
    let run = |framework: &dyn Framework, directory: &Path, scope| {
        run_in(framework, directory, scope, container.cloned())
    };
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

/// `TASO_DOCKER_TOOLS` の `project` の、`directory` を動かせるコンテナ `id` につなぐ。
pub fn connect(project: &str, directory: &str, id: &str) -> anyhow::Result<(PathBuf, Connected)> {
    let tools = std::env::var_os("TASO_DOCKER_TOOLS").expect("TASO_DOCKER_TOOLS");
    let root = fs::canonicalize(PathBuf::from(tools).join(project)).unwrap();
    let directory = root.join(directory);
    let found = for_language("php").unwrap().containers(&root, &directory);
    let container = found.unwrap().into_iter().find(|it| it.id == id).unwrap();
    let shell = Program {
        path: "/bin/sh".into(),
        arg0: "sh".into(),
        args: Vec::new(),
        env: Vec::new(),
    };
    let scratch = tempfile::tempdir().unwrap();
    let connecting = containers::connect(
        container,
        &directory,
        &shell,
        scratch.path(),
        Shutdown::default(),
    );
    Ok((directory.clone(), futures::executor::block_on(connecting)?))
}

fn conforms_in_container(project: &str, directory: &str, id: &str, files: &[&str]) {
    let (directory, container) = connect(project, directory, id).unwrap();
    let container = Arc::new(container);
    for file in files {
        conforms_in("php", &directory, file, Some(&container));
    }
}

const CALC: &str = "tests/Unit/CalcTest.php";

#[test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn compose_runs_phpunit() {
    conforms_in_container("plain", "apps/phpunit12", "::app", &[CALC]);
}

#[test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn compose_runs_old_phpunit() {
    conforms_in_container("plain", "apps/phpunit9", "::app", &[CALC]);
}

#[test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn compose_runs_pest() {
    let thing = "tests/Unit/ThingTest.php";
    conforms_in_container("plain", "apps/pest5", "::app", &[CALC, thing]);
}

#[test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn compose_runs_phpunit_on_alpine() {
    conforms_in_container("alpine", "", "::app", &[CALC]);
}

#[test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn sail_runs_phpunit() {
    conforms_in_container("sail", "", "sail", &[CALC]);
}

#[test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn a_stopped_container_is_reported_with_the_command_to_start_it() {
    let error = connect("plain", "apps/phpunit12", "::stopped").unwrap_err();
    let error = error.to_string();
    assert!(error.contains("docker compose up -d stopped"), "{error}");
}

/// 手元の `docker` を強制終了しても、コンテナの中の、終わりの合図を無視するものまで残らない。
#[test]
#[ignore = "docker と TASO_DOCKER_TOOLS を使う"]
fn nothing_is_left_in_the_container_when_docker_is_killed() {
    use std::os::unix::process::CommandExt as _;

    for (project, directory, id) in [
        ("plain", "apps/phpunit12", "::app"),
        ("alpine", "", "::app"),
        ("sail", "", "sail"),
    ] {
        let (_, container) = connect(project, directory, id).unwrap();
        let mark = format!("taso-mark-{}", std::process::id());
        let count = || -> usize {
            // 自分は `[t]` と書くので、数えない。
            let pattern = mark.replacen('t', "[t]", 1);
            let list = format!(
                "for p in /proc/[0-9]*; do tr '\\0' ' ' <$p/cmdline; echo; done 2>/dev/null | \
                 grep -c {pattern} || true"
            );
            let output = container.output(&[], &["sh", "-c", &list]).unwrap();
            output.trim().parse().unwrap()
        };
        let script = format!(
            "trap '' TERM HUP; php -r 'sleep(90);' {mark} & php -r 'sleep(91);' {mark}; sleep 92"
        );
        let words = container.program(&[], &["sh", "-c", &script]).unwrap();
        let mut child = Command::new(&words[0])
            .args(&words[1..])
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let wait = |wanted: fn(usize) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !wanted(count()) {
                assert!(Instant::now() < deadline, "{project}: {}", count());
            }
        };
        wait(|count| count >= 3);
        rustix::process::kill_process_group(
            rustix::process::Pid::from_child(&child),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        child.wait().unwrap();
        wait(|count| count == 0);
        // コンテナ自体は動いたまま。
        assert_eq!(container.output(&[], &["echo", "up"]).unwrap(), "up\n");
    }
}

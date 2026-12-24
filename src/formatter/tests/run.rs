//! `Formatter::run`。`#!/bin/sh` の偽のフォーマッタを動かす。

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tempfile::TempDir;

use crate::formatter::{Formatter, Input};

/// `body` を実行する偽のフォーマッタ。
///
/// 書き込み用に開いたままのファイルを、並行するテストの子プロセスが引き継ぐと、Linux では実行に
/// 失敗する（Text file busy）。このプロセスでは開かず、子プロセスに書かせる。
fn fake(input: Input, body: &str) -> (TempDir, Formatter) {
    let temp = tempfile::tempdir().unwrap();
    let program = temp.path().join("formatter");
    let mut writer = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(&program)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    writer
        .stdin
        .take()
        .unwrap()
        .write_all(format!("#!/bin/sh\n{body}\n").as_bytes())
        .unwrap();
    assert!(writer.wait().unwrap().success());
    let formatter = Formatter {
        name: "fake",
        program,
        args: Vec::new(),
        dir: temp.path().to_path_buf(),
        input,
    };
    (temp, formatter)
}

fn search_path() -> Vec<PathBuf> {
    vec!["/bin".into(), "/usr/bin".into()]
}

fn run(formatter: &Formatter, text: &str) -> anyhow::Result<String> {
    formatter.run(Path::new("/nowhere/source.php"), text, &search_path())
}

#[test]
fn the_text_goes_through_standard_input_and_output() {
    let (_temp, formatter) = fake(Input::Stdin, "tr a-z A-Z");
    assert_eq!(run(&formatter, "abc 日本語\n").unwrap(), "ABC 日本語\n");
}

#[test]
fn a_large_text_does_not_block() {
    let (_temp, formatter) = fake(Input::Stdin, "cat");
    let text = "0123456789\n".repeat(100_000);
    assert_eq!(run(&formatter, &text).unwrap(), text);
}

#[test]
fn a_temporary_file_with_the_same_name_is_rewritten_and_removed() {
    let (temp, formatter) = fake(
        Input::File,
        "printf %s \"$1\" > passed\ntr a-z A-Z < \"$1\" > \"$1.new\" && mv \"$1.new\" \"$1\"\n\
         echo progress",
    );
    assert_eq!(run(&formatter, "abc\n").unwrap(), "ABC\n");
    let passed = PathBuf::from(std::fs::read_to_string(temp.path().join("passed")).unwrap());
    assert_eq!(passed.file_name().unwrap(), "source.php");
    assert!(!passed.exists());
}

#[test]
fn the_search_path_becomes_path() {
    let (_temp, formatter) = fake(Input::Stdin, "printf %s \"$PATH\"");
    assert_eq!(run(&formatter, "").unwrap(), "/bin:/usr/bin");
}

#[test]
fn a_failure_reports_the_name_and_the_first_line_of_standard_error() {
    for input in [Input::Stdin, Input::File] {
        let (_temp, formatter) = fake(input, "echo >&2\necho 'syntax error' >&2\nexit 1");
        let error = run(&formatter, "abc").unwrap_err().to_string();
        assert!(error.contains("fake"), "{error}");
        assert!(error.contains("syntax error"), "{error}");
    }
}

#[test]
fn a_failure_explained_on_standard_output_is_reported() {
    let (_temp, formatter) = fake(Input::File, "echo 'bad file'\nexit 2");
    let error = run(&formatter, "abc").unwrap_err().to_string();
    assert!(error.contains("bad file"), "{error}");
}

#[test]
fn a_program_that_cannot_be_started_is_an_error() {
    let (temp, mut formatter) = fake(Input::Stdin, "cat");
    formatter.program = temp.path().join("missing");
    let error = run(&formatter, "abc").unwrap_err().to_string();
    assert!(error.contains("fake"), "{error}");
}

#[test]
fn an_empty_output_does_not_erase_the_text() {
    let (_temp, formatter) = fake(Input::Stdin, "cat > /dev/null");
    assert_eq!(run(&formatter, "a = 1 ").unwrap(), "a = 1 ");
    // 空白だけのファイルは、空にしてよい。
    assert_eq!(run(&formatter, " \n").unwrap(), "");
}

/// 本物の gofmt で整形する。CI の Linux などにはないので、なければ確かめない。
#[test]
fn gofmt_formats_go_and_reports_syntax_errors() {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let search_path: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("main.go");
    let Some(formatter) = Formatter::find(&path, temp.path(), "go", &search_path) else {
        return;
    };
    let run = |text| formatter.run(&path, text, &search_path);
    assert_eq!(
        run("package main\nfunc main(){\nx:=1\n}").unwrap(),
        "package main\n\nfunc main() {\n\tx := 1\n}\n"
    );
    let error = run("package main\nfunc {").unwrap_err().to_string();
    assert!(error.starts_with("gofmt: "), "{error}");
}

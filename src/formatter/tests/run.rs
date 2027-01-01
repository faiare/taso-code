//! `Formatter::run`。`#!/bin/sh` の偽のフォーマッタを動かす。

use std::io::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tempfile::TempDir;

use super::write;
use crate::formatter::{Formatter, Input, PartOption};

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
        part: PartOption::None,
        plugin: None,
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

/// 呼ばれるたびに引数を `ran` に残し、`--plugin` がなければ `message` で失敗する偽の Prettier。
fn needs_plugin(message: &str) -> (TempDir, Formatter) {
    let (temp, mut formatter) = fake(
        Input::Stdin,
        &format!(
            "echo \"$*\" >> ran\ncase \"$*\" in *--plugin=*) exec tr a-z A-Z ;; esac\n\
             cat >&2 <<'END'\n{message}\nEND\nexit 2"
        ),
    );
    formatter.args = vec!["--stdin".into()];
    formatter.plugin = Some("prettier-plugin-astro");
    (temp, formatter)
}

fn calls(temp: &TempDir) -> Vec<String> {
    let ran = std::fs::read_to_string(temp.path().join("ran")).unwrap();
    ran.lines().map(str::to_owned).collect()
}

#[test]
fn the_plugin_is_added_only_when_the_parser_is_unknown() {
    for message in [
        "[error] No parser could be inferred for file \"/p/a.astro\".",
        "[error] Couldn't resolve parser \"astro\".",
    ] {
        let (temp, formatter) = needs_plugin(message);
        assert_eq!(run(&formatter, "abc\n").unwrap(), "ABC\n", "{message}");
        assert_eq!(
            calls(&temp),
            ["--stdin", "--stdin --plugin=prettier-plugin-astro"],
            "{message}"
        );
    }
}

#[test]
fn the_plugin_is_not_passed_when_the_first_run_succeeds() {
    let (temp, mut formatter) = fake(Input::Stdin, "echo \"$*\" >> ran\ncat");
    formatter.plugin = Some("prettier-plugin-astro");
    assert_eq!(run(&formatter, "abc\n").unwrap(), "abc\n");
    assert_eq!(calls(&temp), [""]);
}

#[test]
fn another_failure_is_reported_without_a_retry() {
    let (temp, formatter) = needs_plugin("[error] SyntaxError: Unexpected token");
    let error = run(&formatter, "abc").unwrap_err().to_string();
    assert!(error.contains("SyntaxError"), "{error}");
    assert_eq!(calls(&temp), ["--stdin"]);
}

#[test]
fn an_unknown_parser_is_not_retried_without_a_plugin() {
    let (temp, mut formatter) = needs_plugin("[error] No parser could be inferred");
    formatter.plugin = None;
    let error = run(&formatter, "abc").unwrap_err().to_string();
    assert!(error.contains("No parser could be inferred"), "{error}");
    assert_eq!(calls(&temp), ["--stdin"]);
}

#[test]
fn the_plugin_is_tried_only_once_and_its_failure_is_reported() {
    let (temp, mut formatter) = fake(
        Input::Stdin,
        "echo \"$*\" >> ran\ncase \"$*\" in\n\
         *--plugin=*) echo \"Couldn't resolve parser again\" >&2 ;;\n\
         *) echo 'No parser could be inferred' >&2 ;;\nesac\nexit 2",
    );
    formatter.plugin = Some("prettier-plugin-astro");
    let error = run(&formatter, "abc").unwrap_err().to_string();
    assert_eq!(error, "fake: Couldn't resolve parser again");
    assert_eq!(calls(&temp).len(), 2);
}

/// 本物の gofmt で整形する。CI の Linux などにはないので、なければ確かめない。
#[test]
fn gofmt_formats_go_and_reports_syntax_errors() {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let search_path: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("main.go");
    let Some(formatter) = Formatter::find(&path, temp.path(), "go", &search_path, None) else {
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

/// 最初の 1 文字。
const FIRST: Range<usize> = 0..1;

/// 一部だけを整形させると、渡された引数を最後の行に出す偽のフォーマッタ。
fn part_args(part: PartOption, text: &str, selected: &str) -> String {
    let (_temp, mut formatter) = fake(Input::Stdin, "cat\necho \"$*\"");
    formatter.part = part;
    let start = text.find(selected).unwrap();
    let part = start..start + selected.len();
    let path = Path::new("/nowhere/source");
    let output = formatter
        .run_parts(path, text, &[part], &search_path())
        .unwrap();
    output.strip_prefix(text).unwrap().trim_end().to_owned()
}

#[test]
fn each_formatter_is_told_the_part_in_its_own_way() {
    let text = "a\n😀 bb\ncc\nd\n";
    // Prettier は UTF-16 で、ほかは行で数える。
    assert_eq!(
        part_args(PartOption::Prettier, text, "bb\ncc"),
        "--range-start=5 --range-end=10 --end-of-line=auto"
    );
    assert_eq!(part_args(PartOption::Ruff, text, "bb\ncc"), "--range=2-4");
    assert_eq!(
        part_args(PartOption::Black, text, "bb\ncc"),
        "--line-ranges=2-3"
    );
    assert_eq!(
        part_args(PartOption::Rustfmt, text, "bb"),
        r#"--unstable-features --file-lines [{"file":"stdin","range":[2,2]}]"#
    );
}

#[test]
fn several_parts_are_formatted_one_by_one() {
    // 渡された行の前に、1 行足す。前の範囲は、後ろの整形でずれない。
    let (_temp, mut formatter) = fake(Input::Stdin, "sed \"${1#--line-ranges=*-}i\\\\\nnew\n\"");
    formatter.part = PartOption::Black;
    let path = Path::new("/nowhere/source.py");
    let parts = [0..1, 4..5];
    let output = formatter.run_parts(path, "a\nb\nc\n", &parts, &search_path());
    assert_eq!(output.unwrap(), "new\na\nb\nnew\nc\n");
}

#[test]
fn a_formatter_that_cannot_format_a_part_is_named_and_not_run() {
    for part in [PartOption::None, PartOption::NotForLanguage] {
        let (temp, mut formatter) = fake(Input::Stdin, ": > ran\ncat");
        formatter.part = part;
        let path = Path::new("/nowhere/source.css");
        let error = formatter
            .run_parts(path, "abc", &[FIRST], &search_path())
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("fake は、"), "{error}");
        assert!(
            error.contains("選択範囲だけの整形に対応していません"),
            "{error}"
        );
        assert!(!temp.path().join("ran").exists());
    }
}

#[test]
fn a_version_that_does_not_know_the_option_is_reported_as_unsupported() {
    let cases = [
        (
            PartOption::Rustfmt,
            "Unrecognized option: 'unstable-features'",
        ),
        (
            PartOption::Black,
            "Usage: black [OPTIONS]\n\nError: No such option: --line-ranges",
        ),
        (
            PartOption::Ruff,
            "error: unexpected argument '--range' found",
        ),
    ];
    for (part, message) in cases {
        let (_temp, mut formatter) = fake(
            Input::Stdin,
            &format!("cat >&2 <<'END'\n{message}\nEND\nexit 2"),
        );
        formatter.part = part;
        let run = |text| {
            let path = Path::new("/nowhere/source");
            let result = formatter.run_parts(path, text, &[FIRST], &search_path());
            result.unwrap_err().to_string()
        };
        assert_eq!(run("abc"), "fake は、選択範囲だけの整形に対応していません");
    }
    // ほかの失敗は、理由をそのまま知らせる。
    let (_temp, mut formatter) = fake(Input::Stdin, "echo 'bad syntax' >&2\nexit 1");
    formatter.part = PartOption::Ruff;
    let error = formatter
        .run_parts(Path::new("/nowhere/a.py"), "a", &[FIRST], &search_path())
        .unwrap_err();
    assert_eq!(error.to_string(), "fake: bad syntax");
}

/// 本物の rustfmt。安定版は一部だけの整形に対応せず、nightly は選んだ行だけを整形する。
#[test]
fn rustfmt_formats_only_the_part_or_says_it_cannot() {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let search_path: Vec<PathBuf> = std::env::split_paths(&path_var).collect();
    let temp = tempfile::tempdir().unwrap();
    write(temp.path(), "Cargo.toml", "edition = \"2024\"\n");
    let path = temp.path().join("main.rs");
    let Some(formatter) = Formatter::find(&path, temp.path(), "rust", &search_path, None) else {
        return;
    };
    let text = "fn a(){}\n\nfn b(){}\n";
    let second = 10..18;
    match formatter.run_parts(&path, text, &[second], &search_path) {
        Ok(output) => assert_eq!(output, "fn a(){}\n\nfn b() {}\n"),
        Err(error) => assert_eq!(
            error.to_string(),
            "rustfmt は、選択範囲だけの整形に対応していません"
        ),
    }
}

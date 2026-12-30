use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui_kit::TestAppContext;

use super::{Case, conforms, plan, project, search_path, tools};
use crate::debugger::adapters::{self, Setup};
use crate::test_wait::wait_until;

const GO: &str = "package main
func add(a, b int) int {
	sum := a + b
	return sum
}
func main() {
	println(add(1, 2))
}
";
const DELVE: Option<&str> = Some("delve/files");

fn module(name: &str, text: &str) -> (tempfile::TempDir, PathBuf) {
    let (temp, source) = project(name, text);
    let manifest = "module example.com/sample\n\ngo 1.22\n";
    fs::write(temp.path().join("go.mod"), manifest).unwrap();
    (temp, source)
}

fn case(source: PathBuf, values: &[(&str, &str)]) -> Case {
    Case {
        plan: plan("go", &source, DELVE, values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    }
}

#[gpui_kit::test]
#[ignore = "Delve と Go を使う"]
fn program(cx: &mut TestAppContext) {
    // フラグを渡さないと、ビルドできない。
    let (temp, source) = module("main.go", &GO.replace("add(1, 2)", "add(1, two)"));
    let two = "//go:build dev\n\npackage main\n\nconst two = 2\n";
    fs::write(temp.path().join("two.go"), two).unwrap();
    // ビルドしたものは別の所に置くので、残っていないかを引数で見分ける。
    let marker = source.parent().unwrap().to_str().unwrap().to_owned();
    let case = case(source, &[("build-flags", "-tags=dev"), ("args", &marker)]);
    let binary = PathBuf::from(case.plan.arguments["output"].as_str().unwrap());
    conforms(cx, case);
    assert!(!binary.exists());
}

#[gpui_kit::test]
#[ignore = "Delve と Go を使う"]
fn test(cx: &mut TestAppContext) {
    let text = "package sample; import \"testing\"
func add(t *testing.T, a, b int) int {
	sum := a + b
	return sum
}
func TestAdd(t *testing.T) { add(t, 1, 2) }
func TestOther(t *testing.T) { add(t, 5, 5) }
";
    let (_temp, source) = module("sample_test.go", text);
    let values = [("mode", "test"), ("args", "-test.run=TestAdd")];
    conforms(cx, case(source, &values));
}

/// コンテナの中のように、ビルドした所のパスが違うプログラムにつなぐ。止めている間に終えても、
/// 最後まで動く。
#[gpui_kit::test]
#[ignore = "Delve と Go を使う"]
fn attached_with_mapped_paths(cx: &mut TestAppContext) {
    let (_temp, source) = module("main.go", GO);
    let looping = GO
        .replace("package main", "package main; import (\"os\"; \"time\")")
        .replace(
            "println(add(1, 2))",
            "for range 20 { add(1, 2); time.Sleep(50 * time.Millisecond) }
	os.WriteFile(\"done\", nil, 0o600)",
        );
    let (_remote, remote) = module("main.go", &looping);
    let remote = remote.parent().unwrap();
    let mut delve = Command::new(tools().join("delve/files/dlv"))
        .args(["debug", "--headless", "--accept-multiclient"])
        .arg("--listen=127.0.0.1:0")
        .current_dir(remote)
        .env("PATH", std::env::join_paths(search_path()).unwrap())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(delve.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.trim().rsplit_once("127.0.0.1:").unwrap().1;
    let mapping = format!("{}=.", remote.display());
    let values = [("mode", "attach"), ("port", port), ("mappings", &*mapping)];
    conforms(cx, case(source, &values));
    wait_until(cx, |_| remote.join("done").exists());
    // つないだだけなので、Delve は動き続けている。
    assert!(delve.try_wait().unwrap().is_none());
    delve.kill().unwrap();
    delve.wait().unwrap();
}

/// 始められない理由。
fn refused(directory: &Path, values: &[(&str, &str)]) -> String {
    let setup = Setup {
        directory: directory.to_path_buf(),
        environment: Vec::new(),
        values: values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        search_path: search_path(),
        installed: Some(tools().join("delve/files")),
    };
    let plan = adapters::language("go").unwrap().prepare(&setup);
    plan.err().unwrap().to_string()
}

#[test]
#[ignore = "Go を使う"]
fn explains_why_it_cannot_start() {
    let (temp, source) = module("main.go", "package main\n\nfunc main() { missing() }\n");
    fs::create_dir_all(temp.path().join("lib")).unwrap();
    fs::write(temp.path().join("lib/lib.go"), "package lib\n").unwrap();
    let directory = source.parent().unwrap();
    for (values, reason) in [
        (&[][..], "undefined: missing"),
        (&[("package", "lib")], "main のパッケージではない"),
        (&[("package", "none")], "none"),
        (&[("package", "./...")], "1 つに絞れません"),
        (
            &[("package", "lib"), ("mode", "test")],
            "テストがありません",
        ),
        (&[("mode", "attach"), ("port", "x")], "ポート"),
    ] {
        let message = refused(directory, values);
        assert!(message.contains(reason), "{values:?}: {message}");
    }
}

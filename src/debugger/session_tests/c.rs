use std::fs;
use std::path::Path;

use gpui_kit::TestAppContext;

use super::{Case, Setup, adapters, conforms, plan, project, search_path};

/// C と C++ のどちらとしても読める。
const SOURCE: &str = "#include <stdio.h>
int add(int a, int b) {
    int sum = a + b;
    return sum;
}
int main(void) {
    printf(\"%d\\n\", add(1, 2));
    return 0;
}
";

fn builds(cx: &mut TestAppContext, file: &str, build: &str) {
    let (_temp, source) = project(file, SOURCE);
    let values = [("build", build), ("program", "out/app")];
    let case = Case {
        plan: plan("cpp", &source, None, &values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

/// `values` の構成を始められない理由。
pub fn failure(language: &str, source: &Path, values: &[(&str, &str)]) -> String {
    let setup = Setup {
        directory: source.parent().unwrap().to_path_buf(),
        environment: Vec::new(),
        values: values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        search_path: search_path(),
        installed: None,
    };
    let language = adapters::language(language).unwrap();
    format!("{:#}", language.prepare(&setup).unwrap_err())
}

#[gpui_kit::test]
#[ignore = "Xcode の clang と lldb-dap を使う"]
fn c_program(cx: &mut TestAppContext) {
    builds(cx, "main.c", "mkdir -p out && cc -g main.c -o out/app");
}

#[gpui_kit::test]
#[ignore = "Xcode の clang と lldb-dap を使う"]
fn cpp_program(cx: &mut TestAppContext) {
    builds(cx, "main.cpp", "mkdir -p out && c++ -g main.cpp -o out/app");
}

#[test]
#[ignore = "Xcode の clang と lldb-dap を使う"]
fn failures_tell_what_to_fix() {
    let (temp, source) = project("main.c", "int main(void) { return nope; }\n");
    fs::write(temp.path().join("notes.txt"), "").unwrap();
    for (values, expected) in [
        (&[][..], "実行ファイル"),
        (
            &[("build", "cc main.c -o app"), ("program", "app")],
            "'nope'",
        ),
        // エラーを標準出力に出す道具。
        (
            &[("build", "echo broken; exit 1"), ("program", "app")],
            "broken",
        ),
        (&[("program", "app")], "実行ファイルがありません"),
        (
            &[("program", "notes.txt")],
            "実行できるファイルではありません",
        ),
    ] {
        let error = failure("cpp", &source, values);
        assert!(error.contains(expected), "{error}");
    }
}

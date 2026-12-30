use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gpui_kit::TestAppContext;

use super::{Case, conforms, plan, project};

/// 本物の SDK。
const FLUTTER: &str = "3.35.3";

/// Dart は、宣言と足し算のそれぞれで止まるので、宣言を別の行にする。
const ADD: &str = "int add(int a, int b) {
  int sum;
  sum = a + b;
  return sum;
}
";

/// fvm で SDK を選んだパッケージ。依存は、手元のキャッシュから入れる。
fn package(file: &str, text: &str, dependencies: &str) -> (tempfile::TempDir, PathBuf) {
    let (temp, _) = project(".fvmrc", &format!(r#"{{"flutter": "{FLUTTER}"}}"#));
    let root = temp.path().canonicalize().unwrap();
    let pubspec = format!("name: sample\nenvironment: {{sdk: ^3.0.0}}\n{dependencies}\n");
    fs::write(root.join("pubspec.yaml"), pubspec).unwrap();
    let source = root.join(file);
    fs::write(&source, text).unwrap();
    (temp, source)
}

fn get_dependencies(directory: &Path, tool: &str) {
    let bin = crate::app_data::home_dir()
        .unwrap()
        .join("fvm/versions")
        .join(FLUTTER)
        .join("bin");
    let output = Command::new(bin.join(tool))
        .args(["--suppress-analytics", "pub", "get", "--offline"])
        .current_dir(directory)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn case(source: PathBuf, values: &[(&str, &str)]) -> Case {
    Case {
        plan: plan("dart", &source, None, values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    }
}

#[gpui_kit::test]
#[ignore = "fvm の Flutter 3.35.3 を使う"]
fn program(cx: &mut TestAppContext) {
    let text = format!("{ADD}void main(List<String> args) => print(add(1, args.length));\n");
    let (_temp, source) = package("main.dart", &text, "");
    let values = [("program", "main.dart"), ("args", "one 'and two'")];
    conforms(cx, case(source, &values));
}

#[gpui_kit::test]
#[ignore = "fvm の Flutter 3.35.3 と、pub のキャッシュの test を使う"]
fn test(cx: &mut TestAppContext) {
    // `import` は先頭に書くので、足し算を 3 行目に置くために同じ行にまとめる。
    let text = format!(
        "import 'package:test/test.dart'; {ADD}
void main() {{
  test('adds', () => expect(add(1, 2), 3));
  test('other', () => expect(add(5, 5), 10));
}}
"
    );
    let (_temp, source) = package("a_test.dart", &text, "dev_dependencies: {test: any}");
    get_dependencies(source.parent().unwrap(), "cache/dart-sdk/bin/dart");
    let values = [
        ("mode", "test"),
        ("tests", "a_test.dart"),
        ("args", "--name adds"),
    ];
    conforms(cx, case(source, &values));
}

#[gpui_kit::test]
#[ignore = "fvm の Flutter 3.35.3 を使う"]
fn flutter_test(cx: &mut TestAppContext) {
    let text = format!(
        "import 'package:flutter_test/flutter_test.dart'; {ADD}
void main() => test('adds', () => expect(add(1, 2), 3));
"
    );
    let dependencies = "dependencies: {flutter: {sdk: flutter}}
dev_dependencies: {flutter_test: {sdk: flutter}}";
    let (_temp, source) = package("a_test.dart", &text, dependencies);
    get_dependencies(source.parent().unwrap(), "flutter");
    let values = [("mode", "test"), ("tests", "a_test.dart")];
    conforms(cx, case(source, &values));
}

#[gpui_kit::test]
#[ignore = "fvm の Flutter 3.35.3 を使う"]
fn flutter_app(cx: &mut TestAppContext) {
    let text = format!(
        "import 'package:flutter/widgets.dart'; {ADD}
void main() {{
  add(1, 2);
  runApp(const SizedBox());
}}
"
    );
    let dependencies = "dependencies: {flutter: {sdk: flutter}}";
    let (_temp, source) = package("app.dart", &text, dependencies);
    get_dependencies(source.parent().unwrap(), "flutter");
    let values = [
        ("mode", "flutter"),
        ("target", "app.dart"),
        ("device", "flutter-tester"),
    ];
    conforms(cx, case(source, &values));
}

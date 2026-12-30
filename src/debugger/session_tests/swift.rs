use std::fs;
use std::path::PathBuf;

use gpui_kit::TestAppContext;

use super::c::failure;
use super::{Case, conforms, plan};

const SOURCE: &str = "@inline(never)
func add(_ a: Int, _ b: Int) -> Int {
    let sum = a + b
    return sum
}
print(add(1, 2))
";

/// `path: "."` のターゲットは、`.` で始まるディレクトリ（一時ディレクトリの名前）に置くと、
/// ソースを見つけられない。
fn project(text: &str) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().canonicalize().unwrap().join("package");
    fs::create_dir(&package).unwrap();
    let source = package.join("main.swift");
    fs::write(&source, text).unwrap();
    (temp, source)
}

/// `targets` のあるパッケージの `Package.swift`。
fn manifest(targets: &str) -> String {
    format!(
        "// swift-tools-version:5.9
import PackageDescription
let package = Package(name: \"sample\", targets: [{targets}])
"
    )
}

const APP: &str = r#".executableTarget(name: "app", path: ".", sources: ["main.swift"])"#;

#[gpui_kit::test]
#[ignore = "Xcode の swift と lldb-dap を使う"]
fn package(cx: &mut TestAppContext) {
    let (_temp, source) = project(SOURCE);
    fs::write(source.with_file_name("Package.swift"), manifest(APP)).unwrap();
    let case = Case {
        plan: plan("swift", &source, None, &[]),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

#[test]
#[ignore = "Xcode の swift を使う"]
fn failures_tell_what_to_fix() {
    let (_temp, source) = project("let x: Int = \"a\"\n");
    let error = failure("swift", &source, &[]);
    assert!(error.contains("Could not find Package.swift"), "{error}");

    let path = source.with_file_name("Package.swift");
    fs::write(&path, manifest(APP)).unwrap();
    let error = failure("swift", &source, &[]);
    assert!(error.contains("main.swift:1:14"), "{error}");
    assert!(!error.contains("-frontend"), "{error}");
    let error = failure("swift", &source, &[("product", "nope")]);
    assert!(error.contains("「nope」"), "{error}");

    let tool = source.with_file_name("tool");
    fs::create_dir(&tool).unwrap();
    fs::write(tool.join("main.swift"), "print(1)\n").unwrap();
    let two = format!("{APP}, .executableTarget(name: \"tool\", path: \"tool\")");
    fs::write(&path, manifest(&two)).unwrap();
    let error = failure("swift", &source, &[]);
    assert!(error.contains("app") && error.contains("tool"), "{error}");

    let missing = manifest(".executableTarget(name: \"gone\")");
    fs::write(&path, missing).unwrap();
    let error = failure("swift", &source, &[]);
    assert!(error.contains("gone"), "{error}");
}

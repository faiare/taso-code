use std::fs;

use gpui_kit::TestAppContext;

use super::{Case, conforms, plan, project};

#[gpui_kit::test]
#[ignore = "Cargo と Xcode の lldb-dap を使う"]
fn program(cx: &mut TestAppContext) {
    let (temp, source) = project(
        "main.rs",
        r#"#[inline(never)]
fn add(a: i32, b: i32) -> i32 {
    let sum = a + b;
    std::hint::black_box(sum)
}
fn main() {
    println!("{}", add(1, 2));
}
"#,
    );
    let manifest = r#"[package]
name = "sample"
version = "0.1.0"
edition = "2024"
[[bin]]
name = "sample"
path = "main.rs"
[workspace]
"#;
    fs::write(temp.path().join("Cargo.toml"), manifest).unwrap();
    let case = Case {
        plan: plan("rust", &source, None, &[]),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

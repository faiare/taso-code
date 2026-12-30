use std::fs;
use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};

use gpui_kit::TestAppContext;

use super::{Case, conforms, plan, project};

const JAVASCRIPT: &str = "
function add(a, b) {
  const sum = a + b;
  return sum;
}
console.log(add(1, 2));
";
pub(super) const JS_DEBUG: Option<&str> = Some("js-debug/files");

#[gpui_kit::test]
#[ignore = "js-debug と Node.js を使う"]
fn file(cx: &mut TestAppContext) {
    let typed = JAVASCRIPT.replace("(a, b)", "(a: number, b: number)");
    let (_temp, source) = project("main.ts", &typed);
    let case = Case {
        plan: plan("node", &source, JS_DEBUG, &[("program", "main.ts")]),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

#[gpui_kit::test]
#[ignore = "js-debug と Node.js を使う"]
fn command(cx: &mut TestAppContext) {
    let (temp, source) = project("main.js", JAVASCRIPT);
    let manifest = r#"{"scripts": {"dev": "node ./main.js"}}"#;
    fs::write(temp.path().join("package.json"), manifest).unwrap();
    let values = [("mode", "command"), ("command", "npm run dev")];
    let case = Case {
        plan: plan("node", &source, JS_DEBUG, &values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

/// つないだだけのプログラムは、止めている間に終えても、最後まで動く。
#[gpui_kit::test]
#[ignore = "js-debug と Node.js を使う"]
fn attached(cx: &mut TestAppContext) {
    let looping = JAVASCRIPT.replace(
        "console.log(add(1, 2));",
        "let left = 40;
const timer = setInterval(() => {
  add(1, 2);
  if (--left === 0) clearInterval(timer);
}, 50);",
    );
    let (_temp, source) = project("main.js", &looping);
    let mut child = Command::new("node")
        .arg("--inspect=127.0.0.1:0")
        .arg(&source)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let port = line.split("127.0.0.1:").nth(1).unwrap();
    let port = port.split('/').next().unwrap();
    let case = Case {
        plan: plan(
            "node",
            &source,
            JS_DEBUG,
            &[("mode", "attach"), ("port", port)],
        ),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
    assert!(child.wait().unwrap().success());
}

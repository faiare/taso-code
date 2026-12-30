use std::fs;

use gpui_kit::TestAppContext;

use super::{Case, conforms, plan, project};

const JAVASCRIPT: &str = "
function add(a, b) {
  const sum = a + b;
  return sum;
}
console.log(add(1, 2));
";
const JS_DEBUG: Option<&str> = Some("js-debug/files");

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

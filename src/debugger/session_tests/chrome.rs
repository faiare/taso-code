use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::TestAppContext;
use serde_json::json;

use super::{Case, conforms, plan, processes, project};

const JS_DEBUG: Option<&str> = Some("js-debug/files");
const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

/// `add` を呼ぶページを、`script` の名前のスクリプトとあわせて配る。
fn serve(script: &str, text: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let path = format!("/{script}");
    let page = format!("<!doctype html><script src=\"{path}\"></script>");
    let text = text.to_owned();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let request = lines.next().and_then(Result::ok).unwrap_or_default();
            // 読み残したまま閉じると、答えが届く前に切れることがある。
            while matches!(lines.next(), Some(Ok(line)) if !line.is_empty()) {}
            let (status, kind, body) = match request.split(' ').nth(1) {
                Some("/") => ("200 OK", "text/html", &*page),
                Some(asked) if asked == path => ("200 OK", "text/javascript", &*text),
                _ => ("404 Not Found", "text/plain", ""),
            };
            let length = body.len();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
            )
            .ok();
        }
    });
    url
}

/// 開いた Chrome だけが閉じることも、`conforms` がプロファイルの場所で確かめる。
#[gpui_kit::test]
#[ignore = "js-debug・Node.js・Chrome を使う"]
fn launch(cx: &mut TestAppContext) {
    let script = "
function add(a, b) {
  const sum = a + b;
  return sum;
}
add(1, 2);
";
    let (_temp, source) = project("main.js", script);
    let url = serve("main.js", script);
    let mut plan = plan("chrome", &source, JS_DEBUG, &[("url", &url)]);
    let profile = source.parent().unwrap().join("profile");
    plan.arguments["runtimeArgs"] = json!(["--headless=new"]);
    plan.arguments["userDataDir"] = json!(profile);
    let case = Case {
        plan,
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
}

/// テストが失敗しても、開いた Chrome を残さない。
struct Browser(Child);

impl Drop for Browser {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn open(profile: &Path, url: &str) -> (Browser, String) {
    let browser = Command::new(CHROME)
        .args(["--headless=new", "--remote-debugging-port=0"])
        .args(["--no-first-run", "--use-mock-keychain"])
        .arg(format!("--user-data-dir={}", profile.display()))
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let browser = Browser(browser);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        // 1 行目に、選んだポートが書かれる。
        let text = fs::read_to_string(profile.join("DevToolsActivePort")).unwrap_or_default();
        if let Some((port, _)) = text.split_once('\n') {
            return (browser, port.to_owned());
        }
        assert!(Instant::now() < deadline, "Chrome が待ち受けを始めない");
        thread::sleep(Duration::from_millis(20));
    }
}

/// TypeScript の行で止まり、終えても、つないだ Chrome は閉じない。
#[gpui_kit::test]
#[ignore = "js-debug・Node.js・Chrome を使う"]
fn attach(cx: &mut TestAppContext) {
    let (_temp, source) = project(
        "main.ts",
        "type Value = number;
function add(a: Value, b: Value): Value {
  const sum: Value = a + b;
  return sum;
}
setInterval(() => add(1, 2), 100);
",
    );
    // 上のものを、行をずらして変換した結果。
    let map =
        r#"{"version":3,"sources":["main.ts"],"names":[],"mappings":"AACA;EACE;EACA;AACF;AACA"}"#;
    let map = map.replace('"', "%22");
    let script = format!(
        "function add(a, b) {{
  const sum = a + b;
  return sum;
}}
setInterval(() => add(1, 2), 100);
//# sourceMappingURL=data:application/json,{map}
"
    );
    let url = serve("main.js", &script);
    let temp = tempfile::tempdir().unwrap();
    let profile: PathBuf = temp.path().canonicalize().unwrap().join("profile");
    let (mut browser, port) = open(&profile, &url);
    let values = [("mode", "attach"), ("port", &*port)];
    let case = Case {
        plan: plan("chrome", &source, JS_DEBUG, &values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    };
    conforms(cx, case);
    assert!(browser.0.try_wait().unwrap().is_none());
    assert_ne!(processes(profile.to_str().unwrap()), Vec::<String>::new());
}

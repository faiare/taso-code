//! Ruby（`debug` gem の `rdbg` を使う）。
//!
//! `rdbg` は、プログラムの中でポートを開いて DAP を話す。プログラムの出力や環境変数は DAP で扱わない
//! ので、起動するときは、間に [`BRIDGE`] を置く。動いているものには、じかにつなぐ。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};

use super::{Field, Input, Language, Setup, Suggestion, Text, argument};
use crate::child_process::ProcessGroup;
use crate::debugger::process::{AdapterCommand, AdapterSource, Transport};
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::{tr, tr_format};
use crate::lsp::ruby;
use crate::lsp::servers::find_executable;
use crate::run_configurations::detection::{Candidate, Place};

pub struct Ruby;

/// `rdbg` を起動してつなぎ、標準入出力との間で DAP を取り次ぐスクリプト。じかにつなぐと足りない、
/// `rdbg` の次の動きを補う。
///
/// - 出力: プログラムが書いたものを、DAP の `output` にせず、自分の標準出力と標準エラーに流す。
///   それを `output` にし、終わり（`terminated`）は、残りを読み終えてから伝える（プログラムが終わる
///   ときは、`terminated` の前に切れることもある）。止まっている間にも見えるよう、ためこませない
///   （`$stdout.sync`）。出力は端末に出る、という最初の案内（`Ruby REPL:`）は、当てはまらないので除く。
/// - 環境変数: `launch` で受け取らない。引数に書くと `ps` で見えるので、`launch` から取り出して渡す。
/// - つなぐ時期: ポートを書いてすぐは、まだ止まっておらず、そこでつなぐと、枠のない行と、利用者のもの
///   でない停止が届く。待っていると書いてからつなぐ。
///
/// デバッガーが始まらなければ、`launch` に失敗を答える。答えより先に、切れたことが伝わらないよう、
/// 切断を頼まれてから終わる。
const BRIDGE: &str = r#"
require "json"
require "open3"
require "socket"

LOCK = Mutex.new

def receive(io)
  length = io.gets("\r\n\r\n")&.slice(/Content-Length: (\d+)/, 1)
  length && JSON.parse(io.read(length.to_i))
end

def deliver(io, message)
  body = JSON.generate(message)
  LOCK.synchronize { io.write("Content-Length: #{body.bytesize}\r\n\r\n#{body}") }
end

def tell(message)
  deliver($stdout, message)
end

def answer(request, **rest)
  tell(type: "response", request_seq: request["seq"], command: request["command"], **rest)
end

[$stdin, $stdout].each(&:binmode)
$stdout.sync = true
start = receive($stdin)
answer(start, success: true, body: {
  supportsConfigurationDoneRequest: true, supportsConditionalBreakpoints: true
})
launch = receive($stdin)
exit unless launch && launch["command"] == "launch"
arguments = launch["arguments"]

input, output, errors, program = Open3.popen3(arguments["env"], *arguments["command"])
input.close
ready = Queue.new
readers = { "stdout" => output, "stderr" => errors }.map do |category, io|
  Thread.new do
    port = nil
    io.set_encoding("UTF-8")
    io.each_line("\n", 8192) do |line|
      line = line.scrub
      if category == "stderr" && line.start_with?("DEBUGGER: ")
        port ||= line[/127\.0\.0\.1:(\d+)/, 1]
        ready << port if line.include?("wait for debugger connection")
      else
        tell(type: "event", event: "output", body: { category: category, output: line })
      end
    end
  end
end
Thread.new { program.join; ready << nil }
finish = -> { readers.each { |reader| reader.join(1) } }

unless (port = ready.pop)
  finish.call
  answer(launch, success: false, message: arguments["ended"])
  receive($stdin)
  exit
end
debugger = TCPSocket.new("127.0.0.1", port)
debugger.setsockopt(Socket::IPPROTO_TCP, Socket::TCP_NODELAY, 1)
deliver(debugger, start)
scripts = ["$stdout.sync = true"]
deliver(debugger, launch.merge("arguments" => { localfs: true, rdbgInitialScripts: scripts }))
Thread.new do
  while (request = receive($stdin))
    deliver(debugger, request)
  end
  exit
end
begin
  while (message = receive(debugger)) && message["event"] != "terminated"
    is_welcome = message["event"] == "output" && message["body"]["output"].start_with?("Ruby REPL: ")
    tell(message) unless message["command"] == "initialize" || is_welcome
  end
rescue SystemCallError
end
program.join
finish.call
tell(type: "event", event: "terminated")
"#;

/// `debug` の README の例にあるポート。
const RDBG_PORT: u16 = 12345;

const PROGRAM: Field = Field {
    key: "program",
    label: || tr!("ファイル", "File", "파일"),
    hint: None,
    placeholder: || "main.rb",
    input: Input::Line,
    when: Some(("mode", &["file"])),
};

static FIELDS: &[Field] = &[
    Field {
        key: "mode",
        label: || tr!("動かすもの", "Run", "실행 대상"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("file", || tr!("ファイル", "File", "파일")),
            ("command", || tr!("コマンド", "Command", "명령")),
            ("attach", || {
                tr!(
                    "動いているプロセスにつなぐ",
                    "Attach to a running process",
                    "실행 중인 프로세스에 연결"
                )
            }),
        ]),
        when: None,
    },
    PROGRAM,
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: None,
        placeholder: || "",
        input: Input::Line,
        when: Some(("mode", &["file"])),
    },
    Field {
        key: "command",
        label: || tr!("コマンド", "Command", "명령"),
        hint: Some(|| {
            tr!(
                "Rails のサーバーやテストなど、Ruby で動くもの。",
                "Anything that runs on Ruby, such as a Rails server or tests.",
                "Rails 서버나 테스트처럼 Ruby로 실행되는 명령."
            )
        }),
        placeholder: || "bin/rails server",
        input: Input::Line,
        when: Some(("mode", &["command"])),
    },
    Field {
        key: "port",
        label: || tr!("ポート", "Port", "포트"),
        hint: Some(|| {
            tr!(
                "rdbg --open --port で動かしたプロセスのポート。コンテナなら、手元に公開したポート。",
                "The port of a process started with rdbg --open --port. For containers, the published port.",
                "rdbg --open --port로 실행한 프로세스의 포트. 컨테이너라면 로컬에 공개한 포트."
            )
        }),
        placeholder: || "12345",
        input: Input::Line,
        when: Some(("mode", &["attach"])),
    },
    Field {
        key: "mappings",
        label: || tr!("パスの対応", "Path mappings", "경로 매핑"),
        hint: Some(|| {
            tr!(
                "Docker など、Ruby から見たパスが違うとき。1 行に 1 つ、Ruby から見たパス=手元のパス。",
                "For Docker and similar. One per line: path as Ruby sees it=local path.",
                "Docker처럼 Ruby에서 본 경로가 다를 때. 한 줄에 하나씩, Ruby에서 본 경로=로컬 경로."
            )
        }),
        placeholder: || "/app=.",
        input: Input::Lines,
        when: Some(("mode", &["attach"])),
    },
];

impl Language for Ruby {
    fn id(&self) -> &'static str {
        "ruby"
    }

    fn name(&self) -> Text {
        || "Ruby"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["ruby"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        let mut found = Vec::new();
        let mut add = |name, command| {
            let values = [("mode", "command"), ("command", command)];
            found.push(Suggestion::new(place.named(name), &values));
        };
        if place.has("bin") && place.path.join("bin/rails").is_file() {
            add("Rails", "bin/rails server");
        }
        if place.has(".rspec") || place.path.join("spec/spec_helper.rb").is_file() {
            let is_bundled = GEMFILES.iter().any(|(gemfile, _)| place.has(gemfile));
            let command = if is_bundled {
                "bundle exec rspec"
            } else {
                "rspec"
            };
            add("RSpec", command);
        }
        found
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        if setup.choice("mode", "file") == "attach" {
            attach(setup)
        } else {
            launch(setup)
        }
    }
}

fn launch(setup: &Setup) -> Result<Plan> {
    let mut target = Vec::new();
    if setup.choice("mode", "file") == "command" {
        let words = setup.words("command")?;
        if words.is_empty() {
            bail!(tr!(
                "コマンドを入れてください",
                "Enter a command",
                "명령을 입력하세요"
            ));
        }
        target.extend(["-c".to_owned(), "--".to_owned()]);
        target.extend(words);
    } else {
        let program = setup.required_path(&PROGRAM)?;
        if !program.is_file() {
            let program = program.display();
            bail!(tr_format!(
                "{program} がありません",
                "{program} does not exist",
                "{program}이(가) 없습니다"
            ));
        }
        target.extend(["--".to_owned(), argument(&program)?]);
        target.extend(setup.words("args")?);
    }
    // 言語サーバーと同じ Ruby を使う。
    let search_path = ruby::search_path(&setup.search_path, crate::app_data::home_dir().as_deref());
    let ruby = find(&search_path, "ruby")?;
    let mut command = rdbg(setup, &ruby, &search_path)?;
    command.extend(["--open", "--host", "127.0.0.1", "--port", "0"].map(str::to_owned));
    command.extend(target);
    let mut environment = setup.environment();
    // Spring を使うと、アプリは切り離された別のプロセスで動き、止めることも終えることもできない。
    environment["DISABLE_SPRING"] = "1".into();
    Ok(Plan {
        adapter: AdapterSource::Start(AdapterCommand {
            program: ruby,
            args: ["--disable=gems", "-e", BRIDGE].map(str::to_owned).into(),
            directory: setup.directory.clone(),
            search_path,
            transport: Transport::Stdio,
        }),
        adapter_id: "rdbg".into(),
        request: StartRequest::Launch,
        arguments: json!({
            "command": command,
            "env": environment,
            "ended": tr!(
                "デバッガーが始まる前に、プログラムが終わりました。出力を確かめてください。\
                 コマンドを動かすなら、Ruby で動くものを指定してください。",
                "The program ended before the debugger started. Check its output. \
                 If you are running a command, it must run on Ruby.",
                "디버거가 시작되기 전에 프로그램이 종료되었습니다. 출력을 확인하세요. \
                 명령을 실행한다면 Ruby로 실행되는 것을 지정하세요."
            ),
        }),
        passing_stops: &[],
    })
}

/// `nonstop` は送らない。動いているプログラムでは、最初のブレークポイントを通り過ぎてしまう。
fn attach(setup: &Setup) -> Result<Plan> {
    let port = setup.port(RDBG_PORT)?;
    let mappings: Vec<String> = setup
        .mappings()?
        .into_iter()
        .map(|(remote, local)| format!("{remote}:{local}"))
        .collect();
    let paths: Value = if mappings.is_empty() {
        json!({ "localfs": true })
    } else {
        json!({ "localfsMap": mappings.join(",") })
    };
    Ok(Plan {
        adapter: AdapterSource::Running { port },
        adapter_id: "rdbg".into(),
        request: StartRequest::Attach,
        arguments: paths,
        passing_stops: &[],
    })
}

fn find(search_path: &[PathBuf], name: &str) -> Result<PathBuf> {
    find_executable(name, search_path).with_context(|| {
        tr_format!(
            "{name} が見つかりません。設定の「ツールを探すディレクトリ」で場所を足せます。",
            "{name} was not found. You can add its location under tool directories in Settings.",
            "{name}을(를) 찾을 수 없습니다. 설정의 도구 검색 디렉터리에 위치를 추가할 수 있습니다."
        )
    })
}

/// `rdbg` を動かすコマンド。プロジェクトの gem にあれば、それを使う。
fn rdbg(setup: &Setup, ruby: &Path, search_path: &[PathBuf]) -> Result<Vec<String>> {
    if is_locked(&setup.directory) {
        let bundle = argument(&find(search_path, "bundle")?)?;
        return Ok(vec![bundle, "exec".into(), "rdbg".into()]);
    }
    if lacks_debug(setup, ruby, search_path) {
        let ruby = ruby.display();
        return Err(anyhow!(tr_format!(
            "{ruby} に debug が入っていません。Gemfile に gem \"debug\" を足して bundle install を実行するか、gem install debug で入れてください。",
            "The debug gem is not installed for {ruby}. Add gem \"debug\" to your Gemfile and run bundle install, or run gem install debug.",
            "{ruby}에 debug가 설치되어 있지 않습니다. Gemfile에 gem \"debug\"를 추가하고 bundle install을 실행하거나 gem install debug로 설치하세요."
        )));
    }
    // gem のコマンドの置き場所は、`ruby` の隣とは限らない（Homebrew など）ので、Ruby に探させる。
    let load = r#"load Gem.activate_bin_path("debug", "rdbg")"#;
    Ok(vec![argument(ruby)?, "-e".into(), load.into(), "--".into()])
}

/// Bundler の設定と、その版を固定したファイル。
const GEMFILES: [(&str, &str); 2] = [("Gemfile", "Gemfile.lock"), ("gems.rb", "gems.locked")];

/// `directory` から上の、いちばん近い `Gemfile` の gem に `debug` があるか。
fn is_locked(directory: &Path) -> bool {
    directory
        .ancestors()
        .flat_map(|dir| GEMFILES.map(|(gemfile, lock)| (dir.join(gemfile), dir.join(lock))))
        .find(|(gemfile, _)| gemfile.is_file())
        .and_then(|(_, lock)| fs::read_to_string(lock).ok())
        // 入る gem は 4 つの空白で、それぞれの依存は 6 つの空白で字下げする。
        .is_some_and(|lock| lock.lines().any(|line| line.starts_with("    debug (")))
}

/// `ruby` に `debug` が入っていないと分かったか。答えを得られなければ、動かしてみて理由を出す。
fn lacks_debug(setup: &Setup, ruby: &Path, search_path: &[PathBuf]) -> bool {
    const ASK: &str = r#"print Gem::Specification.find_all_by_name("debug").any?"#;
    let Ok(path) = std::env::join_paths(search_path) else {
        return false;
    };
    ProcessGroup::output(
        Command::new(ruby)
            .args(["-e", ASK])
            .env("PATH", path)
            .current_dir(&setup.directory),
    )
    .is_ok_and(|output| output.stdout == b"false")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use serde_json::json;

    use super::{Ruby, find, is_locked, rdbg};
    use crate::debugger::adapters::{Language as _, Setup};
    use crate::exclusions::ExcludedDirs;
    use crate::run_configurations::detection::detect;

    const LOCK: &str = "GEM\n  specs:\n    debug (1.11.1)\n      irb (~> 1.10)\n";

    fn setup(directory: &Path, values: &[(&str, &str)]) -> Setup {
        Setup {
            directory: directory.into(),
            environment: Vec::new(),
            values: values
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            search_path: vec![directory.join("path")],
            installed: None,
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// `debug` があるかを尋ねると `answer` と答える、偽の Ruby。
    fn fake_ruby(path: &Path, answer: &str) {
        write(path, &format!("#!/bin/sh\nprintf {answer}\n"));
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_nearest_gemfile_decides_whether_bundler_runs_the_debugger() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("services/app");
        fs::create_dir_all(&app).unwrap();
        // `Gemfile` のないロックファイルは使わない。
        write(&temp.path().join("Gemfile.lock"), LOCK);
        assert!(!is_locked(&app));
        write(&temp.path().join("Gemfile"), "");
        assert!(is_locked(&app));
        // ほかの gem の依存や、名前の似た gem ではない。
        write(&app.join("gems.rb"), "");
        let others = "GEM\n  specs:\n    debug_inspector (1.2.0)\n      debug (>= 1)\n";
        write(&app.join("gems.locked"), others);
        assert!(!is_locked(&app));
    }

    #[test]
    fn the_debugger_comes_from_the_bundle_or_from_ruby() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let setup = setup(root, &[]);
        let path = &setup.search_path;
        fake_ruby(&root.join("path/ruby"), "false");
        let ruby = find(path, "ruby").unwrap();
        let error = rdbg(&setup, &ruby, path).unwrap_err().to_string();
        assert!(error.contains("gem install debug"), "{error}");
        // 答えを得られないときは、動かしてみて理由を出す。
        for answer in ["true", "unknown"] {
            fake_ruby(&ruby, answer);
            let command = rdbg(&setup, &ruby, path).unwrap();
            assert_eq!(command[0], ruby.to_str().unwrap());
        }

        write(&root.join("Gemfile"), "");
        write(&root.join("Gemfile.lock"), LOCK);
        let error = rdbg(&setup, &ruby, path).unwrap_err().to_string();
        assert!(error.contains("bundle"), "{error}");
        fake_ruby(&root.join("path/bundle"), "");
        let command = rdbg(&setup, &ruby, path).unwrap();
        assert_eq!(command[1..], ["exec", "rdbg"]);
    }

    #[test]
    fn problems_are_explained_before_starting() {
        let temp = tempfile::tempdir().unwrap();
        for (values, reason) in [
            (&[][..], "ファイル"),
            (&[("program", "none.rb")], "none.rb"),
            (&[("mode", "command")], "コマンド"),
            (&[("mode", "command"), ("command", "'rspec")], "引用符"),
            (&[("mode", "attach"), ("port", "x")], "ポート"),
            (&[("mode", "attach"), ("mappings", "/app")], "/app"),
        ] {
            let error = Ruby.prepare(&setup(temp.path(), values)).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn mapped_paths_are_written_for_rdbg() {
        let values = [("mode", "attach"), ("mappings", "/app=.\n/lib=/opt/lib")];
        let plan = Ruby.prepare(&setup(Path::new("/p"), &values)).unwrap();
        assert_eq!(
            plan.arguments,
            json!({ "localfsMap": "/app:/p,/lib:/opt/lib" })
        );
        let plan = Ruby.prepare(&setup(Path::new("/p"), &values[..1])).unwrap();
        assert_eq!(plan.arguments, json!({ "localfs": true }));
    }

    #[test]
    fn rails_and_rspec_are_suggested() {
        let temp = tempfile::tempdir().unwrap();
        for file in [
            "bin/rails",
            "Gemfile",
            ".rspec",
            "gem/spec/spec_helper.rb",
            "other/Gemfile",
        ] {
            write(&temp.path().join(file), "");
        }
        let found: Vec<_> = detect(temp.path(), &ExcludedDirs::default())
            .debug
            .into_iter()
            .filter(|candidate| candidate.target.language == "ruby")
            .map(|candidate| {
                let command = candidate.target.values["command"].clone();
                (candidate.name, candidate.directory, command)
            })
            .collect();
        let expected = [
            ("Rails", "", "bin/rails server"),
            ("RSpec", "", "bundle exec rspec"),
            ("RSpec (gem)", "gem", "rspec"),
        ];
        let expected = expected
            .map(|(name, directory, command)| (name.into(), directory.into(), command.into()));
        assert_eq!(found, expected);
    }
}

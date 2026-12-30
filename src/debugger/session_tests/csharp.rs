use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui_kit::TestAppContext;

use super::{Case, conforms, plan, project, search_path, tools};
use crate::debugger::adapters::{self, Setup};
use crate::test_wait::wait_until;

const CSHARP: &str = "class Program {
static int Add(int a, int b) {
    var sum = a + b;
    return sum;
}
static void Main(string[] args) { System.Console.WriteLine(Add(1, 2)); }
}
";
const NETCOREDBG: Option<&str> = Some("netcoredbg/files");

fn manifest(properties: &str) -> String {
    format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup>{properties}</PropertyGroup></Project>"
    )
}

fn program(properties: &str, text: &str) -> (tempfile::TempDir, PathBuf) {
    let (temp, source) = project("Program.cs", text);
    let properties = format!("<OutputType>Exe</OutputType>{properties}");
    fs::write(temp.path().join("sample.csproj"), manifest(&properties)).unwrap();
    (temp, source)
}

fn case(source: PathBuf, values: &[(&str, &str)]) -> Case {
    Case {
        plan: plan("csharp", &source, NETCOREDBG, values),
        source,
        argument: ("a", "1"),
        sum: ("sum", "3"),
        after_start: None,
    }
}

/// 引数・環境変数・作業ディレクトリが合わなければ、足す前に終わるプログラム。
fn checked() -> String {
    CSHARP.replace(
        "{ System.Console",
        "{ if (args.Length != 1 || args[0] != \"x y\"
        || System.Environment.GetEnvironmentVariable(\"TASO_TEST\") != \"1\"
        || !System.IO.File.Exists(\"Program.cs\")) return;
    System.Console",
    )
}

/// 対象のフレームワークを絞り、`net10.0` で動かす。
#[gpui_kit::test]
#[ignore = "netcoredbg と .NET の SDK を使う"]
fn on_dotnet_10(cx: &mut TestAppContext) {
    let frameworks = "<TargetFrameworks>net10.0;net11.0</TargetFrameworks>";
    let (_temp, source) = program(frameworks, &checked());
    let values = [
        ("project", "sample.csproj"),
        ("build-args", "-f net10.0"),
        ("args", "'x y'"),
    ];
    let case = case(source, &values);
    let started = case.plan.arguments["program"].as_str().unwrap();
    assert!(started.contains("/net10.0/"), "{started}");
    conforms(cx, case);
}

/// 実行ファイルを作らないプロジェクトを、`dotnet` で動かす。
#[gpui_kit::test]
#[ignore = "netcoredbg と .NET の SDK を使う"]
fn on_dotnet_11_without_an_executable(cx: &mut TestAppContext) {
    let properties = "<TargetFramework>net11.0</TargetFramework><UseAppHost>false</UseAppHost>";
    let (_temp, source) = program(properties, &checked());
    conforms(cx, case(source, &[("args", "'x y'")]));
}

/// つないで、止めている間に終えても、プログラムは最後まで動く。
#[gpui_kit::test]
#[ignore = "netcoredbg と .NET の SDK を使う"]
fn attached(cx: &mut TestAppContext) {
    let looping = CSHARP.replace(
        "System.Console.WriteLine(Add(1, 2));",
        "while (!System.IO.File.Exists(args[0])) { Add(1, 2); System.Threading.Thread.Sleep(50); }
    System.IO.File.WriteAllText(args[1], \"\");",
    );
    let (_temp, source) = program("<TargetFramework>net11.0</TargetFramework>", &looping);
    let built = plan("csharp", &source, NETCOREDBG, &[]);
    // `conforms` は、ソースのあるディレクトリの名前を持つプロセスが残らないことを確かめるので、
    // つなぐプログラムは別の所で動かす。
    let elsewhere = tempfile::tempdir().unwrap();
    let output = Path::new(built.arguments["program"].as_str().unwrap());
    for entry in fs::read_dir(output.parent().unwrap()).unwrap().flatten() {
        fs::copy(entry.path(), elsewhere.path().join(entry.file_name())).unwrap();
    }
    let (finish, done) = (
        elsewhere.path().join("finish"),
        elsewhere.path().join("done"),
    );
    let mut running = Command::new(elsewhere.path().join("sample"))
        .args([&finish, &done])
        .env(
            "DOTNET_ROOT",
            built.arguments["env"]["DOTNET_ROOT"].as_str().unwrap(),
        )
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let pipe = format!("clr-debug-pipe-{}-", running.id());
    wait_until(cx, |_| {
        fs::read_dir(std::env::temp_dir())
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with(&pipe))
    });
    let process = running.id().to_string();
    conforms(
        cx,
        case(source, &[("mode", "attach"), ("process", &process)]),
    );
    assert!(running.try_wait().unwrap().is_none());
    fs::write(&finish, "").unwrap();
    wait_until(cx, |_| done.exists());
    assert!(running.wait().unwrap().success());
}

/// 始められない理由。
fn refused(directory: &Path, values: &[(&str, &str)], search_path: Vec<PathBuf>) -> String {
    let setup = Setup {
        directory: directory.to_path_buf(),
        environment: Vec::new(),
        values: values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        search_path,
        installed: Some(tools().join("netcoredbg/files")),
    };
    let plan = adapters::language("csharp").unwrap().prepare(&setup);
    plan.err().unwrap().to_string()
}

#[test]
#[ignore = "netcoredbg と .NET の SDK を使う"]
fn explains_why_it_cannot_start() {
    let one = "<TargetFramework>net11.0</TargetFramework>";
    let (broken, _) = program(one, "class A { static void Main() { missing(); } }");
    let (several, _) = program(
        "<TargetFrameworks>net10.0;net11.0</TargetFrameworks>",
        CSHARP,
    );
    let library = tempfile::tempdir().unwrap();
    fs::write(library.path().join("lib.csproj"), manifest(one)).unwrap();
    let empty = tempfile::tempdir().unwrap();
    let this = std::process::id().to_string();
    let attach = |process| vec![("mode", "attach"), ("process", process)];
    // ビルドが別々なので、同時に確かめる。
    std::thread::scope(|scope| {
        for (directory, values, reason) in [
            (&broken, vec![], "CS0103"),
            (&several, vec![], "net10.0;net11.0"),
            (&library, vec![], "動かせるプログラムではありません"),
            (&empty, vec![], "MSB1003"),
            (&empty, vec![("project", "none.csproj")], "MSB1009"),
            (&empty, attach(""), "「プロセス番号」"),
            (&empty, attach("-1"), "「プロセス番号」"),
            (&empty, attach("99999999"), "動いているか"),
            (&empty, attach(&this), ".NET のプログラムではありません"),
        ] {
            scope.spawn(move || {
                let message = refused(directory.path(), &values, search_path());
                assert!(message.contains(reason), "{values:?}: {message}");
            });
        }
    });
    let message = refused(empty.path(), &[], Vec::new());
    assert!(message.contains("dotnet が見つかりません"), "{message}");
}

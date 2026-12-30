//! C#（`dotnet build` でビルドして、netcoredbg でデバッグする）。

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use rustix::process::{Pid, test_kill_process};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Field, Input, Language, Setup, Suggestion, Text, argument, split_words};
use crate::child_process::ProcessGroup;
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::{tr, tr_format};
use crate::lsp::download::{Artifact, Digest, Fetch, Format, Source};
use crate::lsp::servers::find_executable;
use crate::run_configurations::detection::{Candidate, Place};

pub struct CSharp;

macro_rules! netcoredbg {
    ($file:literal, $format:expr, $sha256:literal) => {
        Artifact {
            name: || "netcoredbg",
            slug: "netcoredbg",
            version: "3.2.0-1092",
            source: Source::GitHub {
                repository: "Samsung/netcoredbg",
                file: $file,
            },
            megabytes: 10,
            purpose: || tr!("C# のデバッグ", "Debugging C#", "C# 디버깅"),
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/Samsung/netcoredbg/releases/download/3.2.0-1092/",
                    $file
                ),
                digest: Digest::Sha256($sha256),
                format: $format,
            },
            marker: ADAPTER,
        }
    };
}

const NETCOREDBG: &str = "netcoredbg";
const ADAPTER: &str = "netcoredbg/netcoredbg";

/// これより先は読まない、プロジェクトのファイルの大きさ。
const PROJECT_BYTES: u64 = 256 * 1024;

const PROCESS: Field = Field {
    key: "process",
    label: || tr!("プロセス番号", "Process ID", "프로세스 ID"),
    hint: Some(|| {
        tr!(
            "動いている .NET のプログラムの番号。pgrep -fl 名前 などで調べられます。",
            "The ID of a running .NET program. You can find it with, for example, pgrep -fl NAME.",
            "실행 중인 .NET 프로그램의 번호. pgrep -fl 이름 등으로 확인할 수 있습니다."
        )
    }),
    placeholder: || "12345",
    input: Input::Line,
    when: Some(("mode", &["attach"])),
};

static FIELDS: &[Field] = &[
    Field {
        key: "mode",
        label: || tr!("始め方", "Start", "시작 방법"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("project", || {
                tr!("プロジェクトを動かす", "Run a project", "프로젝트 실행")
            }),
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
    Field {
        key: "project",
        label: || tr!("プロジェクトのファイル", "Project file", "프로젝트 파일"),
        hint: Some(|| {
            tr!(
                "空なら、作業ディレクトリにある .csproj。",
                "Leave empty for the .csproj in the working directory.",
                "비워 두면 작업 디렉터리의 .csproj."
            )
        }),
        placeholder: || "src/App/App.csproj",
        input: Input::Line,
        when: Some(("mode", &["project"])),
    },
    Field {
        key: "build-args",
        label: || tr!("ビルドの引数", "Build arguments", "빌드 인수"),
        hint: Some(|| {
            tr!(
                "対象のフレームワークが複数あれば、-f net10.0 のように 1 つに絞ります。",
                "If there are several target frameworks, pick one, such as -f net10.0.",
                "대상 프레임워크가 여러 개면 -f net10.0처럼 하나를 고릅니다."
            )
        }),
        placeholder: || "-f net10.0",
        input: Input::Line,
        when: Some(("mode", &["project"])),
    },
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: None,
        placeholder: || "",
        input: Input::Line,
        when: Some(("mode", &["project"])),
    },
    PROCESS,
];

impl Language for CSharp {
    fn id(&self) -> &'static str {
        "csharp"
    }

    fn name(&self) -> Text {
        || "C#"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["csharp"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn artifact(&self, setup: &Setup) -> Option<&'static Artifact> {
        if own_netcoredbg(setup).is_some() {
            return None;
        }
        netcoredbg()
    }

    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        runnable_projects(place.path)
            .iter()
            .map(|file| {
                let name = file.strip_suffix(PROJECT_SUFFIX).unwrap_or(file);
                Suggestion::new(place.named(name), &[("project", file)])
            })
            .collect()
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let adapter = adapter(setup)?;
        let (request, arguments) = if setup.choice("mode", "project") == "attach" {
            let process = running_process(setup)?;
            (StartRequest::Attach, json!({ "processId": process }))
        } else {
            (StartRequest::Launch, launch(setup)?)
        };
        Ok(Plan {
            adapter: setup.adapter(
                adapter,
                vec!["--interpreter=vscode".into()],
                Transport::Stdio,
            ),
            adapter_id: "coreclr".into(),
            request,
            arguments,
            passing_stops: &[],
        })
    }
}

/// この OS・CPU 向けの netcoredbg。Intel の Mac 向けは、この版では配られていない。
fn netcoredbg() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = netcoredbg!(
        "netcoredbg-osx-arm64.zip",
        Format::Zip,
        "f4fa33b3ff874910cc184b4bb3b9c56d0abdf5c6521cee0b144d7c6e4a6e59ea"
    );
    static AARCH64_LINUX: Artifact = netcoredbg!(
        "netcoredbg-linux-arm64.tar.gz",
        Format::TarGz,
        "065ff49badec8a695dbea2de6ab6a330c774a191e426a217ab8cc05250627ccb"
    );
    static X86_64_LINUX: Artifact = netcoredbg!(
        "netcoredbg-linux-amd64.tar.gz",
        Format::TarGz,
        "080eb3b2d2152465f599d3b33d1ee6e747794e11cc0a3773ec689f5e5f2c5afa"
    );
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(&AARCH64_MACOS),
        ("linux", "aarch64") => Some(&AARCH64_LINUX),
        ("linux", "x86_64") => Some(&X86_64_LINUX),
        _ => None,
    }
}

/// 利用者の入れた netcoredbg。
fn own_netcoredbg(setup: &Setup) -> Option<PathBuf> {
    find_executable(NETCOREDBG, &setup.search_path)
}

fn adapter(setup: &Setup) -> Result<PathBuf> {
    match own_netcoredbg(setup) {
        Some(own) => Ok(own),
        None if netcoredbg().is_some() => setup.installed(ADAPTER),
        // 自分で入れれば使える。
        None => setup.program(NETCOREDBG),
    }
}

/// 動いている .NET のプログラムの番号。netcoredbg は、つなげない理由をエラーの番号でしか言わない
/// ので、先に確かめる。
fn running_process(setup: &Setup) -> Result<i32> {
    let written = setup.value(PROCESS.key).unwrap_or_default();
    let process = written.parse().ok().filter(|process| *process > 0);
    let process: i32 = process.context(tr!(
        "「プロセス番号」に、動いているプログラムの番号を入れてください",
        "Enter the ID of a running program in “Process ID”",
        "‘프로세스 ID’에 실행 중인 프로그램의 번호를 입력하세요"
    ))?;
    let running = Pid::from_raw(process).is_some_and(|pid| test_kill_process(pid).is_ok());
    if !running {
        bail!(tr_format!(
            "番号が {process} のプロセスに、つなげません。動いているか、自分で起動したものかを確かめてください。",
            "Couldn't attach to process {process}. Check that it is running and that you started it.",
            "프로세스 {process}에 연결할 수 없습니다. 실행 중인지, 직접 시작한 것인지 확인하세요."
        ));
    }
    if !accepts_debugger(process) {
        bail!(tr_format!(
            "番号が {process} のプロセスは、デバッグできる .NET のプログラムではありません。dotnet run で動かしたなら、そこから起動したプログラムの番号を入れてください。",
            "Process {process} isn't a .NET program that can be debugged. If you used dotnet run, enter the ID of the program it started.",
            "프로세스 {process}은(는) 디버그할 수 있는 .NET 프로그램이 아닙니다. dotnet run으로 실행했다면 거기서 시작된 프로그램의 번호를 입력하세요."
        ));
    }
    Ok(process)
}

/// .NET のランタイムは、デバッガーと話すためのパイプを一時ディレクトリに置く。
fn accepts_debugger(process: i32) -> bool {
    let prefix = format!("clr-debug-pipe-{process}-");
    let entries = fs::read_dir(std::env::temp_dir()).into_iter().flatten();
    entries
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
}

/// ビルドした結果のうち、動かすのに要るもの。`dotnet run` が使うのと同じ値。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Built {
    run_command: String,
    run_arguments: String,
    target_frameworks: String,
    /// ビルドに使った `dotnet` の実体。
    #[serde(rename = "DOTNET_HOST_PATH")]
    host: String,
}

/// ビルドして、`dotnet run` と同じように起動する引数を作る。
fn launch(setup: &Setup) -> Result<Value> {
    let mut args = setup.words("args")?;
    let dotnet = setup.program("dotnet")?;
    let built = build(setup, &dotnet)?;
    if built.run_command.is_empty() {
        let frameworks = built.target_frameworks;
        if frameworks.is_empty() {
            bail!(tr!(
                "このプロジェクトは、動かせるプログラムではありません。「プロジェクトのファイル」で、OutputType が Exe のものを指定してください。",
                "This project isn't a program that can be run. Set “Project file” to one whose OutputType is Exe.",
                "이 프로젝트는 실행할 수 있는 프로그램이 아닙니다. ‘프로젝트 파일’에 OutputType이 Exe인 것을 지정하세요."
            ));
        }
        bail!(tr_format!(
            "対象のフレームワークを 1 つに絞れません（{frameworks}）。「ビルドの引数」に -f net10.0 のように書いてください。",
            "There is more than one target framework ({frameworks}). Pick one in “Build arguments”, such as -f net10.0.",
            "대상 프레임워크가 둘 이상입니다({frameworks}). ‘빌드 인수’에 -f net10.0처럼 지정하세요."
        ));
    }
    let host = if built.host.is_empty() {
        dotnet
    } else {
        PathBuf::from(built.host)
    };
    // 実行ファイルを作らない設定なら、`dotnet exec` で動かすことになっている。
    let program = if built.run_command == "dotnet" {
        argument(&host)?
    } else {
        built.run_command
    };
    args.splice(0..0, split_words(&built.run_arguments)?);
    let mut environment = setup.environment();
    // 決まった場所にない .NET でも、作った実行ファイルがランタイムを見つけられるようにする。
    if environment.get("DOTNET_ROOT").is_none()
        && let Some(root) = host.parent()
    {
        environment["DOTNET_ROOT"] = argument(root)?.into();
    }
    Ok(json!({
        "program": program,
        "args": args,
        "cwd": argument(&setup.directory)?,
        "env": environment,
        // ライブラリの中には、ステップで入らない。
        "justMyCode": true,
    }))
}

fn build(setup: &Setup, dotnet: &Path) -> Result<Built> {
    let mut command = Command::new(dotnet);
    command.arg("build");
    if let Some(project) = setup.value("project") {
        command.arg(setup.directory.join(project));
    }
    command
        .args([
            // 値を尋ねるだけだと、ビルドしない。
            "-t:Build",
            "-getProperty:RunCommand,RunArguments,TargetFrameworks,DOTNET_HOST_PATH",
            // 後のビルドのために居残るプロセスを使わない。起動すると残り、利用者のビルドが
            // 使い始めた後に、プロセスグループごと止めてしまうこともある。
            "-nodeReuse:false",
            "-p:UseSharedCompilation=false",
        ])
        .args(setup.words("build-args")?)
        .current_dir(&setup.directory)
        .env("PATH", std::env::join_paths(&setup.search_path)?)
        .envs(setup.environment.iter().map(|(name, value)| (name, value)))
        .env("DOTNET_CLI_USE_MSBUILD_SERVER", "0");
    let output = ProcessGroup::output(&mut command)?;
    let text = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        // コンパイルのエラーは標準エラーに、プロジェクトが読めないなどのエラーは標準出力に出る。
        let errors = String::from_utf8_lossy(&output.stderr);
        let errors = [errors.trim(), text.trim()]
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or_default();
        bail!(tr_format!(
            "ビルドに失敗しました\n{errors}",
            "The build failed\n{errors}",
            "빌드에 실패했습니다\n{errors}"
        ));
    }
    properties(&text).with_context(|| {
        let text = text.trim();
        tr_format!(
            "ビルドの結果を読めません\n{text}",
            "Couldn't read the build result\n{text}",
            "빌드 결과를 읽을 수 없습니다\n{text}"
        )
    })
}

/// `-getProperty` の出力。前に、初めて使うときの案内などが出ることがある。
fn properties(output: &str) -> Option<Built> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Answer {
        properties: Built,
    }
    let start = if output.starts_with('{') {
        0
    } else {
        output.find("\n{")?
    };
    let answer: Answer = serde_json::from_str(&output[start..]).ok()?;
    Some(answer.properties)
}

const PROJECT_SUFFIX: &str = ".csproj";

/// `directory` の直下にある、動かせるプロジェクトのファイルの名前。
fn runnable_projects(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(PROJECT_SUFFIX))
        .filter(|name| {
            let path = directory.join(name);
            // 名前付きパイプなどは、開くと待たされる。
            if !path.is_file() {
                return false;
            }
            let mut text = Vec::new();
            File::open(path)
                .and_then(|file| file.take(PROJECT_BYTES).read_to_end(&mut text))
                .is_ok_and(|_| is_runnable(&String::from_utf8_lossy(&text)))
        })
        .collect();
    names.sort_unstable();
    names
}

/// プログラムになるプロジェクトか。`OutputType` を書くか、書かなくても `Exe` になる SDK を使うもの。
fn is_runnable(project: &str) -> bool {
    let project = without_comments(project);
    let output = project
        .split_once("<OutputType>")
        .and_then(|(_, rest)| rest.split_once('<'))
        .map(|(kind, _)| kind.trim());
    match output {
        Some(kind) => ["exe", "winexe"].contains(&&*kind.to_ascii_lowercase()),
        None => ["Microsoft.NET.Sdk.Web", "Microsoft.NET.Sdk.Worker"]
            .iter()
            .any(|sdk| {
                project.contains(&format!("\"{sdk}\"")) || project.contains(&format!("\"{sdk}/"))
            }),
    }
}

fn without_comments(text: &str) -> String {
    let mut parts = text.split("<!--");
    let mut kept = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        kept.push_str(part.split_once("-->").map_or("", |(_, after)| after));
    }
    kept
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::{CSharp, is_runnable, netcoredbg, properties};
    use crate::debugger::adapters::{Language as _, Setup};

    #[test]
    fn programs_are_told_from_libraries() {
        for (project, runnable) in [
            ("<OutputType>Exe</OutputType>", true),
            ("<OutputType> WinExe </OutputType>", true),
            ("<OutputType>Library</OutputType>", false),
            ("<!-- <OutputType>Exe</OutputType> -->", false),
            ("<Project Sdk=\"Microsoft.NET.Sdk\">", false),
            ("<Project Sdk=\"Microsoft.NET.Sdk.Web\">", true),
            ("<Project Sdk=\"Microsoft.NET.Sdk.Worker/10.0.0\">", true),
            (
                "<Project Sdk=\"Microsoft.NET.Sdk.Web\"><OutputType>Library</OutputType>",
                false,
            ),
        ] {
            assert_eq!(is_runnable(project), runnable, "{project}");
        }
    }

    #[test]
    fn reads_the_properties_after_other_output() {
        let json = r#"{
  "Properties": {
    "RunCommand": "/p/app",
    "RunArguments": "",
    "TargetFrameworks": "",
    "DOTNET_HOST_PATH": "/dotnet/dotnet"
  }
}"#;
        for output in [json.to_owned(), format!("Welcome {{to}} .NET\n{json}\n")] {
            let built = properties(&output).unwrap();
            assert_eq!(built.run_command, "/p/app");
            assert_eq!(built.host, "/dotnet/dotnet");
        }
        assert!(properties("Build succeeded.").is_none());
    }

    #[test]
    fn netcoredbg_is_downloaded_only_when_it_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let setup = Setup {
            directory: dir.path().to_path_buf(),
            environment: Vec::new(),
            values: [("mode".to_owned(), "attach".to_owned())].into(),
            search_path: vec![dir.path().to_path_buf()],
            installed: None,
        };
        let found = CSharp.artifact(&setup).map(|artifact| artifact.version);
        assert_eq!(found, netcoredbg().map(|artifact| artifact.version));
        let own = dir.path().join("netcoredbg");
        std::fs::write(&own, "").unwrap();
        std::fs::set_permissions(&own, PermissionsExt::from_mode(0o755)).unwrap();
        assert!(CSharp.artifact(&setup).is_none());
    }
}

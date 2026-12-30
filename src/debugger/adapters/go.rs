//! Go（Delve でビルドしてデバッグする。動いている Delve にもつなぐ）。

use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

use super::{Field, Input, Language, Setup, Suggestion, Text, argument};
use crate::child_process::ProcessGroup;
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::{tr, tr_format};
use crate::lsp::download::{Artifact, Digest, Fetch, Format, Source};
use crate::lsp::servers::find_executable;
use crate::run_configurations::detection::{Candidate, Place};

pub struct Go;

macro_rules! delve {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "Delve",
            slug: "delve",
            version: "1.28.0",
            source: Source::GitHub {
                repository: "go-delve/delve",
                file: concat!("dlv_1.28.0_", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || tr!("Go のデバッグ", "Debugging Go", "Go 디버깅"),
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/go-delve/delve/releases/download/v1.28.0/dlv_1.28.0_",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::TarGz,
            },
            marker: DLV,
        }
    };
}

const DLV: &str = "dlv";

/// 動いている Delve の、よく使われるポート。
const DELVE_PORT: u16 = 2345;

/// パッケージの宣言を探す、ファイルの先頭の大きさ。
const HEAD_BYTES: u64 = 64 * 1024;

static FIELDS: &[Field] = &[
    Field {
        key: "mode",
        label: || tr!("始め方", "Start", "시작 방법"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("launch", || {
                tr!("ビルドして動かす", "Build and run", "빌드하고 실행")
            }),
            ("attach", || {
                tr!(
                    "動いている Delve につなぐ",
                    "Attach to a running Delve",
                    "실행 중인 Delve에 연결"
                )
            }),
        ]),
        when: None,
    },
    Field {
        key: "build",
        label: || tr!("動かすもの", "Run", "실행 대상"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("run", || tr!("プログラム", "Program", "프로그램")),
            ("test", || tr!("テスト", "Tests", "테스트")),
        ]),
        when: Some(("mode", "launch")),
    },
    Field {
        key: "package",
        label: || tr!("パッケージ", "Package", "패키지"),
        hint: Some(|| {
            tr!(
                "作業ディレクトリから見た、パッケージのディレクトリ。空なら作業ディレクトリ。",
                "The package directory, relative to the working directory. Leave empty for the working directory.",
                "작업 디렉터리를 기준으로 한 패키지 디렉터리. 비워 두면 작업 디렉터리."
            )
        }),
        placeholder: || "./cmd/app",
        input: Input::Line,
        when: Some(("mode", "launch")),
    },
    Field {
        key: "build-flags",
        label: || tr!("ビルドのフラグ", "Build flags", "빌드 플래그"),
        hint: None,
        placeholder: || "-tags=dev",
        input: Input::Line,
        when: Some(("mode", "launch")),
    },
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: Some(|| {
            tr!(
                "テストを絞るときは -test.run=名前。",
                "To pick tests, use -test.run=NAME.",
                "테스트를 고르려면 -test.run=이름."
            )
        }),
        placeholder: || "",
        input: Input::Line,
        when: Some(("mode", "launch")),
    },
    Field {
        key: "port",
        label: || tr!("ポート", "Port", "포트"),
        hint: Some(|| {
            tr!(
                "dlv debug --headless --listen=:2345 などで動かした Delve のポート。",
                "The port of a Delve started with, for example, dlv debug --headless --listen=:2345.",
                "dlv debug --headless --listen=:2345 등으로 실행한 Delve의 포트."
            )
        }),
        placeholder: || "2345",
        input: Input::Line,
        when: Some(("mode", "attach")),
    },
    Field {
        key: "mappings",
        label: || tr!("パスの対応", "Path mappings", "경로 매핑"),
        hint: Some(|| {
            tr!(
                "Docker など、ビルドした所のパスが違うとき。1 行に 1 つ、ビルドした所のパス=手元のパス。",
                "For Docker and similar. One per line: path where it was built=local path.",
                "Docker처럼 빌드한 곳의 경로가 다를 때. 한 줄에 하나씩, 빌드한 곳의 경로=로컬 경로."
            )
        }),
        placeholder: || "/app=.",
        input: Input::Lines,
        when: Some(("mode", "attach")),
    },
];

impl Language for Go {
    fn id(&self) -> &'static str {
        "go"
    }

    fn name(&self) -> Text {
        || "Go"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["go"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn artifact(&self) -> Option<&'static Artifact> {
        static AARCH64_MACOS: Artifact = delve!(
            "darwin_arm64",
            21,
            "3c9ce93f1d0d265251a20da0e6ecb9f5a36c62e0866d2957ed835f1e08565c6f"
        );
        static X86_64_MACOS: Artifact = delve!(
            "darwin_amd64",
            24,
            "a3add32045c66384ae174107d6e07127bb2f1a314ed91f1543c183f1339235ec"
        );
        static AARCH64_LINUX: Artifact = delve!(
            "linux_arm64",
            21,
            "8d122bb7b517088bd8557b85effd92d54cb151cf42067fd5b6dcfa998470d18a"
        );
        static X86_64_LINUX: Artifact = delve!(
            "linux_amd64",
            24,
            "e73b870f10846ac04b96539f81a51f3ff7e55afd24b0488ee9ffc3d82d5dc420"
        );
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => Some(&AARCH64_MACOS),
            ("macos", "x86_64") => Some(&X86_64_MACOS),
            ("linux", "aarch64") => Some(&AARCH64_LINUX),
            ("linux", "x86_64") => Some(&X86_64_LINUX),
            _ => None,
        }
    }

    /// `main` のパッケージ。モジュールの直下と `cmd` の中のものは、`go run` と同じように、
    /// モジュールのディレクトリで動かす。
    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        let is_module = place.has("go.mod");
        let mut found = Vec::new();
        if (is_module || place.has("main.go"))
            && !is_command_of_module(place.path)
            && is_main_package(place.path)
        {
            found.push(Suggestion::new(place.named("go run"), &[]));
        }
        if is_module && place.has("cmd") {
            for name in directories(&place.path.join("cmd")) {
                if is_main_package(&place.path.join("cmd").join(&name)) {
                    let package = format!("./cmd/{name}");
                    let values = [("package", &*package)];
                    found.push(Suggestion::new(place.named(&name), &values));
                }
            }
        }
        found
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        if setup.choice("mode", "launch") == "attach" {
            return attach(setup);
        }
        let is_test = setup.choice("build", "run") == "test";
        let package = package(setup);
        let flags = setup.words("build-flags")?;
        check(setup, is_test, &package, &flags)?;
        let dlv = match find_executable(DLV, &setup.search_path) {
            Some(dlv) => dlv,
            None => setup.installed(DLV)?,
        };
        let mut arguments = json!({
            "mode": if is_test { "test" } else { "debug" },
            "program": package,
            "buildFlags": flags,
            "args": setup.words("args")?,
            "env": setup.environment(),
            // 既定では、作業ディレクトリに置かれる。終わると、Delve が消す。
            "output": argument(&binary())?,
            // プログラムの出力も、イベントで受け取る。
            "outputMode": "remote",
            "hideSystemGoroutines": true,
        });
        // テストは、`go test` と同じように、パッケージのディレクトリで動かす（Delve の既定）。
        if !is_test {
            arguments["cwd"] = argument(&setup.directory)?.into();
        }
        Ok(Plan {
            adapter: setup.adapter(
                dlv,
                vec!["dap".into(), "--listen=127.0.0.1:0".into()],
                Transport::Tcp,
            ),
            adapter_id: "go".into(),
            request: StartRequest::Launch,
            arguments,
        })
    }
}

/// 動いている Delve は、待ち受けている所でそのまま DAP を話すので、`nc` で中継する。
fn attach(setup: &Setup) -> Result<Plan> {
    let port = setup.port(DELVE_PORT)?;
    Ok(Plan {
        adapter: setup.adapter(
            setup.program("nc")?,
            vec!["-v".into(), "127.0.0.1".into(), port.to_string()],
            Transport::Stdio,
        ),
        adapter_id: "go".into(),
        request: StartRequest::Attach,
        arguments: json!({
            "mode": "remote",
            "substitutePath": mappings(setup)?,
            "hideSystemGoroutines": true,
        }),
    })
}

/// `cmd/app` と書いても、標準ライブラリの名前でなく、作業ディレクトリの中として読ませる。
fn package(setup: &Setup) -> String {
    let package = setup.value("package").unwrap_or(".");
    if package.starts_with(['.', '/']) || !setup.directory.join(package).exists() {
        package.to_owned()
    } else {
        format!("./{package}")
    }
}

/// 動かせるパッケージで、ビルドも通ることを確かめる。Delve は、失敗した理由を応答に入れない。
/// 結果はキャッシュに残るので、Delve のビルドは速く終わる。
fn check(setup: &Setup, is_test: bool, package: &str, flags: &[String]) -> Result<()> {
    let format = "{{.Name}} {{len .TestGoFiles}} {{len .XTestGoFiles}}";
    let listed = go(setup, &["list", "-f", format], flags, package)?;
    let listed = String::from_utf8_lossy(&listed.stdout);
    let packages: Vec<_> = listed.lines().collect();
    let [found] = packages[..] else {
        bail!(tr_format!(
            "パッケージを 1 つに絞れません: {package}",
            "This isn't a single package: {package}",
            "패키지를 하나로 좁힐 수 없습니다: {package}"
        ));
    };
    if is_test {
        if found.ends_with(" 0 0") {
            bail!(tr_format!(
                "{package} にテストがありません",
                "{package} has no tests",
                "{package}에 테스트가 없습니다"
            ));
        }
        go(
            setup,
            &["test", "-c", DEBUG_FLAGS, "-o", "/dev/null"],
            flags,
            package,
        )?;
    } else {
        if !found.starts_with("main ") {
            bail!(tr_format!(
                "{package} は main のパッケージではないので、動かせません。「パッケージ」で main のあるディレクトリを指定してください。",
                "{package} isn't a main package, so it can't be run. Set “Package” to a directory that has one.",
                "{package}은(는) main 패키지가 아니므로 실행할 수 없습니다. ‘패키지’에 main이 있는 디렉터리를 지정하세요."
            ));
        }
        go(
            setup,
            &["build", DEBUG_FLAGS, "-o", "/dev/null"],
            flags,
            package,
        )?;
    }
    Ok(())
}

/// Delve がビルドするときと同じもの。揃えないと、キャッシュが使われない。
const DEBUG_FLAGS: &str = "-gcflags=all=-N -l";

fn go(setup: &Setup, args: &[&str], flags: &[String], package: &str) -> Result<Output> {
    let mut command = Command::new(setup.program("go")?);
    command
        .args(args)
        .args(flags)
        .arg(package)
        .current_dir(&setup.directory)
        .env("PATH", std::env::join_paths(&setup.search_path)?)
        .envs(setup.environment.iter().map(|(name, value)| (name, value)));
    let output = ProcessGroup::output(&mut command)?;
    if !output.status.success() {
        let errors = String::from_utf8_lossy(&output.stderr);
        let errors = errors.trim();
        bail!(tr_format!(
            "ビルドに失敗しました\n{errors}",
            "The build failed\n{errors}",
            "빌드에 실패했습니다\n{errors}"
        ));
    }
    Ok(output)
}

/// Delve がビルドしたものを置く、まだないファイル。
fn binary() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "taso-code-go-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// 手元のパスと、ビルドした所のパス。
fn mappings(setup: &Setup) -> Result<Vec<Value>> {
    let lines = setup.value("mappings").unwrap_or_default().lines();
    lines
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (built, local) = line
                .split_once('=')
                .map(|(built, local)| (built.trim(), local.trim()))
                .filter(|(built, local)| !built.is_empty() && !local.is_empty())
                .with_context(|| {
                    tr_format!(
                        "パスの対応を読めません: {line}",
                        "Couldn't read the path mapping: {line}",
                        "경로 매핑을 읽을 수 없습니다: {line}"
                    )
                })?;
            let local = if local == "." {
                setup.directory.clone()
            } else {
                setup.directory.join(local)
            };
            Ok(json!({ "from": argument(&local)?, "to": built }))
        })
        .collect()
}

/// `directory` が、モジュールの直下の `cmd` の中か。
fn is_command_of_module(directory: &Path) -> bool {
    directory
        .parent()
        .filter(|parent| parent.file_name().is_some_and(|name| name == "cmd"))
        .and_then(Path::parent)
        .is_some_and(|module| module.join("go.mod").is_file())
}

fn directories(path: &Path) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort_unstable();
    names
}

fn is_main_package(directory: &Path) -> bool {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| {
            let stem = path.file_stem().and_then(|stem| stem.to_str());
            path.extension().is_some_and(|extension| extension == "go")
                && stem.is_some_and(|stem| !stem.ends_with("_test"))
        })
        .find_map(|path| {
            if !path.is_file() {
                return None;
            }
            let mut head = Vec::new();
            let file = File::open(path).ok()?;
            file.take(HEAD_BYTES).read_to_end(&mut head).ok()?;
            package_name(&String::from_utf8_lossy(&head)).map(|name| name == "main")
        })
        .unwrap_or(false)
}

/// `package` に書いた名前。パッケージに入れないファイル（`//go:build ignore`）なら `None`。
fn package_name(source: &str) -> Option<&str> {
    let mut rest = source.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(comment) = rest.strip_prefix("//") {
            let (line, after) = comment.split_once('\n')?;
            if line.trim_end() == "go:build ignore" {
                return None;
            }
            rest = after.trim_start();
        } else if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/")?.1.trim_start();
        } else {
            let name = rest.strip_prefix("package")?;
            let name = name.strip_prefix(char::is_whitespace)?.trim_start();
            return name
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .next();
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{mappings, package, package_name};
    use crate::debugger::adapters::Setup;

    fn setup(directory: &std::path::Path, key: &str, value: &str) -> Setup {
        Setup {
            directory: directory.to_path_buf(),
            environment: Vec::new(),
            values: [(key.to_owned(), value.to_owned())].into(),
            search_path: Vec::new(),
            installed: None,
        }
    }

    #[test]
    fn reads_the_package_clause() {
        for (source, name) in [
            ("package main\n", Some("main")),
            (
                "\u{feff}// a\n\n/* package x\n*/ package  lib; import \"a\"",
                Some("lib"),
            ),
            ("//go:build linux\n\npackage main // app", Some("main")),
            ("//go:build ignore\n\npackage main\n", None),
            ("packagemain\n", None),
            ("", None),
        ] {
            assert_eq!(package_name(source), name, "{source}");
        }
    }

    #[test]
    fn directories_are_packages_of_the_module() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("cmd/app")).unwrap();
        for (written, read) in [
            ("", "."),
            ("cmd/app", "./cmd/app"),
            ("./cmd/app", "./cmd/app"),
            ("example.com/tool", "example.com/tool"),
        ] {
            assert_eq!(package(&setup(dir.path(), "package", written)), read);
        }
    }

    #[test]
    fn mappings_are_relative_to_the_working_directory() {
        let read = |text: &str| mappings(&setup("/p".as_ref(), "mappings", text));
        assert_eq!(
            json!(read("/app = .\n\n/lib=vendor/lib").unwrap()),
            json!([{"from": "/p", "to": "/app"}, {"from": "/p/vendor/lib", "to": "/lib"}])
        );
        for broken in ["/app", "=.", "/app="] {
            assert!(read(broken).is_err(), "{broken}");
        }
    }
}

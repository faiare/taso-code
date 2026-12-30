//! Python（`debugpy` を使う）。
//!
//! つないだときは、つないだ先の子プロセスも追う（`startDebugging` で知らせてくる）。起動したときは、
//! 標準入出力で話すので接続を足せず、追わない（`subProcess`）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

use super::{Field, Input, Language, Setup, Suggestion, Text, argument};
use crate::child_process::ProcessGroup;
use crate::debugger::process::{AdapterSource, Transport};
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::{tr, tr_format};
use crate::lsp::download::{Artifact, Digest, Fetch, Format, Source};
use crate::run_configurations::detection::{Candidate, Place};

pub struct Python;

/// Python の版と CPU を選ばない wheel。3.12 からは `sys.monitoring` を使うので、版ごとの
/// 高速化のための拡張がなくても足りる。
static DEBUGPY: Artifact = Artifact {
    name: || "debugpy",
    slug: "debugpy",
    version: "1.8.23",
    source: Source::Site {
        host: "PyPI",
        file: "debugpy-1.8.23-py2.py3-none-any.whl",
    },
    megabytes: 18,
    purpose: || tr!("Python のデバッグ", "Debugging Python", "Python 디버깅"),
    fetch: Fetch::File {
        url: "https://files.pythonhosted.org/packages/04/90/727107de3bd0293183e511ef2dd89b2997b115593dfb8b0f58307f2ef11c/debugpy-1.8.23-py2.py3-none-any.whl",
        digest: Digest::Sha256("3de923cdca73124a59f380cef34fbfd7c04d1b9640128247551959f85a9c9813"),
        format: Format::Zip,
    },
    marker: "debugpy/adapter/__main__.py",
};

const ADAPTER: &str = "debugpy/adapter";

/// debugpy の動く、最も古い版。
const OLDEST: (u32, u32) = (3, 10);

/// debugpy の例にあるポート。
const DEBUGPY_PORT: u16 = 5678;

/// 続く引数のプログラムになる前に、見張りを残すスクリプト。
///
/// debugpy の launcher は、プログラムを別のプロセスグループで動かすので、アプリが強制終了すると、
/// launcher だけが止まってプログラムが残る。同じグループに見張りを置き、launcher が消えたら
/// グループごと止める。グループをアプリのものに戻すと、launcher が普通に止められなくなる。
/// 見張りは、プログラムの子に見えず、出力もつかんだままにしないようにする。
const GUARD: &str = r"
import os, select, sys
launcher = os.getppid()
if os.fork() == 0:
    if os.fork():
        os._exit(0)
    null = os.open(os.devnull, os.O_RDWR)
    for fd in range(3):
        os.dup2(null, fd)
    try:
        exits = select.kevent(launcher, select.KQ_FILTER_PROC, select.KQ_EV_ADD, select.KQ_NOTE_EXIT)
        select.kqueue().control([exits], 1)
    finally:
        os.killpg(0, 9)
os.wait()
os.execv(sys.argv[1], sys.argv[1:])
";

const PROGRAM: Field = Field {
    key: "program",
    label: || tr!("ファイル", "File", "파일"),
    hint: None,
    placeholder: || "main.py",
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
            ("module", || tr!("モジュール", "Module", "모듈")),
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
        key: "module",
        label: || tr!("モジュールと引数", "Module and arguments", "모듈과 인수"),
        hint: Some(|| {
            tr!(
                "python -m の後に書くもの。",
                "What you would write after python -m.",
                "python -m 뒤에 쓰는 내용."
            )
        }),
        placeholder: || "pytest tests",
        input: Input::Line,
        when: Some(("mode", &["module"])),
    },
    Field {
        key: "port",
        label: || tr!("ポート", "Port", "포트"),
        hint: Some(|| {
            tr!(
                "python -m debugpy --listen で動かしたプロセスのポート。コンテナなら、手元に公開したポート。",
                "The port of a process started with python -m debugpy --listen. For containers, the published port.",
                "python -m debugpy --listen으로 실행한 프로세스의 포트. 컨테이너라면 로컬에 공개한 포트."
            )
        }),
        placeholder: || "5678",
        input: Input::Line,
        when: Some(("mode", &["attach"])),
    },
    Field {
        key: "mappings",
        label: || tr!("パスの対応", "Path mappings", "경로 매핑"),
        hint: Some(|| {
            tr!(
                "Docker など、Python から見たパスが違うとき。1 行に 1 つ、Python から見たパス=手元のパス。",
                "For Docker and similar. One per line: path as Python sees it=local path.",
                "Docker처럼 Python에서 본 경로가 다를 때. 한 줄에 하나씩, Python에서 본 경로=로컬 경로."
            )
        }),
        placeholder: || "/app=.",
        input: Input::Lines,
        when: Some(("mode", &["attach"])),
    },
    Field {
        key: "python",
        label: || "Python",
        hint: Some(|| {
            tr!(
                "Python か仮想環境のパス。空なら、プロジェクトの .venv か venv、なければ python3。",
                "Path to Python or a virtual environment. If empty, uses the project's .venv or venv, or else python3.",
                "Python 또는 가상 환경의 경로. 비워 두면 프로젝트의 .venv나 venv, 없으면 python3을 사용합니다."
            )
        }),
        placeholder: || ".venv",
        input: Input::Line,
        when: Some(("mode", &["file", "module"])),
    },
];

impl Language for Python {
    fn id(&self) -> &'static str {
        "python"
    }

    fn name(&self) -> Text {
        || "Python"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["python"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn artifact(&self, setup: &Setup) -> Option<&'static Artifact> {
        (!is_attaching(setup)).then_some(&DEBUGPY)
    }

    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        let mut found = Vec::new();
        if place.has("manage.py") {
            // 自動で読み直すと、アプリは子プロセスで動き、ブレークポイントで止まらない。
            let values = [("program", "manage.py"), ("args", "runserver --noreload")];
            found.push(Suggestion::new(place.named("Django"), &values));
        }
        if uses_pytest(place) {
            let values = [("mode", "module"), ("module", "pytest")];
            found.push(Suggestion::new(place.named("pytest"), &values));
        }
        for file in ["main.py", "app.py"] {
            // 直に動かすように書いてあるものだけ（ほかは、サーバーなどに読み込ませるもの）。
            if place.has(file) && mentions(&place.path.join(file), "__main__") {
                let values = [("program", file)];
                found.push(Suggestion::new(place.named(file), &values));
            }
        }
        found
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        if is_attaching(setup) {
            attach(setup)
        } else {
            launch(setup)
        }
    }
}

fn is_attaching(setup: &Setup) -> bool {
    setup.choice("mode", "file") == "attach"
}

fn launch(setup: &Setup) -> Result<Plan> {
    let python = python(setup)?;
    check_version(setup, &python)?;
    let interpreter = argument(&python)?;
    let mut arguments = json!({
        // `-I` と `-S` は、見張りを残すスクリプトだけに効く。
        "python": [interpreter, "-I", "-S", "-c", GUARD, interpreter],
        "cwd": setup.directory,
        "env": setup.environment(),
        "console": "internalConsole",
        "subProcess": false,
    });
    if setup.choice("mode", "file") == "module" {
        let mut words = setup.words("module")?.into_iter();
        let module = words.next().context(tr!(
            "モジュールを入れてください",
            "Enter a module",
            "모듈을 입력하세요"
        ))?;
        arguments["module"] = module.into();
        arguments["args"] = words.collect::<Vec<_>>().into();
    } else {
        let program = setup.required_path(&PROGRAM)?;
        if !program.exists() {
            return Err(missing(&program));
        }
        arguments["program"] = argument(&program)?.into();
        arguments["args"] = setup.words("args")?.into();
    }
    let adapter = argument(&setup.installed(ADAPTER)?)?;
    Ok(Plan {
        adapter: setup.adapter(python, vec![adapter], Transport::Stdio),
        adapter_id: "debugpy".into(),
        request: StartRequest::Launch,
        arguments,
        passing_stops: &[],
    })
}

/// アダプタは、つなぐ先で `debugpy --listen` が動かしているものを使う。
///
/// 接続を先に試すと、debugpy は次の接続に答えなくなる。つながるかは、始めてから分かる。
fn attach(setup: &Setup) -> Result<Plan> {
    let port = setup.port(DEBUGPY_PORT)?;
    let mappings: Vec<Value> = setup
        .mappings()?
        .into_iter()
        .map(|(remote, local)| json!({ "remoteRoot": remote, "localRoot": local }))
        .collect();
    Ok(Plan {
        adapter: AdapterSource::Running { port },
        adapter_id: "debugpy".into(),
        request: StartRequest::Attach,
        arguments: json!({
            "connect": { "host": "127.0.0.1", "port": port },
            "pathMappings": mappings,
        }),
        passing_stops: &[],
    })
}

fn missing(path: &Path) -> anyhow::Error {
    let path = path.display();
    anyhow::anyhow!(tr_format!(
        "{path} がありません",
        "{path} does not exist",
        "{path}이(가) 없습니다"
    ))
}

/// 欄で選んだ Python。空なら、プロジェクトの仮想環境、`PATH` の順に探す。
///
/// 言語サーバー（ty）は、いちばん近い `pyproject.toml` のある所の `.venv`、`PATH` の順に使う。それと
/// 食い違わないようにし、整形（`formatter/python.rs`）と同じく `venv` も使う。
fn python(setup: &Setup) -> Result<PathBuf> {
    if let Some(value) = setup.value("python") {
        let path = setup.directory.join(value);
        if path.is_dir() {
            let python = in_environment(&path);
            return python.ok_or_else(|| missing(&path.join("bin/python")));
        }
        if value.contains('/') && !path.is_file() {
            return Err(missing(&path));
        }
        return if path.is_file() {
            Ok(path)
        } else {
            setup.program(value)
        };
    }
    virtual_environment(&setup.directory).map_or_else(|| setup.program("python3"), Ok)
}

/// `directory` から、リポジトリのルートまでの、いちばん近い仮想環境の Python。
fn virtual_environment(directory: &Path) -> Option<PathBuf> {
    for dir in directory.ancestors() {
        let found = [".venv", "venv"]
            .iter()
            .find_map(|name| in_environment(&dir.join(name)));
        if found.is_some() {
            return found;
        }
        // リポジトリの外の環境は使わない。
        if dir.join(".git").exists() {
            break;
        }
    }
    None
}

fn in_environment(environment: &Path) -> Option<PathBuf> {
    let python = environment.join("bin/python");
    python.is_file().then_some(python)
}

/// debugpy は、古い Python では理由を言わずに終わるので、先に確かめる。
fn check_version(setup: &Setup, python: &Path) -> Result<()> {
    let output = ProcessGroup::output(
        Command::new(python)
            .args(["-I", "-c", "import sys; print(*sys.version_info[:2])"])
            .env("PATH", std::env::join_paths(&setup.search_path)?)
            .current_dir(&setup.directory),
    );
    let version = output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| version(&String::from_utf8_lossy(&output.stdout)));
    let python = python.display();
    let Some((major, minor)) = version else {
        bail!(tr_format!(
            "{python} を Python として動かせません",
            "Couldn't run {python} as Python",
            "{python}을(를) Python으로 실행할 수 없습니다"
        ));
    };
    if (major, minor) < OLDEST {
        let (oldest_major, oldest_minor) = OLDEST;
        bail!(tr_format!(
            "{python} は Python {major}.{minor} です。デバッグには {oldest_major}.{oldest_minor} 以降が要ります。「Python」の欄で、ほかの Python を選べます。",
            "{python} is Python {major}.{minor}. Debugging needs {oldest_major}.{oldest_minor} or later. You can choose another one in the “Python” field.",
            "{python}은(는) Python {major}.{minor}입니다. 디버깅하려면 {oldest_major}.{oldest_minor} 이상이 필요합니다. ‘Python’ 필드에서 다른 Python을 선택할 수 있습니다."
        ));
    }
    Ok(())
}

fn version(output: &str) -> Option<(u32, u32)> {
    let (major, minor) = output.trim().split_once(' ')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn uses_pytest(place: &Place) -> bool {
    place.has("pytest.ini")
        || [
            ("pyproject.toml", "pytest"),
            ("setup.cfg", "[tool:pytest]"),
            ("tox.ini", "[pytest]"),
            ("requirements.txt", "pytest"),
            ("requirements-dev.txt", "pytest"),
        ]
        .iter()
        .any(|(file, text)| place.has(file) && mentions(&place.path.join(file), text))
}

/// `path` の中に `text` があるか。大きすぎるものや、普通のファイルでないものは読まない。
fn mentions(path: &Path, text: &str) -> bool {
    const LIMIT: u64 = 1024 * 1024;
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= LIMIT)
        && fs::read(path).is_ok_and(|contents| String::from_utf8_lossy(&contents).contains(text))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use serde_json::json;

    use super::{Python, python};
    use crate::debugger::adapters::{Language as _, Setup};
    use crate::exclusions::ExcludedDirs;
    use crate::run_configurations::detection::detect;

    fn setup(directory: &Path, values: &[(&str, &str)]) -> Setup {
        Setup {
            directory: directory.into(),
            environment: Vec::new(),
            values: values
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            search_path: vec![directory.join("path")],
            installed: Some("/debugpy".into()),
        }
    }

    /// 版を尋ねると `version` と答える、偽の Python。
    fn fake_python(path: &Path, version: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh\necho {version}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn the_nearest_virtual_environment_in_the_repository_is_used() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("outer/repository");
        let app = root.join("services/app");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        fake_python(&temp.path().join("outer/.venv/bin/python"), "3 12");
        let on_path = app.join("path/python3");
        fake_python(&on_path, "3 12");
        assert_eq!(python(&setup(&app, &[])).unwrap(), on_path);

        let shared = root.join("venv/bin/python");
        fake_python(&shared, "3 12");
        assert_eq!(python(&setup(&app, &[])).unwrap(), shared);
        let own = app.join(".venv/bin/python");
        fake_python(&own, "3 12");
        assert_eq!(python(&setup(&app, &[])).unwrap(), own);
    }

    #[test]
    fn the_field_takes_an_environment_a_file_or_a_command() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for name in [".venv/bin/python", "env/bin/python", "path/python3.13"] {
            fake_python(&root.join(name), "3 13");
        }
        for (value, found) in [
            ("env", "env/bin/python"),
            ("env/bin/python", "env/bin/python"),
            ("python3.13", "path/python3.13"),
        ] {
            let setup = setup(root, &[("python", value)]);
            assert_eq!(python(&setup).unwrap(), root.join(found), "{value}");
        }
        for value in ["none/bin/python", "path", "python9"] {
            let error = python(&setup(root, &[("python", value)])).unwrap_err();
            assert!(error.to_string().contains(value), "{error}");
        }
    }

    #[test]
    fn problems_are_explained_before_starting() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("main.py"), "").unwrap();
        fake_python(&root.join("old"), "3 9");
        fake_python(&root.join("broken"), "hello");
        fake_python(&root.join("path/python3"), "3 10");
        for (values, reason) in [
            (&[("program", "main.py"), ("python", "old")][..], "3.9"),
            (&[("program", "main.py"), ("python", "broken")], "broken"),
            (&[("program", "none.py")], "none.py"),
            (&[], "ファイル"),
            (&[("mode", "module")], "モジュール"),
            (&[("mode", "attach"), ("port", "x")], "ポート"),
            (&[("mode", "attach"), ("mappings", "/app")], "/app"),
        ] {
            let error = Python.prepare(&setup(root, values)).unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
        Python
            .prepare(&setup(root, &[("program", "main.py")]))
            .unwrap();
    }

    #[test]
    fn common_ways_to_run_are_suggested() {
        let temp = tempfile::tempdir().unwrap();
        for (file, text) in [
            ("manage.py", ""),
            ("pyproject.toml", "[dependency-groups]\ndev = [\"pytest\"]"),
            ("main.py", "app = FastAPI()"),
            ("tool/app.py", "if __name__ == \"__main__\":\n    run()"),
            ("other/pyproject.toml", "[project]"),
        ] {
            let path = temp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let found: Vec<_> = detect(temp.path(), &ExcludedDirs::default())
            .debug
            .into_iter()
            .filter(|candidate| candidate.target.language == "python")
            .map(|candidate| {
                let values = json!(candidate.target.values);
                (candidate.name, candidate.directory, values)
            })
            .collect();
        let expected = [
            (
                "Django",
                "",
                json!({ "program": "manage.py", "args": "runserver --noreload" }),
            ),
            (
                "pytest",
                "",
                json!({ "mode": "module", "module": "pytest" }),
            ),
            ("app.py (tool)", "tool", json!({ "program": "app.py" })),
        ];
        let expected =
            expected.map(|(name, directory, values)| (name.into(), directory.into(), values));
        assert_eq!(found, expected);
    }
}

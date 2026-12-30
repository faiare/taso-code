//! PHP（Xdebug を入れた PHP に、`vscode-php-debug` でつなぐ）。

use std::path::Path;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value, json};

use super::{Field, Input, Language, Setup, Suggestion, Text, argument};
use crate::child_process::ProcessGroup;
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::docker_paths;
use crate::localization::{tr, tr_format};
use crate::lsp::download::{Artifact, Digest, Fetch, Format, Source};
use crate::run_configurations::detection::{Candidate, Place};

pub struct Php;

static PHP_DEBUG: Artifact = Artifact {
    name: || "PHP Debug Adapter",
    slug: "php-debug",
    version: "1.40.2",
    source: Source::GitHub {
        repository: "xdebug/vscode-php-debug",
        file: "php-debug-1.40.2.vsix",
    },
    megabytes: 8,
    purpose: || tr!("PHP のデバッグ", "Debugging PHP", "PHP 디버깅"),
    fetch: Fetch::File {
        url: "https://github.com/xdebug/vscode-php-debug/releases/download/v1.40.2/php-debug-1.40.2.vsix",
        digest: Digest::Sha256("17631993fe800083a2fc89a6782c8bf58a79603ad201ddff60d9b59ba2345d5f"),
        format: Format::Zip,
    },
    marker: ADAPTER,
};

const ADAPTER: &str = "extension/out/phpDebug.js";

/// Xdebug が既定でつなぎに来るポート。
const XDEBUG_PORT: u16 = 9003;

const PROGRAM: Field = Field {
    key: "program",
    label: || tr!("ファイル", "File", "파일"),
    hint: None,
    placeholder: || "artisan",
    input: Input::Line,
    when: Some(("mode", "script")),
};

static FIELDS: &[Field] = &[
    Field {
        key: "mode",
        label: || tr!("始め方", "Start", "시작 방법"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("listen", || {
                tr!(
                    "Xdebug からの接続を待つ",
                    "Listen for Xdebug",
                    "Xdebug 연결 대기"
                )
            }),
            ("script", || {
                tr!("スクリプトを動かす", "Run a script", "스크립트 실행")
            }),
        ]),
        when: None,
    },
    Field {
        key: "port",
        label: || tr!("ポート", "Port", "포트"),
        hint: Some(|| {
            tr!(
                "PHP の設定の xdebug.client_port と同じ値。",
                "The same value as xdebug.client_port in the PHP settings.",
                "PHP 설정의 xdebug.client_port와 같은 값."
            )
        }),
        placeholder: || "9003",
        input: Input::Line,
        when: Some(("mode", "listen")),
    },
    Field {
        key: "host",
        label: || tr!("待ち受けるアドレス", "Listen address", "대기 주소"),
        hint: Some(|| {
            tr!(
                "コンテナからつながらないときは 0.0.0.0（同じネットワークからもつなげるようになります）。",
                "Use 0.0.0.0 if containers can't connect (this also allows connections from your network).",
                "컨테이너에서 연결되지 않으면 0.0.0.0(같은 네트워크에서도 연결할 수 있게 됩니다)."
            )
        }),
        placeholder: || "127.0.0.1",
        input: Input::Line,
        when: Some(("mode", "listen")),
    },
    Field {
        key: "mappings",
        label: || tr!("パスの対応", "Path mappings", "경로 매핑"),
        hint: Some(|| {
            tr!(
                "Docker など、PHP から見たパスが違うとき。1 行に 1 つ、PHP から見たパス=手元のパス。",
                "For Docker and similar. One per line: path as PHP sees it=local path.",
                "Docker처럼 PHP에서 본 경로가 다를 때. 한 줄에 하나씩, PHP에서 본 경로=로컬 경로."
            )
        }),
        placeholder: || "/var/www/html=.",
        input: Input::Lines,
        when: Some(("mode", "listen")),
    },
    PROGRAM,
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: None,
        placeholder: || "",
        input: Input::Line,
        when: Some(("mode", "script")),
    },
    Field {
        key: "php",
        label: || tr!("PHP のコマンド", "PHP command", "PHP 명령"),
        hint: None,
        placeholder: || "php",
        input: Input::Line,
        when: Some(("mode", "script")),
    },
];

impl Language for Php {
    fn id(&self) -> &'static str {
        "php"
    }

    fn name(&self) -> Text {
        || "PHP"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["php"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn artifact(&self) -> Option<&'static Artifact> {
        Some(&PHP_DEBUG)
    }

    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        let mappings = suggested_mappings(place.path);
        if mappings.is_empty() && !place.has("composer.json") {
            return Vec::new();
        }
        let values = [("mode", "listen"), ("mappings", &mappings)];
        vec![Suggestion::new(place.named("Xdebug"), &values)]
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let arguments = if setup.choice("mode", "listen") == "script" {
            script(setup)?
        } else {
            json!({
                "hostname": setup.value("host").unwrap_or("127.0.0.1"),
                "port": setup.port(XDEBUG_PORT)?,
                "pathMappings": mappings(setup)?,
            })
        };
        Ok(Plan {
            adapter: setup.adapter(
                setup.program("node")?,
                vec![argument(&setup.installed(ADAPTER)?)?],
                Transport::Stdio,
            ),
            adapter_id: "php".into(),
            request: StartRequest::Launch,
            arguments,
        })
    }
}

/// スクリプトを、空いているポートにつなぎに来るようにして動かす。
fn script(setup: &Setup) -> Result<Value> {
    let program = argument(&setup.required_path(&PROGRAM)?)?;
    let mut words = setup.words("php")?.into_iter();
    let php = setup.program(&words.next().unwrap_or_else(|| "php".into()))?;
    let mut options: Vec<String> = words.collect();
    let loaded = ProcessGroup::output(
        Command::new(&php)
            .args(&options)
            .args(["-r", "echo extension_loaded('xdebug') ? 'yes' : 'no';"])
            .current_dir(&setup.directory),
    )?;
    if !loaded.stdout.ends_with(b"yes") {
        let php = php.display();
        bail!(tr_format!(
            "{php} に Xdebug が入っていません",
            "Xdebug is not installed for {php}",
            "{php}에 Xdebug가 설치되어 있지 않습니다"
        ));
    }
    options.extend(
        [
            "-dxdebug.mode=debug",
            "-dxdebug.start_with_request=yes",
            "-dxdebug.client_host=127.0.0.1",
            "-dxdebug.client_port=${port}",
        ]
        .map(str::to_owned),
    );
    Ok(json!({
        "hostname": "127.0.0.1",
        "port": 0,
        "program": program,
        "args": setup.words("args")?,
        "cwd": setup.directory,
        "env": setup.environment(),
        "runtimeExecutable": php,
        "runtimeArgs": options,
    }))
}

/// `directory` の Compose のファイルで、PHP のコードをコンテナに見せている所の、パスの対応。
fn suggested_mappings(directory: &Path) -> String {
    let mut lines = Vec::new();
    for mount in docker_paths::mounts(directory) {
        let local = docker_paths::normalize(&mount.local);
        let Ok(relative) = local.strip_prefix(directory) else {
            continue;
        };
        let Some(relative) = relative.to_str().filter(|_| has_php(&local)) else {
            continue;
        };
        let relative = if relative.is_empty() { "." } else { relative };
        let container = mount.container.trim_end_matches('/');
        let line = format!("{container}={relative}");
        if !container.is_empty() && !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.join("\n")
}

fn has_php(directory: &Path) -> bool {
    ["composer.json", "index.php", "public/index.php"]
        .iter()
        .any(|file| directory.join(file).is_file())
}

/// PHP から見たパスと、手元のパス。
fn mappings(setup: &Setup) -> Result<Map<String, Value>> {
    let lines = setup.value("mappings").unwrap_or_default().lines();
    lines
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (server, local) = line
                .split_once('=')
                .map(|(server, local)| (server.trim(), local.trim()))
                .filter(|(server, local)| !server.is_empty() && !local.is_empty())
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
            Ok((server.to_owned(), argument(&local)?.into()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::mappings;
    use crate::debugger::adapters::Setup;

    #[test]
    fn mappings_are_relative_to_the_working_directory() {
        let setup = |text: &str| Setup {
            directory: "/p".into(),
            environment: Vec::new(),
            values: [("mappings".to_owned(), text.to_owned())].into(),
            search_path: Vec::new(),
            installed: None,
        };
        let read = mappings(&setup("/var/www/html = .\n\n/lib=vendor/lib\n/x=/y")).unwrap();
        assert_eq!(
            json!(read),
            json!({"/var/www/html": "/p", "/lib": "/p/vendor/lib", "/x": "/y"})
        );
        for broken in ["/var/www", "=.", "/a="] {
            assert!(mappings(&setup(broken)).is_err(), "{broken}");
        }
    }
}

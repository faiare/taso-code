//! JavaScript・TypeScript（Node.js。`js-debug` を使う）。

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use super::{Field, Input, Language, Setup, Suggestion, Text, argument};
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::tr;
use crate::lsp::download::{Artifact, Digest, Fetch, Format, Source};
use crate::run_configurations::detection::{Candidate, Place};

pub struct Node;

pub static JS_DEBUG: Artifact = Artifact {
    name: || "js-debug",
    slug: "js-debug",
    version: "1.151.0",
    source: Source::GitHub {
        repository: "microsoft/vscode-js-debug",
        file: "js-debug-dap-v1.151.0.tar.gz",
    },
    megabytes: 3,
    purpose: || {
        tr!(
            "JavaScript・TypeScript のデバッグ",
            "Debugging JavaScript and TypeScript",
            "JavaScript·TypeScript 디버깅"
        )
    },
    fetch: Fetch::File {
        url: "https://github.com/microsoft/vscode-js-debug/releases/download/v1.151.0/js-debug-dap-v1.151.0.tar.gz",
        digest: Digest::Sha256("e106f4b93e28240a6d02587709c9b243b866f0fa4a2db3fc44d6e7f69bef27d4"),
        format: Format::TarGz,
    },
    marker: SERVER,
};

const SERVER: &str = "js-debug/src/dapDebugServer.js";

const PROGRAM: Field = Field {
    key: "program",
    label: || tr!("ファイル", "File", "파일"),
    hint: None,
    placeholder: || "src/main.ts",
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
        key: "command",
        label: || tr!("コマンド", "Command", "명령"),
        hint: Some(|| {
            tr!(
                "npm のスクリプトやテストなど、Node.js で動くもの。中で起動した Node.js も対象です。",
                "Anything that runs on Node.js, such as npm scripts or tests. Child processes are included.",
                "npm 스크립트나 테스트처럼 Node.js로 실행되는 명령. 하위 프로세스도 포함됩니다."
            )
        }),
        placeholder: || "npm run dev",
        input: Input::Line,
        when: Some(("mode", &["command"])),
    },
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: None,
        placeholder: || "",
        input: Input::Line,
        when: Some(("mode", &["file"])),
    },
    Field {
        key: "port",
        label: || tr!("ポート", "Port", "포트"),
        hint: Some(|| {
            tr!(
                "node --inspect で動かしたプロセスのポート。",
                "The port of a process started with node --inspect.",
                "node --inspect로 실행한 프로세스의 포트."
            )
        }),
        placeholder: || "9229",
        input: Input::Line,
        when: Some(("mode", &["attach"])),
    },
];

impl Language for Node {
    fn id(&self) -> &'static str {
        "node"
    }

    fn name(&self) -> Text {
        || "Node.js"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["javascript", "typescript", "tsx", "vue"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn artifact(&self, _: &Setup) -> Option<&'static Artifact> {
        Some(&JS_DEBUG)
    }

    fn suggest(&self, _: &Place, commands: &[Candidate]) -> Vec<Suggestion> {
        commands
            .iter()
            .filter(|command| command.is_in("package.json"))
            .map(|command| {
                let values = [("mode", "command"), ("command", &command.command)];
                Suggestion::new(&*command.name, &values)
            })
            .collect()
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let node = setup.program("node")?;
        let mut arguments = json!({
            "type": "pwa-node",
            "name": "Node.js",
            "cwd": setup.directory,
            // 依存パッケージと Node.js の中には、ステップで入らない。
            "skipFiles": ["<node_internals>/**", "**/node_modules/**"],
        });
        let mode = setup.choice("mode", "file");
        let request = if mode == "attach" {
            arguments["port"] = setup.port(9229)?.into();
            arguments["address"] = "127.0.0.1".into();
            StartRequest::Attach
        } else {
            arguments["console"] = "internalConsole".into();
            // コンソールへの出力だけでなく、標準出力に直に書いたものも出す。
            arguments["outputCapture"] = "std".into();
            arguments["env"] = setup.environment();
            if mode == "command" {
                let mut words = setup.words("command")?.into_iter();
                let program = words.next().context(tr!(
                    "コマンドを入れてください",
                    "Enter a command",
                    "명령을 입력하세요"
                ))?;
                arguments["runtimeExecutable"] = argument(&setup.program(&program)?)?.into();
                arguments["runtimeArgs"] = words.collect::<Vec<_>>().into();
            } else {
                arguments["runtimeExecutable"] = argument(&node)?.into();
                arguments["program"] = argument(&setup.required_path(&PROGRAM)?)?.into();
                arguments["args"] = setup.words("args")?.into();
            }
            StartRequest::Launch
        };
        arguments["request"] = Value::from(match request {
            StartRequest::Launch => "launch",
            StartRequest::Attach => "attach",
        });
        let server = argument(&setup.installed(SERVER)?)?;
        Ok(Plan {
            // ポート 0 で、空いているものを選ばせる。
            adapter: setup.adapter(
                node,
                vec![server, "0".into(), "127.0.0.1".into()],
                Transport::Tcp,
            ),
            adapter_id: "pwa-node".into(),
            request,
            arguments,
            passing_stops: &[],
        })
    }
}

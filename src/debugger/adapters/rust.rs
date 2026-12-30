//! Rust（Cargo でビルドして、LLDB でデバッグする）。

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

use super::{Field, Input, Language, Setup, Suggestion, Text, argument, lldb};
use crate::child_process::ProcessGroup;
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::{tr, tr_format};
use crate::run_configurations::detection::{Candidate, Place};

pub struct Rust;

static FIELDS: &[Field] = &[
    Field {
        key: "build",
        label: || tr!("動かすもの", "Run", "실행 대상"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("run", || tr!("プログラム", "Program", "프로그램")),
            ("test", || tr!("テスト", "Tests", "테스트")),
        ]),
        when: None,
    },
    Field {
        key: "cargo-args",
        label: || tr!("Cargo の引数", "Cargo arguments", "Cargo 인수"),
        hint: Some(|| {
            tr!(
                "ビルドするものが複数あれば、--bin 名前 や --test 名前 で 1 つに絞ります。",
                "If there are several targets, pick one with --bin NAME or --test NAME.",
                "대상이 여러 개면 --bin 이름 또는 --test 이름으로 하나를 고릅니다."
            )
        }),
        placeholder: || "--bin app",
        input: Input::Line,
        when: None,
    },
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: None,
        placeholder: || "",
        input: Input::Line,
        when: None,
    },
];

impl Language for Rust {
    fn id(&self) -> &'static str {
        "rust"
    }

    fn name(&self) -> Text {
        || "Rust"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["rust"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn suggest(&self, _: &Place, commands: &[Candidate]) -> Vec<Suggestion> {
        commands
            .iter()
            .filter_map(|command| {
                let (build, args) = if let Some(args) = command.command.strip_prefix("cargo run") {
                    ("", args)
                } else {
                    ("test", command.command.strip_prefix("cargo test")?)
                };
                let values = [("build", build), ("cargo-args", args.trim())];
                Some(Suggestion::new(&*command.name, &values))
            })
            .collect()
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let adapter = lldb::adapter(setup)?;
        let program = build(setup)?;
        // `Vec` や `String` の中身を読める形で出す。なくても、デバッグはできる。
        let formatters = sysroot(setup)
            .map(|root| root.join("lib/rustlib/etc/lldb_lookup.py"))
            .filter(|script| script.is_file())
            .map(|script| format!("command script import \"{}\"", script.display()));
        Ok(Plan {
            adapter: setup.adapter(adapter, Vec::new(), Transport::Stdio),
            adapter_id: "lldb-dap".into(),
            request: StartRequest::Launch,
            arguments: json!({
                "program": program,
                "args": setup.words("args")?,
                "cwd": setup.directory,
                "env": setup.environment(),
                "initCommands": formatters.as_slice(),
            }),
            passing_stops: &[],
        })
    }
}

fn cargo(setup: &Setup, program: &str) -> Result<Command> {
    let mut command = Command::new(setup.program(program)?);
    command
        .current_dir(&setup.directory)
        .env("PATH", std::env::join_paths(&setup.search_path)?);
    Ok(command)
}

/// ビルドして、できた実行ファイルを返す。
fn build(setup: &Setup) -> Result<PathBuf> {
    let mut command = cargo(setup, "cargo")?;
    if setup.choice("build", "run") == "test" {
        command.args(["test", "--no-run"]);
    } else {
        command.arg("build");
    }
    command
        .arg("--message-format=json-render-diagnostics")
        .args(setup.words("cargo-args")?)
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
    let mut found = executables(&String::from_utf8_lossy(&output.stdout));
    let program = found.pop().context(tr!(
        "実行できるものがありません",
        "The build produced nothing to run",
        "실행할 수 있는 결과물이 없습니다"
    ))?;
    if !found.is_empty() {
        found.push(program);
        let names: Vec<_> = found
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy())
            .collect();
        let names = names.join(", ");
        bail!(tr_format!(
            "動かすものを 1 つに絞れません（{names}）。「Cargo の引数」で指定してください。",
            "There is more than one target ({names}). Pick one in “Cargo arguments”.",
            "대상이 둘 이상입니다({names}). ‘Cargo 인수’에서 하나를 지정하세요."
        ));
    }
    Ok(program)
}

/// `cargo build` の JSON の出力にある実行ファイル。
fn executables(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact")
        .filter_map(|message| message["executable"].as_str().map(PathBuf::from))
        .collect()
}

fn sysroot(setup: &Setup) -> Option<PathBuf> {
    let mut command = cargo(setup, "rustc").ok()?;
    let output = ProcessGroup::output(command.args(["--print", "sysroot"])).ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    let path = PathBuf::from(path.trim());
    // LLDB の命令に、引用符で囲んで書く。
    argument(&path)
        .ok()
        .filter(|path| !path.contains(['"', '\\', '\n']))?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::executables;

    #[test]
    fn finds_the_executables_in_the_cargo_output() {
        let output = concat!(
            "{\"reason\":\"compiler-artifact\",\"executable\":null}\n",
            "not json\n",
            "{\"reason\":\"compiler-artifact\",\"executable\":\"/t/app\"}\n",
            "{\"reason\":\"build-finished\",\"success\":true}\n",
        );
        assert_eq!(executables(output), [PathBuf::from("/t/app")]);
    }
}

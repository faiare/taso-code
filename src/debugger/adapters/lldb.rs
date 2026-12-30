//! LLDB でデバッグする言語に共通のもの。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context as _, Error, Result, anyhow, bail};
use serde_json::json;

use super::{Setup, argument};
use crate::child_process::ProcessGroup;
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::{tr, tr_format};
use crate::lsp::developer_tools;
use crate::lsp::servers::find_executable;

/// `lldb-dap`。macOS では、開発ツールに入っている。
pub fn adapter(setup: &Setup) -> Result<PathBuf> {
    developer_tools::find("lldb-dap", &setup.search_path).context(tr!(
        "lldb-dap が見つかりません（Xcode かコマンドラインツールを入れてください）",
        "lldb-dap was not found (install Xcode or the Command Line Tools)",
        "lldb-dap을 찾을 수 없습니다(Xcode 또는 명령줄 도구를 설치하세요)"
    ))
}

/// `program` を、`args` の欄の引数で動かす。
pub fn launch(setup: &Setup, adapter: PathBuf, program: &Path) -> Result<Plan> {
    check_program(program)?;
    Ok(Plan {
        adapter: setup.adapter(adapter, Vec::new(), Transport::Stdio),
        adapter_id: "lldb-dap".into(),
        request: StartRequest::Launch,
        arguments: json!({
            "program": argument(program)?,
            "args": setup.words("args")?,
            "cwd": setup.directory,
            "env": setup.environment(),
        }),
        passing_stops: &[],
    })
}

/// アダプタの断る文は英語だけなので、先に確かめる。
fn check_program(program: &Path) -> Result<()> {
    let path = program.display();
    if !program.exists() {
        bail!(tr_format!(
            "実行ファイルがありません: {path}",
            "The executable doesn't exist: {path}",
            "실행 파일이 없습니다: {path}"
        ));
    }
    // macOS のアプリ（ディレクトリ）は、LLDB が中の実行ファイルを見つける。
    let is_app = program.is_dir() && program.extension().is_some_and(|it| it == "app");
    let is_executable = || {
        let name = program.file_name()?.to_str()?;
        find_executable(name, &[program.parent()?.to_path_buf()])
    };
    if !is_app && is_executable().is_none() {
        bail!(tr_format!(
            "実行できるファイルではありません: {path}",
            "This file is not executable: {path}",
            "실행할 수 있는 파일이 아닙니다: {path}"
        ));
    }
    Ok(())
}

/// ビルドの道具を、構成の環境変数を付けて、作業ディレクトリで動かす。
pub fn run(setup: &Setup, program: &Path, args: &[&str]) -> Result<Output> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(&setup.directory)
        .env("PATH", std::env::join_paths(&setup.search_path)?)
        .envs(setup.environment.iter().map(|(name, value)| (name, value)));
    ProcessGroup::output(&mut command)
}

/// ビルドの失敗。コンパイラのエラーを標準出力に出す道具（Ninja など）もあるので、両方を見せる。
pub fn build_failure(output: &Output) -> Error {
    let texts = [&output.stdout, &output.stderr].map(|text| String::from_utf8_lossy(text));
    let texts: Vec<_> = texts
        .iter()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .collect();
    let errors = texts.join("\n");
    anyhow!(tr_format!(
        "ビルドに失敗しました\n{errors}",
        "The build failed\n{errors}",
        "빌드에 실패했습니다\n{errors}"
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::check_program;

    #[test]
    fn only_executables_and_apps_can_be_started() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        for (name, mode) in [("app", 0o755), ("main.c", 0o644)] {
            fs::write(path(name), "").unwrap();
            fs::set_permissions(path(name), fs::Permissions::from_mode(mode)).unwrap();
        }
        fs::create_dir(path("My.app")).unwrap();
        fs::create_dir(path("build")).unwrap();
        for (name, is_ok) in [
            ("app", true),
            ("My.app", true),
            ("main.c", false),
            ("build", false),
            ("missing", false),
        ] {
            assert_eq!(check_program(&path(name)).is_ok(), is_ok, "{name}");
        }
    }
}

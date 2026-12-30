//! LLDB でデバッグする言語に共通のもの。

use std::path::PathBuf;

use anyhow::{Context as _, Result};

use super::Setup;
use crate::localization::tr;
use crate::lsp::developer_tools;

/// `lldb-dap`。macOS では、開発ツールに入っている。
pub fn adapter(setup: &Setup) -> Result<PathBuf> {
    developer_tools::find("lldb-dap", &setup.search_path).context(tr!(
        "lldb-dap が見つかりません（Xcode かコマンドラインツールを入れてください）",
        "lldb-dap was not found (install Xcode or the Command Line Tools)",
        "lldb-dap을 찾을 수 없습니다(Xcode 또는 명령줄 도구를 설치하세요)"
    ))
}

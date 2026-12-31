//! 書き換えさせずに開くファイル。

use std::path::Path;

use gpui_kit::App;

use crate::localization::tr;
use crate::{external_files, library_files, open_source_licenses};

/// 書き換えられない理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReadOnly {
    ExternalFile,
    /// アプリに同梱したライセンス文。
    Bundled,
    /// 言語サーバーの持つ、標準ライブラリの宣言など。
    ServerFile,
}

impl ReadOnly {
    /// `path` を書き換えさせない理由。書き換えてよければ `None`。
    pub(super) fn of(path: &Path, cx: &App) -> Option<Self> {
        if external_files::contains(path, cx) {
            Some(Self::ExternalFile)
        } else if open_source_licenses::is_bundled(path, cx) {
            Some(Self::Bundled)
        } else if library_files::is_server_file(path, cx) {
            Some(Self::ServerFile)
        } else {
            None
        }
    }

    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::ExternalFile => tr!(
                "外部ファイルは読み取り専用です。中身を変えるには、同じ名前のファイルを追加して置き換えます",
                "External files are read-only. To change one, add a file with the same name to replace it",
                "외부 파일은 읽기 전용입니다. 내용을 바꾸려면 같은 이름의 파일을 추가해 바꾸세요"
            ),
            Self::Bundled => tr!(
                "アプリに同梱したファイルなので、読み取り専用です",
                "This file comes bundled with the app, so it's read-only",
                "앱에 포함된 파일이므로 읽기 전용입니다"
            ),
            Self::ServerFile => tr!(
                "言語サーバーが用意したファイルなので、読み取り専用です",
                "This file is provided by the language server, so it's read-only",
                "언어 서버가 제공한 파일이므로 읽기 전용입니다"
            ),
        }
    }
}

//! アプリに組み込んだオープンソースのライセンス文。
//!
//! `macos/bundle.sh` が集めて、アプリに 1 つのテキストファイルとして同梱する。専用の画面は持たず、
//! エディタで読み取り専用で開く。

use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};

use crate::app_bundle;

/// 同梱したファイルの名前。`macos/bundle.sh` と揃える。
pub const FILE_NAME: &str = "THIRD_PARTY_LICENSES.txt";

/// 同梱したファイル。開発用のビルドでは `None`。
struct Bundled(Option<PathBuf>);

impl Global for Bundled {}

/// 実行ファイルが `executable` のアプリから、ファイルを探しておく。
pub fn init(executable: Option<&Path>, cx: &mut App) {
    let file = executable
        .and_then(|executable| app_bundle::resource(executable, FILE_NAME))
        // エディタは、正規化したパスで開く。
        .and_then(|file| file.canonicalize().ok());
    cx.set_global(Bundled(file));
}

/// 同梱したファイル。開発用のビルドでは `None`。
pub fn file(cx: &App) -> Option<&Path> {
    cx.try_global::<Bundled>()?.0.as_deref()
}

/// `path` が、同梱したファイルか。書き換えるとアプリの署名が壊れるので、エディタでは書き換えない。
pub fn is_bundled(path: &Path, cx: &App) -> bool {
    file(cx) == Some(path)
}

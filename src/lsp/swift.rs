//! Swift の言語サーバー（sourcekit-lsp）を使うプロジェクトの見分け方。
//!
//! 開発ツールに入っている利用者のものを使い、ダウンロードはしない。

use std::path::Path;

use crate::localization::tr;
use crate::notifications::Notice;

/// sourcekit-lsp が、パッケージのディレクトリに作る索引（そのためのビルドの出力）。
pub const INDEX: &str = ".build/index-build";

/// sourcekit-lsp がビルドの設定を読めるファイル。
const BUILD_SETTINGS: [&str; 3] = ["Package.swift", "buildServer.json", "compile_commands.json"];

/// `file` は、コンパイラの書き出したモジュールの宣言（`.swiftinterface`）か。
///
/// 関数の本体がないので、ソースとしてサーバーに見せると、正しい宣言まで誤りにする。
pub fn is_interface(file: &Path) -> bool {
    file.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("swiftinterface"))
}

/// `file` から `root` までのどこかに、ビルドの設定があるか。
///
/// Xcode だけのプロジェクト（`.xcodeproj`）は読めず、`UIKit` などの正しい `import` まで誤りにするので、
/// サーバーに見せない。
pub fn has_build_settings(file: &Path, root: &Path) -> bool {
    file.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .any(|dir| BUILD_SETTINGS.iter().any(|name| dir.join(name).is_file()))
}

/// `file` に効くビルドの設定が `buildServer.json` だけなら、それのある最も近いディレクトリ。
pub fn only_build_server<'a>(file: &'a Path, root: &Path) -> Option<&'a Path> {
    let dirs = || {
        file.ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
    };
    let has_others = dirs().any(|dir| {
        ["Package.swift", "compile_commands.json"]
            .iter()
            .any(|name| dir.join(name).is_file())
    });
    dirs().find(|dir| !has_others && dir.join("buildServer.json").is_file())
}

pub fn missing_notice() -> Notice {
    Notice::warning(tr!(
        "Swift の診断や補完などを使うには、Swift の開発ツールを入れてください（macOS では、Xcode に\
         入っています）。ほかの場所に入れてあれば、「設定…」の「ツールの場所」に足せます",
        "Install the Swift toolchain to get problems, completion, and more for Swift. On macOS, it comes \
         with Xcode. If it is installed elsewhere, add its directory under “Tool locations” in Settings.",
        "Swift의 문제 진단과 자동 완성 등을 사용하려면 Swift 도구 체인을 설치하세요. macOS에서는 \
         Xcode에 포함되어 있습니다. 다른 위치에 설치했다면 설정의 ‘도구 위치’에서 추가할 수 있습니다."
    ))
    .title(tr!(
        "sourcekit-lsp が見つかりません",
        "sourcekit-lsp was not found",
        "sourcekit-lsp를 찾을 수 없습니다"
    ))
}

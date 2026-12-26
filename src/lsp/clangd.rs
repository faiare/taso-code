//! C と C++ の言語サーバー（clangd）の起動と、ファイルごとのコンパイルの指定。
//!
//! 利用者の clangd を使い、ダウンロードはしない。`--query-driver` は渡さない（渡すと、
//! `compile_commands.json` に書かれたコンパイラを動かすようになる）。

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::servers::{Launch, plain};
use crate::localization::tr;
use crate::notifications::Notice;

/// clangd が、`compile_commands.json` などのあるディレクトリに作る索引。
pub const INDEX: &str = ".cache/clangd/index";

/// clangd がコンパイルの指定を読むファイル。どれも、ファイルの上のディレクトリから探す。
const COMPILE_SETTINGS: [&str; 4] = [
    "compile_commands.json",
    "build/compile_commands.json",
    "compile_flags.txt",
    ".clangd",
];

pub fn launch(program: PathBuf) -> Launch {
    // 既定では、要求のたびに標準エラーに記録を書く。
    plain(program, &["--log=error"])
}

/// `language` の種類として開く `path` を、その言語として読ませる設定
/// （`workspace/didChangeConfiguration`）。コンパイルの指定がプロジェクトにあれば、それに任せて `None`。
///
/// 指定がないと、clangd は `languageId` でなく拡張子で決め、`.h` を C++ として読む。
pub fn compile_settings(path: &Path, language: &str) -> Option<Value> {
    let is_settled = path
        .ancestors()
        .skip(1)
        .any(|dir| COMPILE_SETTINGS.iter().any(|name| dir.join(name).is_file()));
    if is_settled {
        return None;
    }
    let read_as = if language == "cpp" { "-xc++" } else { "-xc" };
    let command = json!({
        "workingDirectory": path.parent()?,
        "compilationCommand": ["clang", read_as, path],
    });
    let mut changes = serde_json::Map::new();
    changes.insert(path.to_str()?.to_owned(), command);
    Some(json!({"compilationDatabaseChanges": changes}))
}

pub fn missing_notice() -> Notice {
    Notice::warning(tr!(
        "C と C++ の診断や補完などを使うには、clangd を入れてください（macOS では、Xcode の\
         コマンドラインツールに入っています）。ほかの場所に入れてあれば、「設定…」の「ツールの場所」に足せます",
        "Install clangd to get problems, completion, and more for C and C++. On macOS, it comes with the \
         Xcode command line tools. If it is installed elsewhere, add its directory under “Tool locations” in Settings.",
        "C와 C++의 문제 진단과 자동 완성 등을 사용하려면 clangd를 설치하세요. macOS에서는 Xcode 명령줄 \
         도구에 포함되어 있습니다. 다른 위치에 설치했다면 설정의 ‘도구 위치’에서 추가할 수 있습니다."
    ))
    .title(tr!(
        "clangd が見つかりません",
        "clangd was not found",
        "clangd를 찾을 수 없습니다"
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use serde_json::{Value, json};

    use super::{compile_settings, launch};

    #[test]
    fn clangd_is_started_without_asking_compilers_or_fallback_flags() {
        let launch = launch(PathBuf::from("/usr/bin/clangd"));
        assert!(!launch.args.iter().any(|arg| arg.contains("query-driver")));
        assert_eq!(
            launch.initialization_options.get("fallbackFlags"),
            None::<&Value>
        );
    }

    #[test]
    fn a_file_without_compile_settings_is_read_as_its_language() {
        let dir = tempfile::tempdir().unwrap();
        for (file, language, read_as) in [("a.h", "c", "-xc"), ("a.cpp", "cpp", "-xc++")] {
            let path = dir.path().join(file);
            let settings = compile_settings(&path, language).expect(file);
            let command = &settings["compilationDatabaseChanges"][path.to_str().unwrap()];
            assert_eq!(
                command["compilationCommand"],
                json!(["clang", read_as, path])
            );
        }
    }

    #[test]
    fn compile_settings_of_the_project_are_left_to_clangd() {
        for name in [
            "compile_commands.json",
            "build/compile_commands.json",
            "compile_flags.txt",
            ".clangd",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let settings = dir.path().join(name);
            fs::create_dir_all(settings.parent().unwrap()).unwrap();
            fs::write(&settings, "").unwrap();
            for file in ["a.c", "src/lib/a.c"] {
                assert_eq!(
                    compile_settings(&dir.path().join(file), "c"),
                    None,
                    "{name} {file}"
                );
            }
        }
    }
}

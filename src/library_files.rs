//! プロジェクトの外にある、標準ライブラリと依存のファイルの見分け方。
//!
//! 言語サーバーには、中に持つ標準ライブラリの宣言をキャッシュや一時ディレクトリに書き出し、その
//! 写しを定義の場所として答えるものがある。写しのパスは読んでも意味が分からず、書き換えても
//! 本物は変わらないので、ライブラリの中での名前で見せ、書き換えさせない。

use std::path::{Component, Path, PathBuf};

use gpui_kit::App;

use crate::app_data;
use crate::localization::tr;

/// ダウンロードした言語サーバーを置く、データディレクトリの中の名前。
pub const SERVERS_DIR: &str = "servers";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Library {
    /// ty が書き出した typeshed。
    PythonStubs,
    /// php-taso-lsp が書き出した宣言。
    PhpStubs,
    /// sourcekit-lsp が、モジュールから作った宣言。
    SwiftInterface,
    /// ダウンロードした TypeScript に入っている `lib.*.d.ts`。
    TypeScript,
    /// ダウンロードした言語サーバーの、ほかのファイル。
    LanguageServer,
    Rust,
    Go,
    Dart,
    CargoCrate,
    GoModule,
}

/// ライブラリのファイルと、その中での場所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryFile {
    pub library: Library,
    /// ライブラリの中での、ディレクトリとファイルの名前。
    pub names: Vec<String>,
}

/// パスの途中の並びで見分けるもの。`*` は、どの名前にも合う（ハッシュや番号）。
const MARKS: [(Library, &[&str]); 6] = [
    (
        Library::PythonStubs,
        &["ty", "vendored", "typeshed", "*", "stdlib"],
    ),
    (
        Library::SwiftInterface,
        &["sourcekit-lsp", "GeneratedInterfaces", "*"],
    ),
    (Library::Rust, &["lib", "rustlib", "src", "rust", "library"]),
    (Library::Dart, &["dart-sdk", "lib"]),
    (Library::CargoCrate, &[".cargo", "registry", "src", "*"]),
    (Library::GoModule, &["go", "pkg", "mod"]),
];

/// 言語サーバーが宣言を書き出す場所。
struct Places {
    temporary: PathBuf,
    /// ダウンロードした言語サーバー。保存しないなら `None`。
    servers: Option<PathBuf>,
}

impl Library {
    pub fn label(self) -> &'static str {
        match self {
            Self::PythonStubs => tr!(
                "Python 標準ライブラリ",
                "Python standard library",
                "Python 표준 라이브러리"
            ),
            Self::PhpStubs => tr!(
                "PHP 標準ライブラリ",
                "PHP standard library",
                "PHP 표준 라이브러리"
            ),
            Self::SwiftInterface => {
                tr!("Swift モジュール", "Swift modules", "Swift 모듈")
            }
            Self::TypeScript => tr!(
                "TypeScript 標準ライブラリ",
                "TypeScript standard library",
                "TypeScript 표준 라이브러리"
            ),
            Self::LanguageServer => tr!("言語サーバー", "Language servers", "언어 서버"),
            Self::Rust => tr!(
                "Rust 標準ライブラリ",
                "Rust standard library",
                "Rust 표준 라이브러리"
            ),
            Self::Go => tr!(
                "Go 標準ライブラリ",
                "Go standard library",
                "Go 표준 라이브러리"
            ),
            Self::Dart => tr!("Dart SDK", "Dart SDK", "Dart SDK"),
            Self::CargoCrate => tr!("クレート", "Crates", "크레이트"),
            Self::GoModule => tr!("Go モジュール", "Go modules", "Go 모듈"),
        }
    }

    /// 言語サーバーの持ち物か。書き換えても本物は変わらず、サーバーの答えとずれるだけになる。
    pub fn belongs_to_server(self) -> bool {
        match self {
            Self::PythonStubs
            | Self::PhpStubs
            | Self::SwiftInterface
            | Self::TypeScript
            | Self::LanguageServer => true,
            Self::Rust | Self::Go | Self::Dart | Self::CargoCrate | Self::GoModule => false,
        }
    }
}

/// `path` が標準ライブラリか依存のファイルなら、その中での場所。
pub fn find(path: &Path, cx: &App) -> Option<LibraryFile> {
    let places = Places {
        temporary: std::env::temp_dir(),
        servers: app_data::file(SERVERS_DIR, cx),
    };
    locate(path, &places)
}

/// `path` が、言語サーバーの持ち物か。
pub fn is_server_file(path: &Path, cx: &App) -> bool {
    find(path, cx).is_some_and(|file| file.library.belongs_to_server())
}

fn locate(path: &Path, places: &Places) -> Option<LibraryFile> {
    let found =
        |library, names: Vec<String>| (!names.is_empty()).then_some(LibraryFile { library, names });
    if let Some(rest) = strip(path, &places.temporary.join("php-taso-lsp")) {
        return found(Library::PhpStubs, names(&rest));
    }
    if let Some(rest) = places.servers.as_ref().and_then(|dir| strip(path, dir)) {
        let names = names(&rest);
        return match names.last() {
            Some(name) if is_typescript_lib(name) => found(Library::TypeScript, vec![name.clone()]),
            _ => found(Library::LanguageServer, names),
        };
    }
    let parts = names(path);
    for (library, mark) in MARKS {
        if let Some(start) = parts.windows(mark.len()).position(|part| {
            part.iter()
                .zip(mark)
                .all(|(name, mark)| *mark == "*" || name == mark)
        }) {
            let rest = parts[start + mark.len()..].to_vec();
            return found(library, in_library(library, rest));
        }
    }
    let rest = in_go_root(path)?;
    found(Library::Go, names(&rest))
}

/// `path` の、`dir` から先。サーバーは、シンボリックリンクをたどった後のパスでも答える
/// （macOS の一時ディレクトリは `/var` と `/private/var` の両方で書ける）。
fn strip(path: &Path, dir: &Path) -> Option<PathBuf> {
    path.strip_prefix(dir)
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            let dir = dir.canonicalize().ok()?;
            path.strip_prefix(dir).ok().map(Path::to_path_buf)
        })
}

fn names(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// `lib.d.ts`・`lib.es5.d.ts` など。
fn is_typescript_lib(name: &str) -> bool {
    name.starts_with("lib.") && name.ends_with(".d.ts")
}

/// `library` の中での名前。Swift の宣言は、モジュールと中の組をファイルの名前でつないでいる
/// （`Swift.Math.Integers.swiftinterface`）ので分ける。
fn in_library(library: Library, names: Vec<String>) -> Vec<String> {
    match (library, names.as_slice()) {
        (Library::SwiftInterface, [name]) => name
            .strip_suffix(".swiftinterface")
            .map(|module| module.split('.').map(str::to_owned).collect())
            .unwrap_or(names),
        _ => names,
    }
}

/// Go の標準ライブラリの中での場所。入れた場所の名前は決まっていないので、`src` の隣の `VERSION` で見分ける。
fn in_go_root(path: &Path) -> Option<PathBuf> {
    if path.extension()? != "go" {
        return None;
    }
    let sources = path.ancestors().skip(1).find(|dir| {
        dir.file_name().is_some_and(|name| name == "src")
            && dir.with_file_name("VERSION").is_file()
            && dir.join("builtin/builtin.go").is_file()
    })?;
    path.strip_prefix(sources).ok().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use super::{Library, LibraryFile, Places, locate};

    const SERVERS: &str = "/data/servers";

    fn places(temporary: &Path) -> Places {
        Places {
            temporary: temporary.to_path_buf(),
            servers: Some(PathBuf::from(SERVERS)),
        }
    }

    fn file(library: Library, names: &[&str]) -> LibraryFile {
        LibraryFile {
            library,
            names: names.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    #[test]
    fn library_files_are_named_from_their_library() {
        let places = places(Path::new("/scratch"));
        let cases: [(&str, Library, &[&str]); 9] = [
            (
                "/Users/me/.cache/ty/vendored/typeshed/0f3a/stdlib/os/__init__.pyi",
                Library::PythonStubs,
                &["os", "__init__.pyi"],
            ),
            (
                "/scratch/php-taso-lsp/Core/Core.php",
                Library::PhpStubs,
                &["Core", "Core.php"],
            ),
            // Swift の宣言は、ファイルの名前を分ける。
            (
                "/scratch/sourcekit-lsp/GeneratedInterfaces/123/Swift.Math.Integers.swiftinterface",
                Library::SwiftInterface,
                &["Swift", "Math", "Integers"],
            ),
            // TypeScript の `lib.*.d.ts` は、置き場所を出さない。
            (
                "/data/servers/typescript/7.1.2/package/lib/lib.es5.d.ts",
                Library::TypeScript,
                &["lib.es5.d.ts"],
            ),
            (
                "/data/servers/vue/1.0/index.d.ts",
                Library::LanguageServer,
                &["vue", "1.0", "index.d.ts"],
            ),
            (
                "/Users/me/.rustup/toolchains/x/lib/rustlib/src/rust/library/core/src/option.rs",
                Library::Rust,
                &["core", "src", "option.rs"],
            ),
            (
                "/opt/dart-sdk/lib/core/string.dart",
                Library::Dart,
                &["core", "string.dart"],
            ),
            (
                "/Users/me/.cargo/registry/src/index.crates.io-abc/serde-1.0.0/src/lib.rs",
                Library::CargoCrate,
                &["serde-1.0.0", "src", "lib.rs"],
            ),
            (
                "/Users/me/go/pkg/mod/example.com/a@v1.0.0/a.go",
                Library::GoModule,
                &["example.com", "a@v1.0.0", "a.go"],
            ),
        ];
        for (path, library, names) in cases {
            assert_eq!(
                locate(Path::new(path), &places),
                Some(file(library, names)),
                "{path}"
            );
        }
        for path in [
            "/Users/me/src/app/main.rs",
            "/Users/me/php-taso-lsp/src/a.php",
        ] {
            assert_eq!(locate(Path::new(path), &places), None, "{path}");
        }
    }

    #[test]
    fn stubs_are_recognized_through_a_symlinked_temporary_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().join("real");
        fs::create_dir(&real).expect("create dir");
        let link = dir.path().join("link");
        symlink(&real, &link).expect("symlink");

        let stubs = real.join("php-taso-lsp/Core");
        fs::create_dir_all(&stubs).expect("create dir");
        fs::write(stubs.join("Core.php"), "<?php").expect("write");
        // macOS の一時ディレクトリ自身もシンボリックリンクの先にあるので、たどった後のパスにする。
        let followed = stubs.join("Core.php").canonicalize().expect("canonicalize");

        assert_eq!(
            locate(&followed, &places(&link)),
            Some(file(Library::PhpStubs, &["Core", "Core.php"]))
        );
    }

    #[test]
    fn the_go_standard_library_needs_both_the_version_file_and_the_builtin_package() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("src/builtin")).expect("create dir");
        let version = root.join("VERSION");
        let builtin = root.join("src/builtin/builtin.go");
        let source = root.join("src/fmt/print.go");
        let places = places(Path::new("/scratch"));

        fs::write(&version, "go1.99").expect("write");
        assert_eq!(locate(&source, &places), None);

        fs::write(&builtin, "package builtin").expect("write");
        assert_eq!(
            locate(&source, &places),
            Some(file(Library::Go, &["fmt", "print.go"]))
        );

        fs::remove_file(&version).expect("remove");
        assert_eq!(locate(&source, &places), None);
    }
}

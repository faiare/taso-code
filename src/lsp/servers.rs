//! 言語ごとに使うサーバーと、その見つけ方。
//!
//! どれも、プロジェクトを信頼してからでなければ起動しない（プロジェクトの
//! `node_modules` にあるバイナリや、プロジェクトの設定に従うツールチェーンを実行するため）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerKind {
    RustAnalyzer,
    /// TypeScript 7 以降の `tsc --lsp --stdio`。
    TypeScript,
}

/// サーバーを起動するコマンド。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl ServerKind {
    /// ハイライトの言語の名前（`document::language_for`）から決める。
    pub fn for_language(language: &str) -> Option<Self> {
        match language {
            "rust" => Some(Self::RustAnalyzer),
            "typescript" | "tsx" | "javascript" => Some(Self::TypeScript),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::RustAnalyzer => "rust-analyzer",
            Self::TypeScript => "TypeScript",
        }
    }
}

/// LSP の `languageId`。
pub fn language_id(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("rs") => "rust",
        Some("tsx") => "typescriptreact",
        Some("jsx") => "javascriptreact",
        Some("js" | "mjs" | "cjs") => "javascript",
        _ => "typescript",
    }
}

/// `file` を開くのに使うサーバーを探す。見つからなければ `None`。
///
/// `search_path` は実行ファイルを探すディレクトリ（`PATH` と、GUI から起動したときに
/// `PATH` に入っていないことが多い場所）。
pub fn locate(
    kind: ServerKind,
    file: &Path,
    root: &Path,
    search_path: &[PathBuf],
) -> Option<Launch> {
    let program = match kind {
        ServerKind::RustAnalyzer => find_executable("rust-analyzer", search_path),
        ServerKind::TypeScript => project_typescript(file, root),
    }?;
    Some(launch(kind, program))
}

/// `kind` のサーバーの実行ファイル `program` を起動するコマンド。
pub fn launch(kind: ServerKind, program: PathBuf) -> Launch {
    let args = match kind {
        ServerKind::RustAnalyzer => Vec::new(),
        ServerKind::TypeScript => vec!["--lsp".into(), "--stdio".into()],
    };
    Launch { program, args }
}

/// 実行ファイルを探すディレクトリ。`PATH` の後に、よく使われる場所を足す。
pub fn search_path(path_var: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        path_var.map_or_else(Vec::new, |path| std::env::split_paths(path).collect());
    let extra = home
        .map(|home| home.join(".cargo/bin"))
        .into_iter()
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn find_executable(name: &str, search_path: &[PathBuf]) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    search_path
        .iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&name))
        .find(|path| is_executable(path))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        path.metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// `file` のディレクトリからプロジェクトのルートまでさかのぼり、最初に見つかった
/// TypeScript 7 以降の、OS ごとのパッケージにあるネイティブの `tsc` を返す。
fn project_typescript(file: &Path, root: &Path) -> Option<PathBuf> {
    let start = file.parent()?;
    start
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| native_tsc(&dir.join("node_modules")))
}

fn native_tsc(node_modules: &Path) -> Option<PathBuf> {
    let typescript = node_modules.join("typescript");
    let manifest = std::fs::read_to_string(typescript.join("package.json")).ok()?;
    if typescript_major(&manifest)? < 7 {
        return None;
    }
    let package = format!(
        "@typescript/typescript-{}-{}",
        node_platform()?,
        node_arch()?
    );
    let exe = if cfg!(windows) { "tsc.exe" } else { "tsc" };
    // npm・yarn はパッケージを node_modules の直下に並べる。pnpm は実体の隣に置く。
    let hoisted = node_modules.join(&package);
    let beside_real = typescript
        .canonicalize()
        .ok()
        .and_then(|real| real.parent().map(|dir| dir.join(&package)));
    [Some(hoisted), beside_real]
        .into_iter()
        .flatten()
        .map(|dir| dir.join("lib").join(exe))
        .find(|path| is_executable(path))
}

/// `package.json` の `version` のメジャー番号。
fn typescript_major(manifest: &str) -> Option<u64> {
    let manifest: serde_json::Value = serde_json::from_str(manifest).ok()?;
    manifest
        .get("version")?
        .as_str()?
        .split('.')
        .next()?
        .parse()
        .ok()
}

/// Node の `process.platform` の名前。
fn node_platform() -> Option<&'static str> {
    match std::env::consts::OS {
        "macos" => Some("darwin"),
        "linux" => Some("linux"),
        "windows" => Some("win32"),
        _ => None,
    }
}

/// Node の `process.arch` の名前。
fn node_arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "aarch64" => Some("arm64"),
        "x86_64" => Some("x64"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{
        ServerKind, find_executable, language_id, locate, node_arch, node_platform, search_path,
        typescript_major,
    };

    fn make_executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// `dir/node_modules` に TypeScript `version` と、そのネイティブの `tsc` を置く。
    fn install_typescript(dir: &Path, version: &str) -> PathBuf {
        let node_modules = dir.join("node_modules");
        fs::create_dir_all(node_modules.join("typescript")).unwrap();
        fs::write(
            node_modules.join("typescript/package.json"),
            format!(r#"{{"name":"typescript","version":"{version}"}}"#),
        )
        .unwrap();
        let tsc = node_modules
            .join(format!(
                "@typescript/typescript-{}-{}",
                node_platform().unwrap(),
                node_arch().unwrap()
            ))
            .join("lib/tsc");
        make_executable(&tsc);
        tsc
    }

    #[test]
    fn languages_map_to_servers() {
        assert_eq!(
            ServerKind::for_language("rust"),
            Some(ServerKind::RustAnalyzer)
        );
        assert_eq!(
            ServerKind::for_language("tsx"),
            Some(ServerKind::TypeScript)
        );
        assert_eq!(ServerKind::for_language("php"), None);
        assert_eq!(language_id(Path::new("a.tsx")), "typescriptreact");
        assert_eq!(language_id(Path::new("a.mjs")), "javascript");
    }

    #[test]
    fn finds_typescript_7_in_the_nearest_node_modules() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let tsc = install_typescript(&root, "7.1.2");
        let file = root.join("src/app/main.ts");
        let launch = locate(ServerKind::TypeScript, &file, &root, &[]).unwrap();
        assert_eq!(launch.program, tsc);
        assert_eq!(launch.args, ["--lsp", "--stdio"]);
    }

    #[test]
    fn ignores_typescript_before_7_and_outside_the_project() {
        let outer = tempfile::tempdir().unwrap();
        let outer = outer.path().canonicalize().unwrap();
        install_typescript(&outer, "7.0.0");
        let root = outer.join("project");
        install_typescript(&root, "6.0.2");
        let file = root.join("main.ts");
        assert_eq!(locate(ServerKind::TypeScript, &file, &root, &[]), None);
    }

    #[test]
    fn reads_the_major_version() {
        assert_eq!(typescript_major(r#"{"version":"7.1.2"}"#), Some(7));
        assert_eq!(typescript_major(r#"{"version":"5.9.3"}"#), Some(5));
        assert_eq!(typescript_major("not json"), None);
    }

    #[test]
    fn finds_executables_on_the_search_path_only() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        make_executable(&bin.join("rust-analyzer"));
        fs::write(dir.path().join("rust-analyzer"), "not executable").unwrap();
        assert_eq!(
            find_executable("rust-analyzer", std::slice::from_ref(&bin)),
            Some(bin.join("rust-analyzer"))
        );
        assert_eq!(
            find_executable("rust-analyzer", &[dir.path().to_path_buf()]),
            None
        );
        // 相対パスは探さない（カレントディレクトリのものを拾わない）。
        assert_eq!(
            find_executable("rust-analyzer", &[PathBuf::from("bin")]),
            None
        );
    }

    #[test]
    fn the_search_path_adds_common_locations_after_path() {
        let dirs = search_path(Some("/a:/b".as_ref()), Some(Path::new("/home/u")));
        assert_eq!(
            dirs[..3],
            [
                PathBuf::from("/a"),
                PathBuf::from("/b"),
                PathBuf::from("/home/u/.cargo/bin")
            ]
        );
    }
}

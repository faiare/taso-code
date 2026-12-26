//! 言語ごとに使うサーバーと、その見つけ方。
//!
//! どれも、プロジェクトを信頼してからでなければ起動しない（プロジェクトの
//! `node_modules` にあるバイナリや、プロジェクトの設定に従うツールチェーンを実行するため）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::clangd;
use super::download::{self, Package};
use super::position::Encoding;
use crate::languages;

/// 言語ごとのサーバーの枠。1 つのプロジェクトで、枠ごとに 1 つのサーバーを起動する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerKind {
    RustAnalyzer,
    /// C とそのヘッダー。利用者の clangd だけを使う。
    Clangd,
    /// TypeScript・JavaScript。プロジェクトの TypeScript が 7 以降なら、その `tsc --lsp`。
    /// 6 以前なら vtsls。入っていなければ、ダウンロードした TypeScript 7 の `tsc --lsp`。
    TypeScript,
    Html,
    Css,
    Json,
    /// PHP と Blade（php-taso-lsp）。
    Php,
    /// Laravel のルート・設定・ビューなど（Laravel LSP）。Laravel のアプリでだけ、
    /// php-taso-lsp と並べて使う。
    Laravel,
}

/// サーバーを起動するコマンド。
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// サーバーに尋ねられたときに返す設定（`workspace/configuration`）。
    pub settings: Value,
    /// 初期化のときに渡す設定（`initializationOptions`）。
    pub initialization_options: Value,
}

/// サーバーを探した結果。
#[derive(Debug, PartialEq)]
pub enum Located {
    Ready(Launch),
    /// ダウンロードすれば使える。
    Download(Package),
    /// ダウンロードしてあるが、版が違う。いまの版をダウンロードすれば使える。
    Update(Package),
    /// 動かすのに要るもの（Node.js・PHP）が見つからない。
    NeedsRuntime(&'static str),
    /// 利用者が入れるもの（clangd）が見つからない。
    NotInstalled,
    /// この OS・CPU では使えない。
    Unavailable,
}

impl ServerKind {
    /// ハイライトの言語の名前（`languages::language_for`）から決める。
    pub fn for_language(language: &str) -> Option<Self> {
        match language {
            "rust" => Some(Self::RustAnalyzer),
            "c" => Some(Self::Clangd),
            "typescript" | "tsx" | "javascript" => Some(Self::TypeScript),
            "html" => Some(Self::Html),
            "css" => Some(Self::Css),
            "json" => Some(Self::Json),
            "php" | "blade" => Some(Self::Php),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::RustAnalyzer => "rust-analyzer",
            Self::Clangd => "clangd",
            Self::TypeScript => "TypeScript",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Json => "JSON",
            Self::Php => "php-taso-lsp",
            Self::Laravel => "Laravel LSP",
        }
    }

    /// サーバーが列の数え方を書いていないときの数え方。
    pub fn unstated_encoding(self) -> Encoding {
        match self {
            // LSP の既定の UTF-16 ではなく、バイトで数える。
            Self::Laravel => Encoding::Utf8,
            _ => Encoding::Utf16,
        }
    }

    /// ファイルの見張りをこちらに登録させるか。登録に従って、変わったファイルを知らせる
    /// （`watched_files`）。
    pub fn registers_watchers(self) -> bool {
        matches!(self, Self::RustAnalyzer | Self::Php)
    }

    /// 補完の候補を、スニペットで求めるか。求めると、rust-analyzer と clangd は関数に `()` を、
    /// TypeScript は JSX の属性に `=""` を付ける。ほかは、求めても変わらない。
    pub fn wants_snippets(self) -> bool {
        matches!(self, Self::RustAnalyzer | Self::Clangd | Self::TypeScript)
    }

    /// 進み具合の題 `title` が、プロジェクトの索引を作り始めた知らせか。
    pub fn is_indexing_title(self, title: &str) -> bool {
        self == Self::Php && title == "Indexing workspace"
    }
}

/// `language` の種類として開いている `path` の、LSP の `languageId`。
pub fn language_id(path: &Path, language: &'static str) -> &'static str {
    // 利用者が種類を選んだファイルでは、拡張子は当てにならない。
    if language != languages::language_for(path) {
        return match language {
            "tsx" => "typescriptreact",
            "blade" => "php",
            _ => language,
        };
    }
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("tsx") => "typescriptreact",
        Some("jsx") => "javascriptreact",
        Some("scss") => "scss",
        Some("less") => "less",
        // コメントを書ける JSON。
        Some("jsonc" | "code-workspace") => "jsonc",
        _ if path.file_name() == Some(OsStr::new(".babelrc")) => "jsonc",
        // PHP のサーバーには、Blade も PHP として見せる（中では拡張子で見分ける）。
        _ if super::laravel::is_blade(path) => "php",
        // ほかは、ハイライトの言語の名前と同じ（`composer.lock` など、名前で決まるものも含む）。
        _ => language,
    }
}

/// `file` を開くのに使うサーバーを探す。
///
/// `search_path` は実行ファイルを探すディレクトリ（`PATH` と、GUI から起動したときに
/// `PATH` に入っていないことが多い場所）。`servers_dir` はダウンロードしたサーバーの置き場所。
pub fn locate(
    kind: ServerKind,
    file: &Path,
    root: &Path,
    search_path: &[PathBuf],
    servers_dir: Option<&Path>,
) -> Located {
    let package = match kind {
        ServerKind::RustAnalyzer => {
            if let Some(program) = find_executable("rust-analyzer", search_path) {
                return Located::Ready(rust_analyzer(program));
            }
            Package::RustAnalyzer
        }
        ServerKind::Clangd => {
            return clangd::find(search_path).map_or(Located::NotInstalled, |program| {
                Located::Ready(clangd::launch(program))
            });
        }
        ServerKind::TypeScript => match project_typescript(file, root) {
            Some(ProjectTypeScript::Native(program)) => {
                return Located::Ready(native_typescript(program));
            }
            Some(ProjectTypeScript::Legacy) => Package::Vtsls,
            None => Package::Tsc,
        },
        ServerKind::Html | ServerKind::Css | ServerKind::Json => Package::WebServers,
        ServerKind::Php => Package::PhpTasoLsp,
        ServerKind::Laravel => Package::LaravelLsp,
    };
    let runtime = match find_runtime(package, search_path) {
        Ok(runtime) => runtime,
        Err(label) => return Located::NeedsRuntime(label),
    };
    let Some(artifact) = download::artifact(package) else {
        return Located::Unavailable;
    };
    let Some(servers_dir) = servers_dir else {
        return Located::Download(package);
    };
    match artifact.installed(servers_dir) {
        Some(dir) => Located::Ready(installed_launch(kind, package, &dir, runtime.as_deref())),
        None if artifact.has_other_version(servers_dir) => Located::Update(package),
        None => Located::Download(package),
    }
}

/// `package` を動かすのに要るもの（実行ファイルの名前と、知らせるときの名前）。
fn runtime(package: Package) -> Option<(&'static str, &'static str)> {
    match package {
        Package::RustAnalyzer | Package::Tsc | Package::PhpTasoLsp => None,
        Package::Vtsls | Package::WebServers => Some(("node", "Node.js")),
        // Laravel LSP の本体は PHP なしで動くが、アプリの情報を集めるのに PHP を使う。
        Package::LaravelLsp => Some(("php", "PHP")),
    }
}

/// `dir` にインストールした `package` で、`kind` のサーバーを起動するコマンド。
/// `runtime` は Node・PHP の実行ファイル（要るものだけ）。
pub fn installed_launch(
    kind: ServerKind,
    package: Package,
    dir: &Path,
    runtime: Option<&Path>,
) -> Launch {
    let script = |script: &str, args: &[&str]| Launch {
        program: runtime.map_or_default(Path::to_path_buf),
        args: std::iter::once(dir.join(script).to_string_lossy().into_owned())
            .chain(args.iter().map(|arg| (*arg).to_owned()))
            .collect(),
        settings: Value::Null,
        initialization_options: Value::Null,
    };
    match package {
        Package::RustAnalyzer => rust_analyzer(dir.join("rust-analyzer")),
        Package::Tsc => native_typescript(dir.join("package/lib/tsc")),
        Package::Vtsls => Launch {
            // プロジェクトの TypeScript を使う（使わないと、vtsls に同梱のものになる）。
            settings: json!({"vtsls": {"autoUseWorkspaceTsdk": true}}),
            ..script(
                "node_modules/@vtsls/language-server/bin/vtsls.js",
                &["--stdio"],
            )
        },
        Package::WebServers => {
            let server = match kind {
                ServerKind::Css => "css",
                ServerKind::Json => "json",
                _ => "html",
            };
            Launch {
                // 設定がないと、CSS の検証などをしない。
                settings: json!({
                    "html": {"validate": {"scripts": true, "styles": true}},
                    "css": {"validate": true},
                    "scss": {"validate": true},
                    "less": {"validate": true},
                    "json": {"validate": {"enable": true}},
                }),
                // 渡さないと、整形できることを宣言しない。
                initialization_options: json!({"provideFormatter": true}),
                ..script(
                    &format!(
                        "node_modules/vscode-langservers-extracted/bin/vscode-{server}-language-server"
                    ),
                    &["--stdio"],
                )
            }
        }
        Package::PhpTasoLsp => plain(dir.join("php-taso-lsp"), &[]),
        Package::LaravelLsp => Launch {
            // 既定では、Pest の補完のためのファイルをプロジェクトに書く。
            initialization_options: json!({"pestGenerateDocBlocks": false}),
            ..plain(dir.join("laravel-lsp"), &[])
        },
    }
}

/// `package` を動かすのに要る Node・PHP を探す。要らなければ `Ok(None)`、
/// 見つからなければ `Err(名前)`。
pub fn find_runtime(
    package: Package,
    search_path: &[PathBuf],
) -> Result<Option<PathBuf>, &'static str> {
    match runtime(package) {
        Some((name, label)) => find_executable(name, search_path).map(Some).ok_or(label),
        None => Ok(None),
    }
}

fn rust_analyzer(program: PathBuf) -> Launch {
    Launch {
        // スニペットを求めると、値を返さない関数の後に `;` を足し、`.` の後に式を包む候補
        // （`p.match` など）を大量に加える。
        initialization_options: json!({
            "completion": {"addSemicolonToUnit": false, "postfix": {"enable": false}}
        }),
        ..plain(program, &[])
    }
}

/// TypeScript 7 以降の `tsc`。
fn native_typescript(program: PathBuf) -> Launch {
    // 渡さないと、JSX の属性の候補に `=""` や `={}` を付けない。
    let preferences = json!({"preferences": {"jsxAttributeCompletionStyle": "auto"}});
    Launch {
        settings: json!({"typescript": preferences, "javascript": preferences}),
        ..plain(program, &["--lsp", "--stdio"])
    }
}

pub(super) fn plain(program: PathBuf, args: &[&str]) -> Launch {
    Launch {
        program,
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        settings: Value::Null,
        initialization_options: Value::Null,
    }
}

/// 実行ファイルを探すディレクトリ。`PATH` の後に、よく使われる場所（rustup・Volta・
/// Homebrew）を足す。
pub fn search_path(path_var: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        path_var.map_or_else(Vec::new, |path| std::env::split_paths(path).collect());
    let extra = home
        .into_iter()
        .flat_map(|home| [home.join(".cargo/bin"), home.join(".volta/bin")])
        .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

pub(super) fn find_executable(name: &str, search_path: &[PathBuf]) -> Option<PathBuf> {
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

/// プロジェクトに入っている TypeScript。
enum ProjectTypeScript {
    /// 7 以降の、OS ごとのパッケージにあるネイティブの `tsc`。
    Native(PathBuf),
    /// 6 以前（または、7 以降でもネイティブの `tsc` が見つからない）。
    Legacy,
}

/// `file` のディレクトリからプロジェクトのルートまでさかのぼり、最初に見つかった
/// `node_modules/typescript` を調べる。
fn project_typescript(file: &Path, root: &Path) -> Option<ProjectTypeScript> {
    let start = file.parent()?;
    start
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| installed_typescript(&dir.join("node_modules")))
}

fn installed_typescript(node_modules: &Path) -> Option<ProjectTypeScript> {
    let typescript = node_modules.join("typescript");
    let manifest = std::fs::read_to_string(typescript.join("package.json")).ok()?;
    if typescript_major(&manifest)? < 7 {
        return Some(ProjectTypeScript::Legacy);
    }
    Some(
        native_tsc(node_modules, &typescript)
            .map_or(ProjectTypeScript::Legacy, ProjectTypeScript::Native),
    )
}

fn native_tsc(node_modules: &Path, typescript: &Path) -> Option<PathBuf> {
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

    use serde_json::json;

    use super::{
        Located, ServerKind, find_executable, installed_launch, language_id, locate, node_arch,
        node_platform, search_path, typescript_major,
    };
    use crate::lsp::download::{self, Package};
    use crate::lsp::position::Encoding;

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

    /// 自動で決めた種類での `languageId`。
    fn id(path: &Path) -> &'static str {
        language_id(path, crate::languages::language_for(path))
    }

    #[test]
    fn a_chosen_type_decides_the_language_id_instead_of_the_extension() {
        for (path, language, id) in [
            ("a.scss", "typescript", "typescript"),
            ("a.tsx", "javascript", "javascript"),
            ("a.txt", "tsx", "typescriptreact"),
            ("a.txt", "blade", "php"),
        ] {
            assert_eq!(language_id(Path::new(path), language), id);
        }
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
        assert_eq!(ServerKind::for_language("php"), Some(ServerKind::Php));
        assert_eq!(ServerKind::for_language("blade"), Some(ServerKind::Php));
        assert_eq!(ServerKind::for_language("css"), Some(ServerKind::Css));
        assert_eq!(ServerKind::for_language("c"), Some(ServerKind::Clangd));
        assert_eq!(ServerKind::for_language("toml"), None);
        assert_eq!(id(Path::new("a.h")), "c");
        assert_eq!(id(Path::new("a.scss")), "scss");
        assert_eq!(id(Path::new("a.phtml")), "php");
        // Blade はハイライトだけの言語なので、サーバーには PHP として見せる。
        assert_eq!(id(Path::new("home.blade.php")), "php");
        assert_eq!(id(Path::new("a.tsx")), "typescriptreact");
        assert_eq!(id(Path::new("a.mjs")), "javascript");
        assert_eq!(id(Path::new("a.mts")), "typescript");
        assert_eq!(id(Path::new("a.less")), "less");
        assert_eq!(id(Path::new("composer.lock")), "json");
        assert_eq!(id(Path::new(".babelrc")), "jsonc");
        assert_eq!(id(Path::new("artisan")), "php");
    }

    #[test]
    fn finds_typescript_7_in_the_nearest_node_modules() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let tsc = install_typescript(&root, "7.1.2");
        let file = root.join("src/app/main.ts");
        let Located::Ready(launch) = locate(ServerKind::TypeScript, &file, &root, &[], None) else {
            panic!("TypeScript 7 が見つからない");
        };
        assert_eq!(launch.program, tsc);
        assert_eq!(launch.args, ["--lsp", "--stdio"]);
    }

    #[test]
    fn typescript_before_7_uses_vtsls_which_needs_node() {
        let outer = tempfile::tempdir().unwrap();
        let outer = outer.path().canonicalize().unwrap();
        // プロジェクトの外の TypeScript 7 は使わない。
        install_typescript(&outer, "7.0.0");
        let root = outer.join("project");
        install_typescript(&root, "6.0.2");
        let file = root.join("main.ts");
        let bin = outer.join("bin");
        make_executable(&bin.join("node"));
        assert_eq!(
            locate(
                ServerKind::TypeScript,
                &file,
                &root,
                std::slice::from_ref(&bin),
                None
            ),
            Located::Download(Package::Vtsls)
        );
        assert_eq!(
            locate(ServerKind::TypeScript, &file, &root, &[], None),
            Located::NeedsRuntime("Node.js")
        );
    }

    #[test]
    fn without_typescript_the_native_tsc_is_downloaded() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        assert_eq!(
            locate(
                ServerKind::TypeScript,
                &root.join("app.js"),
                &root,
                &[],
                None
            ),
            Located::Download(Package::Tsc)
        );
    }

    #[test]
    fn installed_vtsls_runs_on_node_with_the_project_typescript() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let root = dir.join("project");
        install_typescript(&root, "5.9.3");
        let bin = dir.join("bin");
        make_executable(&bin.join("node"));
        let servers = dir.join("servers");
        let artifact = download::artifact(Package::Vtsls).unwrap();
        let script = servers
            .join("vtsls")
            .join(artifact.version)
            .join("node_modules/@vtsls/language-server/bin/vtsls.js");
        fs::create_dir_all(script.parent().unwrap()).unwrap();
        fs::write(&script, "").unwrap();
        let Located::Ready(launch) = locate(
            ServerKind::TypeScript,
            &root.join("main.ts"),
            &root,
            std::slice::from_ref(&bin),
            Some(&servers),
        ) else {
            panic!("インストールした vtsls を使わない");
        };
        assert_eq!(launch.program, bin.join("node"));
        assert_eq!(launch.args, [script.to_string_lossy().as_ref(), "--stdio"]);
        assert_eq!(
            launch.settings,
            json!({"vtsls": {"autoUseWorkspaceTsdk": true}})
        );
    }

    #[test]
    fn php_taso_lsp_needs_neither_node_nor_php_and_is_downloaded_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let servers = root.join("servers");
        for file in ["index.php", "home.blade.php"] {
            assert_eq!(
                locate(
                    ServerKind::Php,
                    &root.join(file),
                    &root,
                    &[],
                    Some(&servers)
                ),
                Located::Download(Package::PhpTasoLsp),
                "{file}"
            );
        }
    }

    #[test]
    fn a_server_installed_in_another_version_is_updated() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let servers = root.join("servers");
        let locate = || {
            locate(
                ServerKind::Php,
                &root.join("index.php"),
                &root,
                &[],
                Some(&servers),
            )
        };
        // 途中で終わったインストールの残りは、版に数えない。
        make_executable(&servers.join("php-taso-lsp/.0.0.1-1-0/php-taso-lsp"));
        assert_eq!(locate(), Located::Download(Package::PhpTasoLsp));

        make_executable(&servers.join("php-taso-lsp/0.0.1/php-taso-lsp"));
        assert_eq!(locate(), Located::Update(Package::PhpTasoLsp));
    }

    #[test]
    fn installed_php_taso_lsp_is_run_directly_without_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let servers = root.join("servers");
        let program = servers
            .join("php-taso-lsp")
            .join(download::artifact(Package::PhpTasoLsp).unwrap().version)
            .join("php-taso-lsp");
        make_executable(&program);
        let Located::Ready(launch) = locate(
            ServerKind::Php,
            &root.join("index.php"),
            &root,
            &[],
            Some(&servers),
        ) else {
            panic!("インストールした php-taso-lsp を使わない");
        };
        assert_eq!(launch.program, program);
        assert_eq!(launch.args, [] as [String; 0]);
        assert_eq!(launch.settings, serde_json::Value::Null);
        assert_eq!(launch.initialization_options, serde_json::Value::Null);
    }

    #[test]
    fn laravel_lsp_needs_php_and_is_downloaded_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("routes/web.php");
        assert_eq!(
            locate(ServerKind::Laravel, &file, &root, &[], None),
            Located::NeedsRuntime("PHP")
        );
        let bin = root.join("bin");
        make_executable(&bin.join("php"));
        assert_eq!(
            locate(
                ServerKind::Laravel,
                &file,
                &root,
                std::slice::from_ref(&bin),
                Some(&root.join("servers"))
            ),
            Located::Download(Package::LaravelLsp)
        );
    }

    #[test]
    fn servers_asked_for_snippets_are_told_what_to_leave_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin = root.join("bin");
        make_executable(&bin.join("rust-analyzer"));
        let search_path = std::slice::from_ref(&bin);
        let file = root.join("main.rs");
        let Located::Ready(launch) =
            locate(ServerKind::RustAnalyzer, &file, &root, search_path, None)
        else {
            panic!("rust-analyzer を使わない");
        };
        assert_eq!(launch.args, [] as [String; 0]);
        let completion = &launch.initialization_options["completion"];
        assert_eq!(completion["addSemicolonToUnit"], false);
        assert_eq!(completion["postfix"]["enable"], false);

        let launch = installed_launch(ServerKind::TypeScript, Package::Tsc, &root, None);
        assert_eq!(launch.args, ["--lsp", "--stdio"]);
        for language in ["typescript", "javascript"] {
            let preferences = &launch.settings[language]["preferences"];
            assert_eq!(preferences["jsxAttributeCompletionStyle"], "auto");
        }
    }

    #[test]
    fn installed_laravel_lsp_runs_without_writing_pest_helpers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin = root.join("bin");
        make_executable(&bin.join("php"));
        let servers = root.join("servers");
        let program = servers
            .join("laravel-lsp")
            .join(download::artifact(Package::LaravelLsp).unwrap().version)
            .join("laravel-lsp");
        make_executable(&program);
        let Located::Ready(launch) = locate(
            ServerKind::Laravel,
            &root.join("routes/web.php"),
            &root,
            std::slice::from_ref(&bin),
            Some(&servers),
        ) else {
            panic!("インストールした Laravel LSP を使わない");
        };
        // 本体は、PHP を通さずに起動する。
        assert_eq!(launch.program, program);
        assert_eq!(launch.args, [] as [String; 0]);
        assert_eq!(
            launch.initialization_options,
            json!({"pestGenerateDocBlocks": false})
        );
    }

    #[test]
    fn laravel_lsp_counts_bytes_when_it_does_not_declare_an_encoding() {
        assert_eq!(ServerKind::Laravel.unstated_encoding(), Encoding::Utf8);
        assert_eq!(ServerKind::Php.unstated_encoding(), Encoding::Utf16);
    }

    #[test]
    fn only_php_taso_lsp_reports_indexing() {
        assert!(ServerKind::Php.is_indexing_title("Indexing workspace"));
        assert!(!ServerKind::Php.is_indexing_title("optimising index"));
        assert!(!ServerKind::Laravel.is_indexing_title("Indexing workspace"));
        assert_eq!(ServerKind::Php.name(), "php-taso-lsp");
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

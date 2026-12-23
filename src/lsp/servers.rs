//! 言語ごとに使うサーバーと、その見つけ方。
//!
//! どれも、プロジェクトを信頼してからでなければ起動しない（プロジェクトの
//! `node_modules` にあるバイナリや、プロジェクトの設定に従うツールチェーンを実行するため）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::download::{self, Package};
use super::intelephense;
use super::position::Encoding;
use crate::languages;

/// 言語ごとのサーバーの枠。1 つのプロジェクトで、枠ごとに 1 つのサーバーを起動する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerKind {
    RustAnalyzer,
    /// TypeScript・JavaScript。プロジェクトの TypeScript が 7 以降なら、その `tsc --lsp`。
    /// 6 以前なら vtsls。入っていなければ、ダウンロードした TypeScript 7 の `tsc --lsp`。
    TypeScript,
    Html,
    Css,
    Json,
    /// PHP 全般（Intelephense）。
    Intelephense,
    /// PHP 全般（Phpactor）。Intelephense を使えないときの代わりと、定義の補助に使う。
    Php,
    /// Laravel のルート・設定・ビューなど（Laravel LSP）。Laravel のアプリでだけ、
    /// PHP のサーバーと並べて使う。
    Laravel,
}

/// サーバーを起動するコマンド。
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// 足す環境変数。サーバーが起動する子プロセスにも引き継がれる。
    pub env: Vec<(&'static str, PathBuf)>,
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
    /// 動かすのに要るもの（Node.js・PHP）が見つからない。
    NeedsRuntime(&'static str),
    /// この OS・CPU では使えない。
    Unavailable,
}

impl ServerKind {
    /// ハイライトの言語の名前（`languages::language_for`）から決める。
    pub fn for_language(language: &str) -> Option<Self> {
        match language {
            "rust" => Some(Self::RustAnalyzer),
            "typescript" | "tsx" | "javascript" => Some(Self::TypeScript),
            "html" => Some(Self::Html),
            "css" => Some(Self::Css),
            "json" => Some(Self::Json),
            // Blade を Phpactor に見せるかは、`LanguageServers::kinds_for` で決める。
            "php" | "blade" => Some(Self::Php),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::RustAnalyzer => "rust-analyzer",
            Self::TypeScript => "TypeScript",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Json => "JSON",
            Self::Intelephense => "Intelephense",
            Self::Php => "Phpactor",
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

    /// 進み具合の題 `title` が、プロジェクトの索引を作り始めた知らせか。
    pub fn is_indexing_title(self, title: &str) -> bool {
        match self {
            // 題にはバージョンが入る（「Intelephense (1.18.5) indexing」）。
            Self::Intelephense => title.contains("indexing"),
            Self::Php => title == "Indexing workspace",
            _ => false,
        }
    }

    /// 定義を、名前のある位置でだけ尋ねるか。
    ///
    /// Phpactor は、コメントや空白の位置を尋ねられるとファイル全体を調べ、大きなファイルでは
    /// 数秒かかる。取りやめても途中で止まらず、後の要求を待たせる。
    pub fn defines_names_only(self) -> bool {
        self == Self::Php
    }
}

/// LSP の `languageId`。
pub fn language_id(path: &Path) -> &'static str {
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
        // Laravel LSP には、Blade も PHP として見せる。
        _ if super::laravel::is_blade(path) => "php",
        // ほかは、ハイライトの言語の名前と同じ（`composer.lock` など、名前で決まるものも含む）。
        _ => languages::language_for(path),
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
                return Located::Ready(plain(program, &[]));
            }
            Package::RustAnalyzer
        }
        ServerKind::TypeScript => match project_typescript(file, root) {
            Some(ProjectTypeScript::Native(program)) => {
                return Located::Ready(plain(program, &["--lsp", "--stdio"]));
            }
            Some(ProjectTypeScript::Legacy) => Package::Vtsls,
            None => Package::Tsc,
        },
        ServerKind::Html | ServerKind::Css | ServerKind::Json => Package::WebServers,
        ServerKind::Intelephense => Package::Intelephense,
        ServerKind::Php => Package::Phpactor,
        ServerKind::Laravel => Package::LaravelLsp,
    };
    let runtime = match find_runtime(package, search_path) {
        Ok(runtime) => runtime,
        Err(label) => return Located::NeedsRuntime(label),
    };
    let Some(artifact) = download::artifact(package) else {
        return Located::Unavailable;
    };
    match servers_dir.and_then(|dir| artifact.installed(dir)) {
        Some(dir) => Located::Ready(installed_launch(kind, package, &dir, runtime.as_deref())),
        None => Located::Download(package),
    }
}

/// `package` を動かすのに要るもの（実行ファイルの名前と、知らせるときの名前）。
fn runtime(package: Package) -> Option<(&'static str, &'static str)> {
    match package {
        Package::RustAnalyzer | Package::Tsc => None,
        Package::Vtsls | Package::WebServers | Package::Intelephense => Some(("node", "Node.js")),
        // Laravel LSP の本体は PHP なしで動くが、アプリの情報を集めるのに PHP を使う。
        Package::Phpactor | Package::LaravelLsp => Some(("php", "PHP")),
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
        env: Vec::new(),
        settings: Value::Null,
        initialization_options: Value::Null,
    };
    match package {
        Package::RustAnalyzer => plain(dir.join("rust-analyzer"), &[]),
        Package::Tsc => plain(dir.join("package/lib/tsc"), &["--lsp", "--stdio"]),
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
                ..script(
                    &format!(
                        "node_modules/vscode-langservers-extracted/bin/vscode-{server}-language-server"
                    ),
                    &["--stdio"],
                )
            }
        }
        Package::Intelephense => Launch {
            settings: intelephense::settings(None),
            initialization_options: intelephense::storage(dir),
            ..script("package/lib/intelephense.js", &["--stdio"])
        },
        Package::Phpactor => Launch {
            // 索引の置き場所。設定（`indexer.index_path`）で変えると、診断を調べる子プロセスに
            // 伝わらず、空の索引を見て、ヘルパー関数などをすべて未定義と答える。
            // 除外を変えても作成済みの索引からは消えないので、除外を変えるときはこの名前も変える。
            env: vec![("XDG_CACHE_HOME", dir.join("cache-1"))],
            ..script(
                "phpactor.phar",
                &["language-server", "--config-extra", &phpactor_config(true)],
            )
        },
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

/// `launch` の Phpactor を、診断を調べずに動かす。定義の補助にだけ使うとき、表示しない診断を
/// 編集のたびに別のプロセスで調べさせないため。
pub fn without_phpactor_diagnostics(mut launch: Launch) -> Launch {
    if let Some(config) = launch.args.last_mut() {
        *config = phpactor_config(false);
    }
    launch
}

/// Phpactor に足す設定（JSON）。プロジェクトの `.phpactor.json` の同じ項目より優先される。
fn phpactor_config(diagnostics: bool) -> String {
    let mut config = json!({
        // 既定の値を置き換えるので、既定の 4 つも書く。最後のものは Laravel Idea が生成する、
        // 中身のないクラスで、本物のクラスの代わりに定義として答えてしまう。
        "indexer.exclude_patterns": [
            "/vendor/**/Tests/**/*",
            "/vendor/**/tests/**/*",
            "/vendor/composer/**/*",
            "/vendor/rector/rector/stubs-rector",
            "/vendor/_laravel_idea/**/*",
        ],
    });
    if !diagnostics {
        for moment in ["open", "update", "save"] {
            config[format!("language_server.diagnostics_on_{moment}")] = false.into();
        }
    }
    config.to_string()
}

fn plain(program: PathBuf, args: &[&str]) -> Launch {
    Launch {
        program,
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: Vec::new(),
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
        Located, ServerKind, find_executable, language_id, locate, node_arch, node_platform,
        search_path, typescript_major,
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
        assert_eq!(ServerKind::for_language("toml"), None);
        assert_eq!(language_id(Path::new("a.scss")), "scss");
        assert_eq!(language_id(Path::new("a.phtml")), "php");
        // Blade はハイライトだけの言語なので、サーバーには PHP として見せる。
        assert_eq!(language_id(Path::new("home.blade.php")), "php");
        assert_eq!(language_id(Path::new("a.tsx")), "typescriptreact");
        assert_eq!(language_id(Path::new("a.mjs")), "javascript");
        assert_eq!(language_id(Path::new("a.mts")), "typescript");
        assert_eq!(language_id(Path::new("a.less")), "less");
        assert_eq!(language_id(Path::new("composer.lock")), "json");
        assert_eq!(language_id(Path::new(".babelrc")), "jsonc");
        assert_eq!(language_id(Path::new("artisan")), "php");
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
    fn php_needs_php_on_the_search_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("index.php");
        assert_eq!(
            locate(ServerKind::Php, &file, &root, &[], None),
            Located::NeedsRuntime("PHP")
        );
        let bin = root.join("bin");
        make_executable(&bin.join("php"));
        assert_eq!(
            locate(
                ServerKind::Php,
                &file,
                &root,
                std::slice::from_ref(&bin),
                None
            ),
            Located::Download(Package::Phpactor)
        );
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
    fn phpactor_leaves_generated_laravel_classes_out_of_its_own_index() {
        let launch = super::installed_launch(
            ServerKind::Php,
            Package::Phpactor,
            Path::new("/servers/phpactor"),
            Some(Path::new("/bin/php")),
        );
        assert_eq!(launch.program, Path::new("/bin/php"));
        let [script, command, option, config] = launch.args.as_slice() else {
            panic!("{:?}", launch.args);
        };
        assert_eq!(script, "/servers/phpactor/phpactor.phar");
        assert_eq!([command, option], ["language-server", "--config-extra"]);
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        let excluded = config["indexer.exclude_patterns"].as_array().unwrap();
        assert!(excluded.contains(&"/vendor/_laravel_idea/**/*".into()));
        assert!(excluded.contains(&"/vendor/composer/**/*".into()));
        // 設定で変えると、診断を調べる子プロセスに伝わらない。
        assert!(config.get("indexer.index_path").is_none());
        assert_eq!(
            launch.env,
            [("XDG_CACHE_HOME", PathBuf::from("/servers/phpactor/cache-1"))]
        );
    }

    #[test]
    fn intelephense_needs_node_and_is_downloaded_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("index.php");
        let bin = root.join("bin");
        // PHP があっても、Node.js がなければ動かない。
        make_executable(&bin.join("php"));
        let search_path = std::slice::from_ref(&bin);
        assert_eq!(
            locate(ServerKind::Intelephense, &file, &root, search_path, None),
            Located::NeedsRuntime("Node.js")
        );
        make_executable(&bin.join("node"));
        assert_eq!(
            locate(ServerKind::Intelephense, &file, &root, search_path, None),
            Located::Download(Package::Intelephense)
        );
    }

    #[test]
    fn installed_intelephense_runs_on_node_and_keeps_its_files_in_its_directory() {
        let dir = Path::new("/servers/intelephense/1");
        let launch = super::installed_launch(
            ServerKind::Intelephense,
            Package::Intelephense,
            dir,
            Some(Path::new("/bin/node")),
        );
        assert_eq!(launch.program, Path::new("/bin/node"));
        assert_eq!(
            launch.args,
            [
                "/servers/intelephense/1/package/lib/intelephense.js",
                "--stdio"
            ]
        );
        assert_eq!(launch.settings, crate::lsp::intelephense::settings(None));
        assert_eq!(
            launch.initialization_options,
            json!({
                "storagePath": "/servers/intelephense/1/storage",
                "globalStoragePath": "/servers/intelephense/1/storage"
            })
        );
    }

    #[test]
    fn a_backup_phpactor_differs_only_in_not_making_diagnostics() {
        let launch = super::installed_launch(
            ServerKind::Php,
            Package::Phpactor,
            Path::new("/servers/phpactor"),
            Some(Path::new("/bin/php")),
        );
        let backup = super::without_phpactor_diagnostics(launch.clone());
        assert_eq!(backup.program, launch.program);
        assert_eq!(backup.env, launch.env);
        assert_eq!(backup.args.len(), launch.args.len());
        assert_eq!(backup.args[..3], launch.args[..3]);
        let parse = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
        let mut expected = parse(&launch.args[3]);
        for moment in ["open", "update", "save"] {
            let key = format!("language_server.diagnostics_on_{moment}");
            assert!(expected.get(&key).is_none(), "{key}");
            expected[key] = false.into();
        }
        assert_eq!(parse(&backup.args[3]), expected);
    }

    #[test]
    fn each_php_server_has_its_own_title_for_indexing() {
        assert!(ServerKind::Intelephense.is_indexing_title("Intelephense (1.18.5) indexing"));
        assert!(!ServerKind::Intelephense.is_indexing_title("Intelephense (1.18.5) searching"));
        assert!(ServerKind::Php.is_indexing_title("Indexing workspace"));
        assert!(!ServerKind::Php.is_indexing_title("optimising index"));
        assert!(!ServerKind::Laravel.is_indexing_title("Indexing workspace"));
        assert_eq!(ServerKind::Intelephense.name(), "Intelephense");
        assert_eq!(ServerKind::Php.name(), "Phpactor");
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

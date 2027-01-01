//! 言語ごとに使うサーバーと、その見つけ方。
//!
//! どれも、プロジェクトを信頼してからでなければ起動しない（プロジェクトの
//! `node_modules` にあるバイナリや、プロジェクトの設定に従うツールチェーンを実行するため）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::download::{self, Package};
use super::position::Encoding;
use super::{clangd, content_mappers, dart, developer_tools, laravel, ruby, swift, vue};
use crate::app_data::home_dir;
use crate::languages;

/// 言語ごとのサーバーの枠。1 つのプロジェクトで、枠ごとに 1 つのサーバーを起動する。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerKind {
    RustAnalyzer,
    /// C と C++。利用者の clangd だけを使う。
    Clangd,
    /// TypeScript・JavaScript。プロジェクトの TypeScript が 7 以降なら、その `tsc --lsp`。
    /// 6 以前なら vtsls。入っていなければ、ダウンロードした TypeScript 7 の `tsc --lsp`。
    /// 7.1 以降の `tsc` には、Astro と Svelte のファイルも見せる（`content_mappers.rs`）。
    TypeScript,
    /// Vue（`@vue/language-server`）。型のことは [`Self::VueTypeScript`] に尋ねさせる（`vue.rs`）。
    Vue,
    /// Vue のプラグインを入れた vtsls。Vue のファイルと、TypeScript 6 以前の Vue のプロジェクトの
    /// TypeScript・JavaScript に使う。
    VueTypeScript,
    Html,
    Css,
    Json,
    /// PHP と Blade（php-taso-lsp）。
    Php,
    /// Laravel のルート・設定・ビューなど（Laravel LSP）。Laravel のアプリでだけ、
    /// php-taso-lsp と並べて使う。
    Laravel,
    /// yaml-language-server。スキーマを schemastore.org などから取る。
    Yaml,
    /// Dockerfile（dockerfile-language-server-nodejs）。
    Dockerfile,
    /// シェルスクリプト（bash-taso-lsp）。診断は、利用者の `shellcheck` があるときだけ。
    Bash,
    /// Python（ty）。
    Ty,
    /// TOML（tombi）。スキーマを外から取る。
    Tombi,
    /// Terraform（terraform-ls）。
    Terraform,
    /// GraphQL（gql-taso-lsp）。スキーマは、プロジェクトのファイルと、利用者の取り込んだ
    /// 外部ファイル（`external_files`）から集める。
    GraphQl,
    /// HTML などに書く CSS と Tailwind のクラス名（html-class-taso-lsp）。その言語のサーバーと並べて使う。
    HtmlClass,
    /// Go。利用者の gopls だけを使う。
    Gopls,
    /// Swift。開発ツールに入っている sourcekit-lsp だけを使う。
    SourceKit,
    /// Dart。利用者の SDK に入っているものだけを使う。
    Dart,
    /// Ruby。プロジェクトの Ruby に入っている ruby-lsp だけを使う。
    Ruby,
    /// Lua（EmmyLua）。
    EmmyLua,
    /// Protocol Buffers（protols）。
    Protols,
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
    /// 利用者が入れるもの（clangd・gopls・sourcekit-lsp・Dart の SDK・ruby-lsp）が見つからない。
    NotInstalled,
    /// この OS・CPU では使えない。
    Unavailable,
}

impl ServerKind {
    /// ハイライトの言語の名前（`languages::language_for`）から決める。Astro のように、プロジェクトに
    /// よってサーバーの有無が変わるものは [`language_server`] で決める。
    pub fn for_language(language: &str) -> Option<Self> {
        match language {
            "rust" => Some(Self::RustAnalyzer),
            "c" | "cpp" => Some(Self::Clangd),
            "typescript" | "tsx" | "javascript" => Some(Self::TypeScript),
            "vue" => Some(Self::Vue),
            "html" => Some(Self::Html),
            "css" => Some(Self::Css),
            "json" => Some(Self::Json),
            "php" | "blade" => Some(Self::Php),
            "yaml" => Some(Self::Yaml),
            "containerfile" => Some(Self::Dockerfile),
            "bash" => Some(Self::Bash),
            "python" => Some(Self::Ty),
            "toml" => Some(Self::Tombi),
            "hcl" => Some(Self::Terraform),
            "graphql" => Some(Self::GraphQl),
            "go" => Some(Self::Gopls),
            "swift" => Some(Self::SourceKit),
            "dart" => Some(Self::Dart),
            "ruby" => Some(Self::Ruby),
            "lua" => Some(Self::EmmyLua),
            "proto" => Some(Self::Protols),
            _ => None,
        }
    }

    /// ハイライトの言語が同じでも、このサーバーの扱えない `path` を除く。
    pub fn accepts(self, path: &Path, root: &Path) -> bool {
        let has_extension = |wanted: &str| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case(wanted))
        };
        match self {
            // ShellCheck は zsh を読めない。
            Self::Bash => {
                !has_extension("zsh")
                    && ![".zshrc", ".zprofile", ".zshenv"]
                        .iter()
                        .any(|name| path.file_name() == Some(OsStr::new(name)))
            }
            // Packer や Nomad などの設定で、Terraform の構文ではない。
            Self::Terraform => !has_extension("hcl"),
            // `.swiftinterface` には関数の本体がないので、正しい宣言まで誤りにする。
            Self::SourceKit => {
                !languages::is_swift_interface(path) && swift::has_build_settings(path, root)
            }
            Self::Ruby => ruby::accepts(path),
            _ => true,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::RustAnalyzer => "rust-analyzer",
            Self::Clangd => "clangd",
            Self::TypeScript => "TypeScript",
            Self::Vue => "Vue",
            Self::VueTypeScript => "vtsls",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Json => "JSON",
            Self::Php => "php-taso-lsp",
            Self::Laravel => "Laravel LSP",
            Self::Yaml => "yaml-language-server",
            Self::Dockerfile => "Dockerfile",
            Self::Bash => "bash-taso-lsp",
            Self::Ty => "ty",
            Self::Tombi => "Tombi",
            Self::Terraform => "terraform-ls",
            Self::GraphQl => "gql-taso-lsp",
            Self::HtmlClass => "html-class-taso-lsp",
            Self::Gopls => "gopls",
            Self::SourceKit => "sourcekit-lsp",
            Self::Dart => "Dart",
            Self::Ruby => "ruby-lsp",
            Self::EmmyLua => "EmmyLua",
            Self::Protols => "protols",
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
        // yaml-language-server は、作業フォルダーの変更も受けると宣言せずに引き受けると、初期化の
        // 途中で止まり、設定を尋ねてこない（スキーマの診断も補完も出さない）。
        matches!(
            self,
            Self::RustAnalyzer
                | Self::Php
                | Self::Vue
                | Self::Ty
                | Self::Terraform
                | Self::GraphQl
                | Self::HtmlClass
                | Self::Bash
                | Self::Gopls
                | Self::SourceKit
                | Self::Ruby
                | Self::EmmyLua
        )
    }

    /// ほかのファイルの変更などで診断が変わったら、尋ね直すよう頼んでくるか。
    pub fn refreshes_diagnostics(self) -> bool {
        matches!(
            self,
            Self::Php | Self::GraphQl | Self::Bash | Self::TypeScript
        )
    }

    /// 整形への `null` の答えが、整形しないファイル（構文の誤りがあるものなど）を表すか。直す
    /// ところがなければ、空の一覧を返す。ほかのサーバーは、直すところがないときにも `null` を
    /// 返しうる。
    pub fn declines_formatting_with_null(self) -> bool {
        matches!(self, Self::Php | Self::GraphQl | Self::Bash)
    }

    /// プロジェクトの中に索引を残すなら、パッケージなどのディレクトリから見た場所。
    pub fn project_index(self) -> Option<&'static str> {
        match self {
            Self::Clangd => Some(clangd::INDEX),
            Self::SourceKit => Some(swift::INDEX),
            _ => None,
        }
    }

    /// 整形に使うか。
    pub fn is_formatter(self) -> bool {
        // ty は整形しない。Tombi は、`Cargo.toml` などの表とキーの順番まで変える。
        !matches!(self, Self::Ty | Self::Tombi)
    }

    /// 整形できると宣言していても、実際に動かすのに要るプログラム。
    fn formatting_program(self) -> Option<&'static str> {
        match self {
            Self::Bash => Some("shfmt"),
            Self::Terraform => Some("terraform"),
            Self::Protols => Some("clang-format"),
            _ => None,
        }
    }

    /// `search_path` にあるもので、整形できるか。
    pub fn can_format(self, search_path: &[PathBuf]) -> bool {
        self.is_formatter()
            && self
                .formatting_program()
                .is_none_or(|program| find_executable(program, search_path).is_some())
    }

    /// 一部だけの整形を宣言していれば、使うか。
    pub fn formats_ranges(self) -> bool {
        // ruby-lsp は、いつも宣言するが、RuboCop では何もしない。
        self != Self::Ruby
    }

    /// プロジェクトの中のシンボルを、名前で探すのに使うか。
    pub fn finds_symbols(self) -> bool {
        // protols は、最初に尋ねられたときにプロジェクトのすべてのファイルを読み、その間はほかの
        // 要求に答えない（7,500 ファイルで 30 秒）。
        self != Self::Protols
    }

    /// 補完の候補を、スニペットで求めるか。求めると、rust-analyzer・clangd・gopls・Dart は
    /// 関数に `()` を、TypeScript は JSX の属性に `=""` を付ける。sourcekit-lsp は、求めると
    /// 引数に型の名前を入れるので求めない。ほかは、求めても変わらない。
    pub fn wants_snippets(self) -> bool {
        matches!(
            self,
            Self::RustAnalyzer
                | Self::Clangd
                | Self::TypeScript
                | Self::VueTypeScript
                | Self::Gopls
                | Self::Dart
        )
    }

    /// 数字で始まる語の途中でも、補完を尋ねるか。`p-4` のように、`-` の後に数の続く名前を答えるもの。
    pub fn completes_numbers(self) -> bool {
        self == Self::HtmlClass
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
            _ => plain_id(language),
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
        Some("tfvars") => "terraform-vars",
        // ほかは、拡張子によらない（`composer.lock` など、名前で決まるものも含む）。
        _ => plain_id(language),
    }
}

/// ハイライトの言語の名前 `language` の、`languageId`。
fn plain_id(language: &'static str) -> &'static str {
    match language {
        // PHP のサーバーには、Blade も PHP として見せる（中では拡張子で見分ける）。
        "blade" => "php",
        "bash" => "shellscript",
        "containerfile" => "dockerfile",
        "hcl" => "terraform",
        _ => language,
    }
}

/// `file` を開くのに使うサーバーを探す。
///
/// `search_path` は実行ファイルを探すディレクトリ（`PATH` と、GUI から起動したときに
/// `PATH` に入っていないことが多い場所）。`root` は `LanguageServers::root_for`。`servers_dir` はダウンロードしたサーバーの置き場所。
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
            return installed_by_user(developer_tools::find("clangd", search_path), clangd::launch);
        }
        ServerKind::Gopls => {
            return installed_by_user(find_executable("gopls", search_path), gopls);
        }
        ServerKind::SourceKit => {
            return installed_by_user(
                developer_tools::find("sourcekit-lsp", search_path),
                |program| plain(program, &[]),
            );
        }
        ServerKind::Dart => {
            return installed_by_user(
                dart::find(file, root, search_path, home_dir().as_deref()),
                dart::launch,
            );
        }
        ServerKind::Ruby => {
            return ruby::locate(root, &ruby::search_path(search_path, home_dir().as_deref()));
        }
        ServerKind::TypeScript => match project_typescript(file, root) {
            Some(ProjectTypeScript {
                native: Some(program),
                ..
            }) => return Located::Ready(native_typescript(program)),
            Some(_) => Package::Vtsls,
            None => Package::Tsc,
        },
        ServerKind::Vue | ServerKind::VueTypeScript => Package::VueServers,
        ServerKind::Html | ServerKind::Css | ServerKind::Json => Package::WebServers,
        ServerKind::Php => Package::PhpTasoLsp,
        ServerKind::Laravel => Package::LaravelLsp,
        ServerKind::Yaml => Package::YamlServer,
        ServerKind::Dockerfile => Package::DockerfileServer,
        ServerKind::Bash => Package::BashTasoLsp,
        ServerKind::Ty => {
            if let Some(program) = find_executable("ty", search_path) {
                return Located::Ready(plain(program, &["server"]));
            }
            Package::Ty
        }
        ServerKind::Tombi => {
            if let Some(program) = find_executable("tombi", search_path) {
                return Located::Ready(plain(program, &["lsp"]));
            }
            Package::Tombi
        }
        ServerKind::Terraform => {
            if let Some(program) = find_executable("terraform-ls", search_path) {
                return Located::Ready(plain(program, &["serve"]));
            }
            Package::TerraformLs
        }
        ServerKind::EmmyLua => {
            if let Some(program) = find_executable("emmylua_ls", search_path) {
                return Located::Ready(plain(program, &[]));
            }
            Package::EmmyLua
        }
        ServerKind::Protols => {
            if let Some(program) = find_executable("protols", search_path) {
                return Located::Ready(plain(program, &[]));
            }
            Package::Protols
        }
        ServerKind::GraphQl => Package::GqlTasoLsp,
        ServerKind::HtmlClass => Package::HtmlClassTasoLsp,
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
        Some(dir) => Located::Ready(installed_launch(
            kind,
            package,
            &dir,
            runtime.as_deref(),
            root,
        )),
        None if artifact.has_other_version(servers_dir) => Located::Update(package),
        None => Located::Download(package),
    }
}

/// 利用者が入れるサーバーを探した結果。
fn installed_by_user(program: Option<PathBuf>, launch: impl FnOnce(PathBuf) -> Launch) -> Located {
    program.map_or(Located::NotInstalled, |program| {
        Located::Ready(launch(program))
    })
}

/// `package` を動かすのに要るもの（実行ファイルの名前と、知らせるときの名前）。
fn runtime(package: Package) -> Option<(&'static str, &'static str)> {
    match package {
        Package::RustAnalyzer
        | Package::Tsc
        | Package::PhpTasoLsp
        | Package::Ty
        | Package::Tombi
        | Package::TerraformLs
        | Package::GqlTasoLsp
        | Package::HtmlClassTasoLsp
        | Package::BashTasoLsp
        | Package::EmmyLua
        | Package::Protols => None,
        Package::Vtsls
        | Package::VueServers
        | Package::WebServers
        | Package::YamlServer
        | Package::DockerfileServer => Some(("node", "Node.js")),
        // Laravel LSP の本体は PHP なしで動くが、アプリの情報を集めるのに PHP を使う。
        Package::LaravelLsp => Some(("php", "PHP")),
    }
}

/// `dir` にインストールした `package` で、`kind` のサーバーを起動するコマンド。
/// `runtime` は Node・PHP の実行ファイル（要るものだけ）、`root` はプロジェクトのルート。
pub fn installed_launch(
    kind: ServerKind,
    package: Package,
    dir: &Path,
    runtime: Option<&Path>,
    root: &Path,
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
            settings: vtsls_settings(&json!({"autoUseWorkspaceTsdk": true})),
            ..script(
                "node_modules/@vtsls/language-server/bin/vtsls.js",
                &["--stdio"],
            )
        },
        Package::VueServers if kind == ServerKind::VueTypeScript => Launch {
            settings: vue_typescript_settings(dir, root),
            ..script(
                "node_modules/@vtsls/language-server/bin/vtsls.js",
                &["--stdio"],
            )
        },
        Package::VueServers => script(
            "node_modules/@vue/language-server/bin/vue-language-server.js",
            &["--stdio"],
        ),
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
            initialization_options: json!({
                // 既定では、Pest の補完のためのファイルをプロジェクトに書く。
                "pestGenerateDocBlocks": false,
                "phpCommand": laravel::php_command(runtime.unwrap_or(Path::new("php"))),
            }),
            ..plain(dir.join("laravel-lsp"), &[])
        },
        Package::YamlServer => Launch {
            settings: yaml_settings(),
            ..script(
                "node_modules/yaml-language-server/bin/yaml-language-server",
                &["--stdio"],
            )
        },
        Package::DockerfileServer => script(
            "node_modules/dockerfile-language-server-nodejs/bin/docker-langserver",
            &["--stdio"],
        ),
        Package::BashTasoLsp => plain(dir.join("bash-taso-lsp"), &[]),
        Package::Ty => plain(dir.join("ty"), &["server"]),
        Package::Tombi => plain(dir.join("tombi"), &["lsp"]),
        Package::TerraformLs => plain(dir.join("terraform-ls"), &["serve"]),
        Package::GqlTasoLsp => plain(dir.join("gql-taso-lsp"), &[]),
        Package::HtmlClassTasoLsp => plain(dir.join("html-class-taso-lsp"), &[]),
        Package::EmmyLua => plain(dir.join("emmylua_ls"), &[]),
        Package::Protols => plain(dir.join("protols"), &[]),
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

fn gopls(program: PathBuf) -> Launch {
    Launch {
        initialization_options: json!({
            // スニペットを求めると、`.` の後に式を包む候補（`x.print!` など）を加える。
            "experimentalPostfixCompletions": false,
            // 渡さないと、インレイヒントを何も出さない。
            "hints": {
                "assignVariableTypes": true,
                "compositeLiteralFields": true,
                "constantValues": true,
                "functionTypeParameters": true,
                "parameterNames": true,
                "rangeVariableTypes": true,
            },
        }),
        ..plain(program, &[])
    }
}

/// yaml-language-server の設定。渡さないと、検証も整形もしない。
fn yaml_settings() -> Value {
    /// 渡さないと誤りにする、よく使われるファイルの独自のタグ。名前と、付ける値の種類。
    const TAGS: [(&str, &[&str]); 22] = [
        // CloudFormation。
        ("!And", &["sequence"]),
        ("!Base64", &["scalar", "mapping"]),
        ("!Cidr", &["sequence"]),
        ("!Condition", &["scalar"]),
        ("!Equals", &["sequence"]),
        ("!FindInMap", &["sequence"]),
        ("!GetAtt", &["scalar", "sequence"]),
        ("!GetAZs", &["scalar", "mapping"]),
        ("!If", &["sequence"]),
        ("!ImportValue", &["scalar", "mapping"]),
        ("!Join", &["sequence"]),
        ("!Not", &["sequence"]),
        ("!Or", &["sequence"]),
        ("!Ref", &["scalar"]),
        ("!Select", &["sequence"]),
        ("!Split", &["sequence"]),
        ("!Sub", &["scalar", "sequence"]),
        ("!Transform", &["mapping"]),
        // GitLab CI。
        ("!reference", &["sequence"]),
        // Compose。
        ("!override", &["sequence", "mapping"]),
        ("!reset", &["scalar", "sequence", "mapping"]),
        // MkDocs など。
        ("!ENV", &["scalar", "sequence"]),
    ];
    let tags: Vec<String> = TAGS
        .iter()
        .flat_map(|(tag, kinds)| kinds.iter().map(move |kind| format!("{tag} {kind}")))
        .collect();
    json!({"yaml": {
        "validate": true,
        "completion": true,
        "hover": true,
        "format": {"enable": true},
        "customTags": tags,
    }})
}

/// `dir` に入れた Vue のプラグインを、vtsls の tsserver に読ませる設定。
fn vue_typescript_settings(dir: &Path, root: &Path) -> Value {
    vtsls_settings(&json!({
        "autoUseWorkspaceTsdk": !has_typescript_too_old_for_vue(root),
        "tsserver": {"globalPlugins": [{
            "name": "@vue/typescript-plugin",
            "location": dir.join("node_modules/@vue/language-server"),
            "languages": ["vue"],
            "configNamespace": "typescript",
            // 渡さないと、プロジェクトの TypeScript を使うときに読まない。
            "enableForWorkspaceTypeScriptVersions": true,
        }]},
    }))
}

/// vtsls が使おうとする、プロジェクトの TypeScript が、Vue のプラグインの作るコード（`satisfies` を
/// 使う）を読めない 4.8 以前か。そのときは、vtsls に同梱のものを使わせる。
fn has_typescript_too_old_for_vue(root: &Path) -> bool {
    std::fs::read_to_string(root.join("node_modules/typescript/package.json"))
        .ok()
        .and_then(|manifest| typescript_version(&manifest))
        .is_some_and(|version| version < (4, 9))
}

/// TypeScript・JavaScript の `file` に使うサーバー。
///
/// TypeScript 6 以前の Vue のプロジェクトでは、Vue のファイルと同じ vtsls にまとめる。プロジェクトを
/// 2 重に読み込まずに済み、Vue のファイルとの間の参照もつながる。
pub fn typescript_kind(file: &Path, root: &Path) -> ServerKind {
    installed_typescript_kind(file, root).unwrap_or(ServerKind::TypeScript)
}

/// [`typescript_kind`] と同じ。プロジェクトに TypeScript が入っていなければ `None`。
pub fn installed_typescript_kind(file: &Path, root: &Path) -> Option<ServerKind> {
    let is_legacy = project_typescript(file, root)?.native.is_none();
    Some(if is_legacy && vue::uses_vue(file, root) {
        ServerKind::VueTypeScript
    } else {
        ServerKind::TypeScript
    })
}

/// `language` として開く `file` の言語のサーバー。
pub fn language_server(language: &str, file: &Path, root: &Path) -> Option<ServerKind> {
    match language {
        _ if content_mappers::is_mapped(language) => {
            reads_content_mappers(file, root).then_some(ServerKind::TypeScript)
        }
        _ => ServerKind::for_language(language),
    }
}

/// `file` に使う TypeScript が、`.astro` などをほかのプログラムに変換させて読める 7.1 以降か。
/// プロジェクトに入っていなければ、ダウンロードするものを使うので `true`。
fn reads_content_mappers(file: &Path, root: &Path) -> bool {
    project_typescript(file, root).is_none_or(|typescript| {
        typescript.native.is_some()
            && version_numbers(&typescript.version).is_some_and(|version| version >= (7, 1))
    })
}

/// TypeScript に出させるインレイヒント。渡さないと、何も出さない。
///
/// 出すかどうかの設定は、尋ねるかどうかで効かせる（サーバーの設定は、起動した後に変えない）。
fn typescript_hints() -> Value {
    json!({
        // 変数を渡す引数には出さない（名前から分かることが多く、行が長くなる）。
        "parameterNames": {"enabled": "literals"},
        "parameterTypes": {"enabled": true},
        "variableTypes": {"enabled": true},
        "propertyDeclarationTypes": {"enabled": true},
        "functionLikeReturnTypes": {"enabled": true},
        "enumMemberValues": {"enabled": true},
    })
}

/// vtsls の設定 `vtsls` に、TypeScript と JavaScript のヒントの設定を足す。
fn vtsls_settings(vtsls: &Value) -> Value {
    let language = json!({"inlayHints": typescript_hints()});
    json!({"vtsls": vtsls, "typescript": language, "javascript": language})
}

/// TypeScript 7 以降の `tsc`。
fn native_typescript(program: PathBuf) -> Launch {
    let preferences = json!({
        // 渡さないと、JSX の属性の候補に `=""` や `={}` を付けない。
        "preferences": {"jsxAttributeCompletionStyle": "auto"},
        "inlayHints": typescript_hints(),
    });
    Launch {
        settings: json!({"typescript": preferences, "javascript": preferences}),
        // `tsconfig.json` の `contentMappers` に書かれたプログラムを動かす（`.astro` などを読む）。
        initialization_options: json!({"runExternalCode": true}),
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

/// 実行ファイルを探すディレクトリ。`PATH` の後に、よく使われる場所（rustup・Volta・Go・
/// Homebrew・Flutter）を足す。
pub fn search_path(path_var: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        path_var.map_or_else(Vec::new, |path| std::env::split_paths(path).collect());
    let extra =
        home.into_iter()
            .flat_map(|home| [".cargo/bin", ".volta/bin", "go/bin"].map(|dir| home.join(dir)))
            .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/go/bin"].map(PathBuf::from))
            .chain(home.into_iter().flat_map(|home| {
                ["develop/flutter/bin", "fvm/default/bin"].map(|dir| home.join(dir))
            }));
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

pub fn find_executable(name: &str, search_path: &[PathBuf]) -> Option<PathBuf> {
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

pub(super) fn is_executable(path: &Path) -> bool {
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
#[derive(Clone, PartialEq, Eq)]
pub struct ProjectTypeScript {
    version: String,
    /// 7 以降の、OS ごとのパッケージにあるネイティブの `tsc`。6 以前か、見つからなければ `None`。
    native: Option<PathBuf>,
}

/// `file` のディレクトリからプロジェクトのルートまでさかのぼり、最初に見つかった
/// `node_modules/typescript` を調べる。
pub fn project_typescript(file: &Path, root: &Path) -> Option<ProjectTypeScript> {
    let start = file.parent()?;
    start
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| installed_typescript(&dir.join("node_modules")))
}

fn installed_typescript(node_modules: &Path) -> Option<ProjectTypeScript> {
    let typescript = node_modules.join("typescript");
    let manifest = std::fs::read_to_string(typescript.join("package.json")).ok()?;
    let (major, _) = typescript_version(&manifest)?;
    Some(ProjectTypeScript {
        version: manifest_version(&manifest)?,
        native: (major >= 7)
            .then(|| native_tsc(node_modules, &typescript))
            .flatten(),
    })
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

/// `package.json` の `version`。
fn manifest_version(manifest: &str) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_str(manifest).ok()?;
    Some(manifest.get("version")?.as_str()?.to_owned())
}

/// `package.json` の `version` の、メジャーとマイナーの番号。
fn typescript_version(manifest: &str) -> Option<(u64, u64)> {
    version_numbers(&manifest_version(manifest)?)
}

/// `version` の、メジャーとマイナーの番号。
fn version_numbers(version: &str) -> Option<(u64, u64)> {
    let mut numbers = version.split('.');
    let major = numbers.next()?.parse().ok()?;
    let minor = numbers.next().and_then(|minor| minor.parse().ok());
    Some((major, minor.unwrap_or(0)))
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
        Located, ServerKind, find_executable, installed_launch, language_id, language_server,
        locate, node_arch, node_platform, search_path, typescript_kind, typescript_version,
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
        assert_eq!(ServerKind::for_language("nginx"), None);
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
    fn astro_and_svelte_have_a_server_only_with_typescript_7_1_or_later_or_without_typescript() {
        let find = |language: &str, version: Option<&str>| {
            let project = tempfile::tempdir().unwrap();
            let root = project.path().canonicalize().unwrap();
            if let Some(version) = version {
                install_typescript(&root, version);
            }
            language_server(language, &root.join(format!("src/a.{language}")), &root)
        };
        for language in ["astro", "svelte"] {
            for version in [None, Some("7.1.0"), Some("7.1.2"), Some("8.0.0")] {
                assert_eq!(
                    find(language, version),
                    Some(ServerKind::TypeScript),
                    "{language} {version:?}"
                );
            }
            for version in ["7.0.2", "6.0.2", "5.9.3"] {
                assert_eq!(find(language, Some(version)), None, "{language} {version}");
            }
        }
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
        assert_eq!(
            launch.initialization_options,
            json!({"runExternalCode": true})
        );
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
            launch.settings["vtsls"],
            json!({"autoUseWorkspaceTsdk": true})
        );
        // 渡さないと、インレイヒントを出さない。
        for language in ["typescript", "javascript"] {
            let hints = &launch.settings[language]["inlayHints"];
            assert_eq!(hints["variableTypes"]["enabled"], json!(true));
        }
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
    fn graphql_files_are_shown_to_gql_taso_lsp_as_graphql() {
        for file in ["schema.graphqls", "q.graphql", "q.gql"] {
            let path = Path::new(file);
            let language = crate::languages::language_for(path);
            assert_eq!(
                ServerKind::for_language(language),
                Some(ServerKind::GraphQl),
                "{file}"
            );
            assert_eq!(id(path), "graphql", "{file}");
        }
        assert_eq!(ServerKind::GraphQl.name(), "gql-taso-lsp");
    }

    #[test]
    fn gql_taso_lsp_is_downloaded_even_if_the_search_path_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin = root.join("bin");
        make_executable(&bin.join("gql-taso-lsp"));
        let servers = root.join("servers");
        // Node も PHP もなくてよい。
        for search_path in [&[][..], std::slice::from_ref(&bin)] {
            assert_eq!(
                locate(
                    ServerKind::GraphQl,
                    &root.join("q.graphql"),
                    &root,
                    search_path,
                    Some(&servers)
                ),
                Located::Download(Package::GqlTasoLsp)
            );
        }
    }

    #[test]
    fn installed_gql_taso_lsp_is_run_directly_without_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let servers = root.join("servers");
        let program = servers
            .join("gql-taso-lsp")
            .join(download::artifact(Package::GqlTasoLsp).unwrap().version)
            .join("gql-taso-lsp");
        make_executable(&program);
        let Located::Ready(launch) = locate(
            ServerKind::GraphQl,
            &root.join("q.graphql"),
            &root,
            &[],
            Some(&servers),
        ) else {
            panic!("インストールした gql-taso-lsp を使わない");
        };
        assert_eq!(launch.program, program);
        assert_eq!(launch.args, [] as [String; 0]);
        assert_eq!(launch.settings, serde_json::Value::Null);
        assert_eq!(launch.initialization_options, serde_json::Value::Null);
    }

    #[test]
    fn gql_taso_lsp_watches_through_the_app_and_formats_without_snippets() {
        assert!(ServerKind::GraphQl.registers_watchers());
        assert!(ServerKind::GraphQl.can_format(&[]));
        assert!(!ServerKind::GraphQl.wants_snippets());
    }

    #[test]
    fn bash_taso_lsp_is_downloaded_without_node_and_run_directly() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let servers = root.join("servers");
        let find = || {
            locate(
                ServerKind::Bash,
                &root.join("a.sh"),
                &root,
                &[],
                Some(&servers),
            )
        };
        assert_eq!(find(), Located::Download(Package::BashTasoLsp));

        let program = servers
            .join("bash-taso-lsp")
            .join(download::artifact(Package::BashTasoLsp).unwrap().version)
            .join("bash-taso-lsp");
        make_executable(&program);
        let Located::Ready(launch) = find() else {
            panic!("インストールした bash-taso-lsp を使わない");
        };
        assert_eq!(launch.program, program);
        assert_eq!(launch.args, [] as [String; 0]);
        assert_eq!(launch.settings, serde_json::Value::Null);
        assert_eq!(launch.initialization_options, serde_json::Value::Null);
    }

    #[test]
    fn bash_taso_lsp_asks_for_watching_and_new_diagnostics() {
        assert_eq!(ServerKind::Bash.name(), "bash-taso-lsp");
        assert!(ServerKind::Bash.registers_watchers());
        assert!(ServerKind::Bash.refreshes_diagnostics());
        assert!(ServerKind::Bash.declines_formatting_with_null());
        assert!(!ServerKind::Bash.wants_snippets());
    }

    #[test]
    fn html_class_taso_lsp_is_downloaded_even_if_the_search_path_has_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin = root.join("bin");
        make_executable(&bin.join("html-class-taso-lsp"));
        let servers = root.join("servers");
        assert_eq!(ServerKind::HtmlClass.name(), "html-class-taso-lsp");
        assert_eq!(
            locate(
                ServerKind::HtmlClass,
                &root.join("index.html"),
                &root,
                std::slice::from_ref(&bin),
                Some(&servers)
            ),
            Located::Download(Package::HtmlClassTasoLsp)
        );
    }

    #[test]
    fn installed_html_class_taso_lsp_is_run_directly_without_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let servers = root.join("servers");
        let program = servers
            .join("html-class-taso-lsp")
            .join(
                download::artifact(Package::HtmlClassTasoLsp)
                    .unwrap()
                    .version,
            )
            .join("html-class-taso-lsp");
        make_executable(&program);
        let Located::Ready(launch) = locate(
            ServerKind::HtmlClass,
            &root.join("index.html"),
            &root,
            &[],
            Some(&servers),
        ) else {
            panic!("インストールした html-class-taso-lsp を使わない");
        };
        assert_eq!(launch.program, program);
        assert!(launch.args.is_empty(), "{:?}", launch.args);
    }

    #[test]
    fn only_html_class_taso_lsp_is_asked_in_the_middle_of_numbers() {
        assert!(ServerKind::HtmlClass.registers_watchers());
        assert!(ServerKind::HtmlClass.completes_numbers());
        assert!(!ServerKind::HtmlClass.wants_snippets());
        for kind in [ServerKind::Html, ServerKind::Css, ServerKind::TypeScript] {
            assert!(!kind.completes_numbers(), "{kind:?}");
        }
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

        let launch = installed_launch(ServerKind::TypeScript, Package::Tsc, &root, None, &root);
        assert_eq!(launch.args, ["--lsp", "--stdio"]);
        assert_eq!(
            launch.initialization_options,
            json!({"runExternalCode": true})
        );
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
            json!({
                "pestGenerateDocBlocks": false,
                "phpCommand": super::laravel::php_command(&bin.join("php"))
            })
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
        assert_eq!(typescript_version(r#"{"version":"7.1.2"}"#), Some((7, 1)));
        assert_eq!(typescript_version(r#"{"version":"5.9.3"}"#), Some((5, 9)));
        assert_eq!(typescript_version("not json"), None);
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

    #[test]
    fn the_added_languages_map_to_their_servers() {
        for (language, kind) in [
            ("yaml", ServerKind::Yaml),
            ("containerfile", ServerKind::Dockerfile),
            ("bash", ServerKind::Bash),
            ("python", ServerKind::Ty),
            ("toml", ServerKind::Tombi),
            ("hcl", ServerKind::Terraform),
            ("graphql", ServerKind::GraphQl),
            ("go", ServerKind::Gopls),
            ("swift", ServerKind::SourceKit),
            ("c", ServerKind::Clangd),
            ("cpp", ServerKind::Clangd),
            ("ruby", ServerKind::Ruby),
        ] {
            assert_eq!(ServerKind::for_language(language), Some(kind), "{language}");
        }
    }

    #[test]
    fn zsh_files_and_other_hcl_files_are_left_out() {
        let root = Path::new("/project");
        for (kind, file, accepted) in [
            (ServerKind::Bash, "a.sh", true),
            (ServerKind::Bash, ".bashrc", true),
            (ServerKind::Bash, "a.zsh", false),
            (ServerKind::Bash, ".zshrc", false),
            (ServerKind::Bash, ".zprofile", false),
            (ServerKind::Bash, ".zshenv", false),
            (ServerKind::Terraform, "main.tf", true),
            (ServerKind::Terraform, "x.tfvars", true),
            (ServerKind::Terraform, "a.hcl", false),
        ] {
            assert_eq!(kind.accepts(&root.join(file), root), accepted, "{file}");
        }
    }

    #[test]
    fn swift_files_are_accepted_only_under_build_settings_in_the_project() {
        for settings in ["Package.swift", "buildServer.json", "compile_commands.json"] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("project");
            fs::create_dir_all(root.join("app/Sources")).unwrap();
            fs::create_dir_all(root.join("other")).unwrap();
            let accepts =
                |file: &str| ServerKind::SourceKit.accepts(&root.join(file), root.as_path());
            // プロジェクトの外の設定は数えない。
            fs::write(dir.path().join(settings), "").unwrap();
            assert!(!accepts("app/Sources/main.swift"), "{settings}");

            fs::write(root.join("app").join(settings), "").unwrap();
            assert!(accepts("app/Sources/main.swift"), "{settings}");
            assert!(accepts("app/main.swift"), "{settings}");
            assert!(!accepts("other/main.swift"), "{settings}");

            fs::write(root.join(settings), "").unwrap();
            assert!(accepts("other/main.swift"), "{settings}");
        }
    }

    #[test]
    fn swift_interfaces_are_not_shown_to_sourcekit_lsp() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("Package.swift"), "").unwrap();
        let accepts = |file: &str| ServerKind::SourceKit.accepts(&root.join(file), root);
        assert!(accepts("main.swift"));
        // 関数の本体がないので、正しい宣言まで誤りにされる。
        for file in ["Foundation.swiftinterface", "Foundation.SWIFTINTERFACE"] {
            assert!(!accepts(file), "{file}");
        }
    }

    #[test]
    fn the_added_languages_have_their_own_language_ids() {
        for (path, expected) in [
            ("a.sh", "shellscript"),
            ("Dockerfile", "dockerfile"),
            ("main.tf", "terraform"),
            ("x.tfvars", "terraform-vars"),
            ("a.cpp", "cpp"),
            ("a.py", "python"),
            ("a.go", "go"),
            ("Gemfile", "ruby"),
        ] {
            assert_eq!(id(Path::new(path)), expected, "{path}");
        }
        // 利用者が種類を選び直したファイル。
        for (language, expected) in [
            ("bash", "shellscript"),
            ("containerfile", "dockerfile"),
            ("hcl", "terraform"),
        ] {
            assert_eq!(language_id(Path::new("a.txt"), language), expected);
        }
    }

    /// `name` を置いた `root` の下の探すディレクトリで、`kind` のサーバーを探す。
    fn located_with(kind: ServerKind, root: &Path, names: &[&str]) -> Located {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for name in names {
            make_executable(&bin.join(name));
        }
        locate(kind, &root.join("file"), root, &[bin], None)
    }

    #[test]
    fn dart_is_used_only_from_the_users_sdk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(ServerKind::for_language("dart"), Some(ServerKind::Dart));
        assert_eq!(id(Path::new("main.dart")), "dart");
        assert_eq!(
            located_with(ServerKind::Dart, &root, &[]),
            Located::NotInstalled
        );
        let Located::Ready(launch) = located_with(ServerKind::Dart, &root, &["dart"]) else {
            panic!("利用者の dart を使わない");
        };
        assert_eq!(launch.program, root.join("bin/dart"));
        assert_eq!(
            launch.args,
            [
                "--suppress-analytics",
                "language-server",
                "--client-id=taso-code",
                "--protocol=lsp"
            ]
        );
        assert_eq!(launch.settings["dart"]["completeFunctionCalls"], true);
        assert_eq!(launch.settings["dart"]["enableSnippets"], false);
        assert!(!ServerKind::Dart.registers_watchers());
        assert!(ServerKind::Dart.can_format(&[]));
        assert!(ServerKind::Dart.wants_snippets());
    }

    #[test]
    fn the_search_path_ends_with_the_usual_places_of_flutter() {
        let dirs = search_path(Some("/a".as_ref()), Some(Path::new("/home/u")));
        assert!(dirs.ends_with(&[
            PathBuf::from("/home/u/develop/flutter/bin"),
            PathBuf::from("/home/u/fvm/default/bin"),
        ]));
    }

    #[test]
    fn gopls_is_used_only_when_the_user_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert_eq!(
            located_with(ServerKind::Gopls, &root, &[]),
            Located::NotInstalled
        );
        let Located::Ready(launch) = located_with(ServerKind::Gopls, &root, &["gopls"]) else {
            panic!("利用者の gopls を使わない");
        };
        assert_eq!(launch.program, root.join("bin/gopls"));
    }

    #[test]
    fn the_users_ty_tombi_and_terraform_ls_are_used_before_downloading() {
        for (kind, package, name, argument) in [
            (ServerKind::Ty, Package::Ty, "ty", "server"),
            (ServerKind::Tombi, Package::Tombi, "tombi", "lsp"),
            (
                ServerKind::Terraform,
                Package::TerraformLs,
                "terraform-ls",
                "serve",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            assert_eq!(
                located_with(kind, &root, &[]),
                Located::Download(package),
                "{name}"
            );
            let Located::Ready(launch) = located_with(kind, &root, &[name]) else {
                panic!("利用者の {name} を使わない");
            };
            assert_eq!(launch.program, root.join("bin").join(name));
            assert_eq!(launch.args, [argument]);
        }
    }

    #[test]
    fn yaml_and_dockerfile_servers_need_node() {
        for (kind, package) in [
            (ServerKind::Yaml, Package::YamlServer),
            (ServerKind::Dockerfile, Package::DockerfileServer),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            assert_eq!(
                located_with(kind, &root, &[]),
                Located::NeedsRuntime("Node.js")
            );
            assert_eq!(
                located_with(kind, &root, &["node"]),
                Located::Download(package)
            );
        }
    }

    #[test]
    fn ty_and_tombi_never_format_and_some_need_another_program() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let search_path = std::slice::from_ref(&bin);
        for kind in [ServerKind::Bash, ServerKind::Terraform] {
            assert!(!kind.can_format(search_path), "{kind:?}");
        }
        make_executable(&bin.join("shfmt"));
        assert!(ServerKind::Bash.can_format(search_path));
        assert!(!ServerKind::Terraform.can_format(search_path));
        make_executable(&bin.join("terraform"));
        assert!(ServerKind::Terraform.can_format(search_path));

        // 同じ名前のプログラムがあっても整形しない。
        make_executable(&bin.join("ty"));
        make_executable(&bin.join("tombi"));
        assert!(!ServerKind::Ty.can_format(search_path));
        assert!(!ServerKind::Tombi.can_format(search_path));

        for kind in [
            ServerKind::Yaml,
            ServerKind::Dockerfile,
            ServerKind::Gopls,
            ServerKind::SourceKit,
            ServerKind::Clangd,
            ServerKind::RustAnalyzer,
        ] {
            assert!(kind.can_format(&[]), "{kind:?}");
        }
    }

    #[test]
    fn yaml_language_server_is_not_given_the_watching() {
        // 引き受けると、設定を尋ねてこなくなる。
        assert!(!ServerKind::Yaml.registers_watchers());
        for kind in [
            ServerKind::Ty,
            ServerKind::Terraform,
            ServerKind::Gopls,
            ServerKind::SourceKit,
            ServerKind::Ruby,
        ] {
            assert!(kind.registers_watchers(), "{kind:?}");
        }
    }

    #[test]
    fn installed_yaml_language_server_validates_and_knows_custom_tags() {
        let dir = Path::new("/servers/yaml");
        let launch = installed_launch(
            ServerKind::Yaml,
            Package::YamlServer,
            dir,
            Some(Path::new("/bin/node")),
            dir,
        );
        let yaml = &launch.settings["yaml"];
        assert_eq!(yaml["validate"], true);
        assert_eq!(yaml["completion"], true);
        assert_eq!(yaml["hover"], true);
        assert_eq!(yaml["format"]["enable"], true);
        let tags = yaml["customTags"].as_array().unwrap();
        for tag in ["!Ref scalar", "!reference sequence"] {
            assert!(tags.contains(&json!(tag)), "{tag}");
        }
    }

    #[test]
    fn the_search_path_adds_the_go_directories() {
        let dirs = search_path(None, Some(Path::new("/home/u")));
        for dir in ["/home/u/go/bin", "/usr/local/go/bin"] {
            assert!(dirs.contains(&PathBuf::from(dir)), "{dir}");
        }
    }

    #[test]
    fn lua_and_proto_files_are_shown_to_their_servers() {
        for (language, kind, path, name) in [
            ("lua", ServerKind::EmmyLua, "a.lua", "EmmyLua"),
            ("proto", ServerKind::Protols, "a.proto", "protols"),
        ] {
            assert_eq!(ServerKind::for_language(language), Some(kind));
            assert_eq!(id(Path::new(path)), language);
            assert_eq!(language_id(Path::new("a.txt"), language), language);
            assert_eq!(kind.name(), name);
        }
        assert_eq!(id(Path::new("a-1.0-1.rockspec")), "lua");
    }

    #[test]
    fn the_users_emmylua_and_protols_are_used_before_downloading() {
        for (kind, package, name) in [
            (ServerKind::EmmyLua, Package::EmmyLua, "emmylua_ls"),
            (ServerKind::Protols, Package::Protols, "protols"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            assert_eq!(
                located_with(kind, &root, &[]),
                Located::Download(package),
                "{name}"
            );
            let Located::Ready(launch) = located_with(kind, &root, &[name]) else {
                panic!("利用者の {name} を使わない");
            };
            assert_eq!(launch.program, root.join("bin").join(name));
            assert_eq!(launch.args, [] as [String; 0]);
        }
    }

    #[test]
    fn installed_emmylua_and_protols_are_run_directly_without_arguments() {
        for (kind, package, slug, program) in [
            (
                ServerKind::EmmyLua,
                Package::EmmyLua,
                "emmylua",
                "emmylua_ls",
            ),
            (ServerKind::Protols, Package::Protols, "protols", "protols"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let servers = root.join("servers");
            let installed = servers
                .join(slug)
                .join(download::artifact(package).unwrap().version)
                .join(program);
            make_executable(&installed);
            let Located::Ready(launch) =
                locate(kind, &root.join("file"), &root, &[], Some(&servers))
            else {
                panic!("インストールした {program} を使わない");
            };
            assert_eq!(launch.program, installed);
            assert_eq!(launch.args, [] as [String; 0]);
        }
    }

    #[test]
    fn emmylua_watches_through_the_app_and_protols_formats_only_with_clang_format() {
        assert!(ServerKind::EmmyLua.registers_watchers());
        assert!(!ServerKind::Protols.registers_watchers());

        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let search_path = std::slice::from_ref(&bin);
        assert!(ServerKind::EmmyLua.can_format(&[]));
        assert!(!ServerKind::Protols.can_format(search_path));
        make_executable(&bin.join("clang-format"));
        assert!(ServerKind::Protols.can_format(search_path));

        assert!(!ServerKind::Protols.finds_symbols());
        for kind in [
            ServerKind::EmmyLua,
            ServerKind::RustAnalyzer,
            ServerKind::Clangd,
            ServerKind::TypeScript,
        ] {
            assert!(kind.finds_symbols(), "{kind:?}");
        }
    }

    fn write_manifest(dir: &Path, content: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("package.json"), content).unwrap();
    }

    /// `vue` に依存し、TypeScript `version` の入ったプロジェクト。
    fn vue_project(version: Option<&str>) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        write_manifest(root.path(), r#"{"dependencies":{"vue":"^3"}}"#);
        if let Some(version) = version {
            install_typescript(root.path(), version);
        }
        root
    }

    #[test]
    fn typescript_up_to_6_of_a_vue_project_goes_to_vtsls_of_vue() {
        for version in ["4.8.4", "5.9.3", "6.0.2"] {
            let root = vue_project(Some(version));
            assert_eq!(
                typescript_kind(&root.path().join("src/a.ts"), root.path()),
                ServerKind::VueTypeScript,
                "{version}"
            );
        }
    }

    #[test]
    fn typescript_7_or_none_of_a_vue_project_stays_typescript() {
        for version in [Some("7.1.2"), None] {
            let root = vue_project(version);
            assert_eq!(
                typescript_kind(&root.path().join("src/a.ts"), root.path()),
                ServerKind::TypeScript,
                "{version:?}"
            );
        }
    }

    #[test]
    fn a_project_without_vue_keeps_the_typescript_server() {
        let root = tempfile::tempdir().unwrap();
        write_manifest(root.path(), r#"{"dependencies":{"react":"^19"}}"#);
        install_typescript(root.path(), "5.9.3");
        assert_eq!(
            typescript_kind(&root.path().join("src/a.ts"), root.path()),
            ServerKind::TypeScript
        );
    }

    #[test]
    fn the_nearest_typescript_decides_for_a_vue_project() {
        let root = vue_project(Some("5.9.3"));
        let package = root.path().join("packages/a");
        install_typescript(&package, "7.1.2");
        assert_eq!(
            typescript_kind(&package.join("a.ts"), root.path()),
            ServerKind::TypeScript
        );
        assert_eq!(
            typescript_kind(&root.path().join("a.ts"), root.path()),
            ServerKind::VueTypeScript
        );
    }

    #[test]
    fn both_vue_servers_come_from_one_package_that_needs_node() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        let file = root.path().join("a.vue");
        assert_eq!(ServerKind::for_language("vue"), Some(ServerKind::Vue));
        for kind in [ServerKind::Vue, ServerKind::VueTypeScript] {
            assert!(matches!(
                locate(kind, &file, root.path(), std::slice::from_ref(&bin), None),
                Located::NeedsRuntime("Node.js")
            ));
        }
        make_executable(&bin.join("node"));
        for kind in [ServerKind::Vue, ServerKind::VueTypeScript] {
            assert!(matches!(
                locate(kind, &file, root.path(), std::slice::from_ref(&bin), None),
                Located::Download(Package::VueServers)
            ));
        }
    }

    #[test]
    fn each_vue_server_runs_its_own_script_with_node() {
        let dir = Path::new("/servers/vue");
        let root = tempfile::tempdir().unwrap();
        let node = Path::new("/bin/node");
        for (kind, script) in [
            (
                ServerKind::Vue,
                "node_modules/@vue/language-server/bin/vue-language-server.js",
            ),
            (
                ServerKind::VueTypeScript,
                "node_modules/@vtsls/language-server/bin/vtsls.js",
            ),
        ] {
            let launch = installed_launch(kind, Package::VueServers, dir, Some(node), root.path());
            assert_eq!(launch.program, node);
            assert_eq!(launch.args.len(), 2);
            assert_eq!(Path::new(&launch.args[0]), dir.join(script));
            assert_eq!(launch.args[1], "--stdio");
        }
    }

    #[test]
    fn vtsls_of_vue_loads_the_vue_plugin() {
        let dir = Path::new("/servers/vue");
        let root = tempfile::tempdir().unwrap();
        let launch = installed_launch(
            ServerKind::VueTypeScript,
            Package::VueServers,
            dir,
            None,
            root.path(),
        );
        let plugins = &launch.settings["vtsls"]["tsserver"]["globalPlugins"];
        assert_eq!(plugins.as_array().unwrap().len(), 1);
        assert_eq!(plugins[0]["name"], "@vue/typescript-plugin");
        assert_eq!(plugins[0]["languages"], json!(["vue"]));
        assert_eq!(
            Path::new(plugins[0]["location"].as_str().unwrap()),
            dir.join("node_modules/@vue/language-server")
        );
        assert_eq!(plugins[0]["enableForWorkspaceTypeScriptVersions"], true);
    }

    #[test]
    fn vtsls_of_vue_does_not_use_a_workspace_typescript_older_than_4_9() {
        for (version, uses_workspace) in [
            (None, true),
            (Some("3.9.10"), false),
            (Some("4.8.4"), false),
            (Some("4.9.5"), true),
            (Some("5.0.0"), true),
            (Some("7.1.2"), true),
        ] {
            let root = vue_project(version);
            let launch = installed_launch(
                ServerKind::VueTypeScript,
                Package::VueServers,
                Path::new("/servers/vue"),
                None,
                root.path(),
            );
            assert_eq!(
                launch.settings["vtsls"]["autoUseWorkspaceTsdk"], uses_workspace,
                "{version:?}"
            );
        }
    }
}

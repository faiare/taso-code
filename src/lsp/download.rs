//! 言語サーバーのダウンロードとインストール。
//!
//! 取得先・バージョン・ハッシュはアプリに組み込んで固定し、取得したファイルはハッシュを
//! 確かめてから展開する。通信と展開は利用者の `curl`・`gunzip`・`tar`・`unzip` に任せる
//! （HTTP や展開のクレートを足さない）。npm のパッケージは、依存までハッシュを固定した
//! `package-lock.json` を組み込み、利用者の `npm ci --ignore-scripts` で入れる（npm が
//! すべてのパッケージのハッシュを確かめ、インストール時のスクリプトは実行しない）。
//! インストール先はアプリのデータディレクトリの `servers/<名前>/<バージョン>/`。インストールが
//! 済んだら、同じ名前のほかのバージョンは消す。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context as _, Result, bail};
use rustix::io::Errno;
use rustix::process::{Pid, test_kill_process};
use sha2::{Sha256, Sha512};

use super::servers::find_executable;
use crate::child_process::ProcessGroup;
use crate::download::{fetch, hash_file};
use crate::localization::{tr, tr_format};

/// ダウンロードして使うサーバー。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Package {
    RustAnalyzer,
    /// TypeScript 7 のネイティブの `tsc`。
    Tsc,
    /// vtsls（TypeScript 6 以前のプロジェクト向け。Node で動く）。
    Vtsls,
    /// Vue の言語サーバーと、一緒に使う vtsls（Node で動く）。
    VueServers,
    /// vscode-langservers-extracted（HTML・CSS・JSON。Node で動く）。
    WebServers,
    /// php-taso-lsp（PHP の言語サーバー）。
    PhpTasoLsp,
    /// Laravel 公式の言語サーバー。PHP を組み込んだ実行ファイル（同じ版の phar は、PHP 8.6 で
    /// 動かない）。
    LaravelLsp,
    /// yaml-language-server（Node で動く）。
    YamlServer,
    /// dockerfile-language-server-nodejs（Node で動く）。
    DockerfileServer,
    /// bash-taso-lsp（シェルスクリプトの言語サーバー）。
    BashTasoLsp,
    /// Python の言語サーバー。
    Ty,
    /// TOML の言語サーバー。
    Tombi,
    /// Terraform の言語サーバー。
    TerraformLs,
    /// gql-taso-lsp（GraphQL の言語サーバー）。
    GqlTasoLsp,
    /// html-class-taso-lsp（CSS と Tailwind のクラス名の言語サーバー）。
    HtmlClassTasoLsp,
    /// EmmyLua（Lua の言語サーバー）。
    EmmyLua,
    /// protols（Protocol Buffers の言語サーバー）。
    Protols,
}

/// 画面の文。言語が変わっても残らないよう、出すたびに作る。
pub type Text = fn() -> &'static str;

/// ダウンロードするものの取得元。
#[derive(Clone, Copy)]
pub enum Source {
    /// GitHub のリリースのファイル。
    GitHub {
        repository: &'static str,
        file: &'static str,
    },
    /// 作っているところのサイトのファイル。
    Site {
        host: &'static str,
        file: &'static str,
    },
    Npm {
        package: &'static str,
        with_dependencies: bool,
    },
}

impl Source {
    pub fn label(self) -> String {
        match self {
            Self::GitHub { repository, file } => tr_format!(
                "GitHub の {repository}（{file}）",
                "{repository} on GitHub ({file})",
                "GitHub의 {repository}({file})"
            ),
            Self::Site { host, file } => {
                tr_format!("{host}（{file}）", "{host} ({file})", "{host}({file})")
            }
            Self::Npm {
                package,
                with_dependencies: true,
            } => tr_format!(
                "npm の {package} と依存パッケージ",
                "{package} and its dependencies on npm",
                "npm의 {package} 및 종속 패키지"
            ),
            Self::Npm {
                package,
                with_dependencies: false,
            } => tr_format!("npm の {package}", "{package} on npm", "npm의 {package}"),
        }
    }
}

/// ダウンロードするもの（言語サーバーと、デバッグアダプタ）。
pub struct Artifact {
    /// 確認のダイアログに出す名前。
    pub name: Text,
    /// インストール先のディレクトリの名前。
    pub slug: &'static str,
    pub version: &'static str,
    /// 確認のダイアログに出す取得元。
    pub source: Source,
    /// インストールした後のおおよその大きさ（MB）。確認のダイアログに出す。
    pub megabytes: u32,
    /// 何に使うか。確認のダイアログに出す。
    pub purpose: Text,
    pub fetch: Fetch,
    /// インストール先のディレクトリから見た、インストールが済んだ印になるファイル。
    /// 1 つのファイルを取るもの（`Fetch::File`）では、そのファイルの置き場所でもある。
    pub marker: &'static str,
}

pub enum Fetch {
    File {
        url: &'static str,
        digest: Digest,
        format: Format,
    },
    /// `package.json` と `package-lock.json` の中身。
    Npm {
        manifest: &'static str,
        lockfile: &'static str,
    },
}

/// 取得したファイルの、16 進で書いたハッシュ。
pub enum Digest {
    Sha256(&'static str),
    Sha512(&'static str),
}

pub enum Format {
    /// gzip で圧縮した 1 つの実行ファイル。
    Gzip,
    /// tar.gz。中身をそのまま置く。
    TarGz,
    /// 中身を 1 つのディレクトリに包んだ tar.gz。ディレクトリの名前は OS・CPU で変わるので除く。
    WrappedTarGz,
    /// zip。
    Zip,
    /// そのまま使うファイル。
    Plain,
}

const RUST_ANALYZER_VERSION: &str = "2026-12-14";
const TYPESCRIPT_VERSION: &str = "7.1.2";

/// `package` の、この OS・CPU 向けのもの。配っていなければ `None`。
pub fn artifact(package: Package) -> Option<&'static Artifact> {
    static VTSLS: Artifact = Artifact {
        name: || "vtsls",
        slug: "vtsls",
        version: "0.3.0",
        source: Source::Npm {
            package: "@vtsls/language-server",
            with_dependencies: true,
        },
        megabytes: 29,
        purpose: || {
            tr!(
                "補完・診断・定義へ移動",
                "Completion, diagnostics, go to definition",
                "자동 완성, 진단, 정의로 이동"
            )
        },
        fetch: Fetch::Npm {
            manifest: include_str!("packages/vtsls/package.json"),
            lockfile: include_str!("packages/vtsls/package-lock.json"),
        },
        marker: "node_modules/@vtsls/language-server/bin/vtsls.js",
    };
    static WEB_SERVERS: Artifact = Artifact {
        name: || {
            tr!(
                "HTML・CSS・JSON の言語サーバー",
                "HTML/CSS/JSON language server",
                "HTML/CSS/JSON 언어 서버"
            )
        },
        slug: "vscode-langservers-extracted",
        version: "4.10.0",
        source: Source::Npm {
            package: "vscode-langservers-extracted",
            with_dependencies: true,
        },
        megabytes: 94,
        purpose: || tr!("補完・診断", "Completion, diagnostics", "자동 완성, 진단"),
        fetch: Fetch::Npm {
            manifest: include_str!("packages/web/package.json"),
            lockfile: include_str!("packages/web/package-lock.json"),
        },
        marker: "node_modules/vscode-langservers-extracted/bin/vscode-html-language-server",
    };
    match package {
        Package::RustAnalyzer => rust_analyzer(),
        Package::Tsc => typescript(),
        Package::Vtsls => Some(&VTSLS),
        Package::VueServers => Some(vue_servers()),
        Package::WebServers => Some(&WEB_SERVERS),
        Package::PhpTasoLsp => php_taso_lsp(),
        Package::LaravelLsp => laravel_lsp(),
        Package::YamlServer => Some(yaml_server()),
        Package::DockerfileServer => Some(dockerfile_server()),
        Package::BashTasoLsp => bash_taso_lsp(),
        Package::Ty => ty(),
        Package::Tombi => tombi(),
        Package::TerraformLs => terraform_ls(),
        Package::GqlTasoLsp => gql_taso_lsp(),
        Package::HtmlClassTasoLsp => html_class_taso_lsp(),
        Package::EmmyLua => emmylua(),
        Package::Protols => protols(),
    }
}

fn vue_servers() -> &'static Artifact {
    static ARTIFACT: Artifact = Artifact {
        name: || tr!("Vue の言語サーバー", "Vue language server", "Vue 언어 서버"),
        slug: "vue-language-server",
        version: "3.4.5",
        source: Source::Npm {
            package: "@vue/language-server",
            with_dependencies: true,
        },
        megabytes: 57,
        purpose: || {
            tr!(
                "Vue と、Vue のプロジェクトの TypeScript の補完・診断・定義へ移動（vtsls を含みます）",
                "Completion, diagnostics, go to definition for Vue and for TypeScript in Vue projects (includes vtsls)",
                "Vue 및 Vue 프로젝트의 TypeScript 자동 완성, 진단, 정의로 이동(vtsls 포함)"
            )
        },
        fetch: Fetch::Npm {
            manifest: include_str!("packages/vue/package.json"),
            lockfile: include_str!("packages/vue/package-lock.json"),
        },
        marker: "node_modules/@vue/language-server/bin/vue-language-server.js",
    };
    &ARTIFACT
}

fn yaml_server() -> &'static Artifact {
    static ARTIFACT: Artifact = Artifact {
        name: || "yaml-language-server",
        slug: "yaml-language-server",
        version: "2.0.0",
        source: Source::Npm {
            package: "yaml-language-server",
            with_dependencies: true,
        },
        megabytes: 21,
        purpose: || {
            tr!(
                "YAML の補完・診断・整形（スキーマは schemastore.org などから取得します）",
                "YAML completion, diagnostics, reformatting (fetches schemas from schemastore.org and other sites)",
                "YAML 자동 완성, 진단, 서식 지정(스키마는 schemastore.org 등에서 가져옵니다)"
            )
        },
        fetch: Fetch::Npm {
            manifest: include_str!("packages/yaml/package.json"),
            lockfile: include_str!("packages/yaml/package-lock.json"),
        },
        marker: "node_modules/yaml-language-server/bin/yaml-language-server",
    };
    &ARTIFACT
}

fn dockerfile_server() -> &'static Artifact {
    static ARTIFACT: Artifact = Artifact {
        name: || "dockerfile-language-server",
        slug: "dockerfile-language-server-nodejs",
        version: "0.15.0",
        source: Source::Npm {
            package: "dockerfile-language-server-nodejs",
            with_dependencies: true,
        },
        megabytes: 4,
        purpose: || {
            tr!(
                "Dockerfile の補完・診断・整形",
                "Dockerfile completion, diagnostics, reformatting",
                "Dockerfile 자동 완성, 진단, 서식 지정"
            )
        },
        fetch: Fetch::Npm {
            manifest: include_str!("packages/dockerfile/package.json"),
            lockfile: include_str!("packages/dockerfile/package-lock.json"),
        },
        marker: "node_modules/dockerfile-language-server-nodejs/bin/docker-langserver",
    };
    &ARTIFACT
}

macro_rules! rust_analyzer_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "rust-analyzer",
            slug: "rust-analyzer",
            version: RUST_ANALYZER_VERSION,
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/rust-lang/rust-analyzer/releases/download/2026-12-14/rust-analyzer-",
                    $target,
                    ".gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::Gzip,
            },
            source: Source::GitHub {
                repository: "rust-lang/rust-analyzer",
                file: concat!("rust-analyzer-", $target, ".gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "補完・診断・定義へ移動",
                    "Completion, diagnostics, go to definition",
                    "자동 완성, 진단, 정의로 이동"
                )
            },
            marker: "rust-analyzer",
        }
    };
}

macro_rules! typescript_artifact {
    ($platform:literal, $megabytes:literal, $sha512:literal) => {
        Artifact {
            name: || "TypeScript 7",
            slug: "typescript",
            version: TYPESCRIPT_VERSION,
            fetch: Fetch::File {
                url: concat!(
                    "https://registry.npmjs.org/@typescript/typescript-",
                    $platform,
                    "/-/typescript-",
                    $platform,
                    "-7.1.2.tgz"
                ),
                digest: Digest::Sha512($sha512),
                format: Format::TarGz,
            },
            source: Source::Npm {
                package: concat!("@typescript/typescript-", $platform),
                with_dependencies: false,
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "補完・診断・定義へ移動",
                    "Completion, diagnostics, go to definition",
                    "자동 완성, 진단, 정의로 이동"
                )
            },
            marker: "package/lib/tsc",
        }
    };
}

macro_rules! php_taso_lsp_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "php-taso-lsp",
            slug: "php-taso-lsp",
            version: "0.4.3",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/faiare/php-taso-lsp/releases/download/v0.4.3/php-taso-lsp-0.4.3-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::WrappedTarGz,
            },
            source: Source::GitHub {
                repository: "faiare/php-taso-lsp",
                file: concat!("php-taso-lsp-0.4.3-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "PHP の補完・診断・ホバー・定義へ移動・名前の変更",
                    "PHP completion, diagnostics, hover, go to definition, rename",
                    "PHP 자동 완성, 진단, 호버, 정의로 이동, 이름 바꾸기"
                )
            },
            marker: "php-taso-lsp",
        }
    };
}

macro_rules! laravel_lsp_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "Laravel LSP",
            slug: "laravel-lsp",
            version: "0.0.32",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/laravel/lsp/releases/download/v0.0.32/server-v0.0.32-",
                    $target
                ),
                digest: Digest::Sha256($sha256),
                format: Format::Plain,
            },
            source: Source::GitHub {
                repository: "laravel/lsp",
                file: concat!("server-v0.0.32-", $target),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "ルート・設定・ビューなどの補完と診断",
                    "Completion and diagnostics for routes, config, views, and more",
                    "라우트, 설정, 뷰 등의 자동 완성 및 진단"
                )
            },
            marker: "laravel-lsp",
        }
    };
}

macro_rules! ty_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "ty",
            slug: "ty",
            version: "1.5.0",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/astral-sh/ty/releases/download/1.5.0/ty-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::WrappedTarGz,
            },
            source: Source::GitHub {
                repository: "astral-sh/ty",
                file: concat!("ty-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "Python の補完・診断・定義へ移動・名前の変更",
                    "Python completion, diagnostics, go to definition, rename",
                    "Python 자동 완성, 진단, 정의로 이동, 이름 바꾸기"
                )
            },
            marker: "ty",
        }
    };
}

macro_rules! tombi_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "Tombi",
            slug: "tombi",
            version: "1.12.7",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/tombi-toml/tombi/releases/download/v1.12.7/tombi-cli-1.12.7-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::WrappedTarGz,
            },
            source: Source::GitHub {
                repository: "tombi-toml/tombi",
                file: concat!("tombi-cli-1.12.7-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "TOML の補完・診断（スキーマはインターネットから取得します）",
                    "TOML completion, diagnostics (fetches schemas from the internet)",
                    "TOML 자동 완성, 진단(스키마는 인터넷에서 가져옵니다)"
                )
            },
            marker: "tombi",
        }
    };
}

macro_rules! emmylua_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "EmmyLua",
            slug: "emmylua",
            version: "0.25.1",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/EmmyLuaLs/emmylua-analyzer-rust/releases/download/0.25.1/emmylua_ls-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::TarGz,
            },
            source: Source::GitHub {
                repository: "EmmyLuaLs/emmylua-analyzer-rust",
                file: concat!("emmylua_ls-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "Lua の補完・診断・定義へ移動・名前の変更・整形",
                    "Lua completion, diagnostics, go to definition, rename, reformatting",
                    "Lua 자동 완성, 진단, 정의로 이동, 이름 바꾸기, 서식 지정"
                )
            },
            marker: "emmylua_ls",
        }
    };
}

macro_rules! protols_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "protols",
            slug: "protols",
            version: "0.14.1",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/coder3101/protols/releases/download/0.14.1/protols-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::TarGz,
            },
            source: Source::GitHub {
                repository: "coder3101/protols",
                file: concat!("protols-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "Protocol Buffers の補完・診断・定義へ移動・名前の変更（詳しい診断には protoc、整形には clang-format も必要です）",
                    "Protocol Buffers completion, diagnostics, go to definition, rename (detailed diagnostics also need protoc, reformatting needs clang-format)",
                    "Protocol Buffers 자동 완성, 진단, 정의로 이동, 이름 바꾸기(자세한 진단에는 protoc, 서식 지정에는 clang-format도 필요합니다)"
                )
            },
            marker: "protols",
        }
    };
}

macro_rules! bash_taso_lsp_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "bash-taso-lsp",
            slug: "bash-taso-lsp",
            version: "0.1.0",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/faiare/bash-taso-lsp/releases/download/v0.1.0/bash-taso-lsp-0.1.0-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::WrappedTarGz,
            },
            source: Source::GitHub {
                repository: "faiare/bash-taso-lsp",
                file: concat!("bash-taso-lsp-0.1.0-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "シェルスクリプトの補完・ホバー・定義へ移動・名前の変更（診断には ShellCheck、整形には shfmt も必要です）",
                    "Shell script completion, hover, go to definition, rename (diagnostics also need ShellCheck, reformatting needs shfmt)",
                    "셸 스크립트 자동 완성, 호버, 정의로 이동, 이름 바꾸기(진단에는 ShellCheck, 서식 지정에는 shfmt도 필요합니다)"
                )
            },
            marker: "bash-taso-lsp",
        }
    };
}

macro_rules! gql_taso_lsp_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "gql-taso-lsp",
            slug: "gql-taso-lsp",
            version: "0.1.1",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/faiare/gql-taso-lsp/releases/download/v0.1.1/gql-taso-lsp-0.1.1-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::WrappedTarGz,
            },
            source: Source::GitHub {
                repository: "faiare/gql-taso-lsp",
                file: concat!("gql-taso-lsp-0.1.1-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "GraphQL の補完・診断・ホバー・定義へ移動・名前の変更・整形",
                    "GraphQL completion, diagnostics, hover, go to definition, rename, reformatting",
                    "GraphQL 자동 완성, 진단, 호버, 정의로 이동, 이름 바꾸기, 서식 지정"
                )
            },
            marker: "gql-taso-lsp",
        }
    };
}

macro_rules! html_class_taso_lsp_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "html-class-taso-lsp",
            slug: "html-class-taso-lsp",
            version: "0.1.1",
            fetch: Fetch::File {
                url: concat!(
                    "https://github.com/faiare/html-class-taso-lsp/releases/download/v0.1.1/html-class-taso-lsp-0.1.1-",
                    $target,
                    ".tar.gz"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::WrappedTarGz,
            },
            source: Source::GitHub {
                repository: "faiare/html-class-taso-lsp",
                file: concat!("html-class-taso-lsp-0.1.1-", $target, ".tar.gz"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "CSS と Tailwind のクラス名の補完・ホバー・定義へ移動（Tailwind の設定を実行します）",
                    "CSS and Tailwind class name completion, hover, go to definition (runs the Tailwind configuration)",
                    "CSS 및 Tailwind 클래스 이름 자동 완성, 호버, 정의로 이동(Tailwind 설정을 실행합니다)"
                )
            },
            marker: "html-class-taso-lsp",
        }
    };
}

macro_rules! terraform_ls_artifact {
    ($target:literal, $megabytes:literal, $sha256:literal) => {
        Artifact {
            name: || "terraform-ls",
            slug: "terraform-ls",
            version: "0.39.1",
            fetch: Fetch::File {
                url: concat!(
                    "https://releases.hashicorp.com/terraform-ls/0.39.1/terraform-ls_0.39.1_",
                    $target,
                    ".zip"
                ),
                digest: Digest::Sha256($sha256),
                format: Format::Zip,
            },
            source: Source::Site {
                host: "releases.hashicorp.com",
                file: concat!("terraform-ls_0.39.1_", $target, ".zip"),
            },
            megabytes: $megabytes,
            purpose: || {
                tr!(
                    "Terraform の補完・診断・定義へ移動",
                    "Terraform completion, diagnostics, go to definition",
                    "Terraform 자동 완성, 진단, 정의로 이동"
                )
            },
            marker: "terraform-ls",
        }
    };
}

fn rust_analyzer() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = rust_analyzer_artifact!(
        "aarch64-apple-darwin",
        15,
        "ee92f8dc78d46b0e8929d18da8184f40f6e839c009a7bc1b64a3d4ad00ee9e4f"
    );
    static X86_64_MACOS: Artifact = rust_analyzer_artifact!(
        "x86_64-apple-darwin",
        16,
        "558f50537c3852ca9f911c08fbc9252def05aedfa45f9c0ad641e93b4eab04db"
    );
    static AARCH64_LINUX: Artifact = rust_analyzer_artifact!(
        "aarch64-unknown-linux-gnu",
        16,
        "f09f3e77c07f928b9dc8d56589fb33104f8fe0a4c2a7ea8cf3984d33f3f34058"
    );
    static X86_64_LINUX: Artifact = rust_analyzer_artifact!(
        "x86_64-unknown-linux-gnu",
        16,
        "44c2436c03cc11c5d937bcb6724f7af28ee82912bc8dfd40d93d552b4f683584"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn php_taso_lsp() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = php_taso_lsp_artifact!(
        "aarch64-apple-darwin",
        7,
        "8cae0309730d5199e37f4c5005e7ce289c9d631b7af7e750162df8d7f824889a"
    );
    static X86_64_MACOS: Artifact = php_taso_lsp_artifact!(
        "x86_64-apple-darwin",
        8,
        "d8408c2fdd7be70db4cbdd7660f406bb999b588cfe9bc171de42109bf1cad62c"
    );
    static AARCH64_LINUX: Artifact = php_taso_lsp_artifact!(
        "aarch64-unknown-linux-gnu",
        7,
        "36a8286752069ac593171b93daa4c4efc8f533b15f82856ce9f83d7c3a743ca2"
    );
    static X86_64_LINUX: Artifact = php_taso_lsp_artifact!(
        "x86_64-unknown-linux-gnu",
        8,
        "d9ee2117691af8fa009fdd466c0e72e8aee13fb3215fe38313802eadd89d34e6"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn laravel_lsp() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = laravel_lsp_artifact!(
        "arm64-darwin",
        56,
        "61574921e252f477151efc4c6b714bf8175d33e3a0da95ae9bc2a9fd02b69765"
    );
    static X86_64_MACOS: Artifact = laravel_lsp_artifact!(
        "x64-darwin",
        56,
        "6894b04d505c9556a59363407bd40da45f60540fb061df8046e52299082962ec"
    );
    static AARCH64_LINUX: Artifact = laravel_lsp_artifact!(
        "arm64-linux",
        36,
        "fadf14d1e63ba57b72ec43e5ec5b421e284b4595647d1a2b2c2ea3adea942a4c"
    );
    static X86_64_LINUX: Artifact = laravel_lsp_artifact!(
        "x64-linux",
        35,
        "6ff952fa518d8b304fb8a4f8ddd18c3d67358a7fde38358066e5f3e611ea96cf"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn typescript() -> Option<&'static Artifact> {
    static DARWIN_ARM64: Artifact = typescript_artifact!(
        "darwin-arm64",
        11,
        "44e56087c76d8a9a1910f17ff624f42978e649862a12f264134959d38842397b8933b69a664fdcaa8ae48d34f14e0e5f94d3668139229c830a2eca3bc6ca9000"
    );
    static DARWIN_X64: Artifact = typescript_artifact!(
        "darwin-x64",
        10,
        "33a958a8ffd1464fd1eea842d7fd70e76f536bd8fec4f98f0b4ed556a25f7cf443712795ea06a916edf3ea4a63bfca6de43dee9238e89c6ece67eea569ae00f5"
    );
    static LINUX_ARM64: Artifact = typescript_artifact!(
        "linux-arm64",
        10,
        "cead246047890b6dc37e01aa87c9aec4e2440213716d6a6c1e98f3d6249ec7bb0eee65f9b4666c2cf9881903bb22424f41834bc524115f8147a6f1f4f78b93d7"
    );
    static LINUX_X64: Artifact = typescript_artifact!(
        "linux-x64",
        10,
        "2d2bff26d3793961426e9b51381525aa019a605d5fee817c8c30afad988621440965911f09623a40f5735772ffa3c6add0f6af3d2ceb8d585f50f76926f83472"
    );
    for_this_platform(&DARWIN_ARM64, &DARWIN_X64, &LINUX_ARM64, &LINUX_X64)
}

fn ty() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = ty_artifact!(
        "aarch64-apple-darwin",
        30,
        "96d7d389ffea673a1e5e2c4123a47eb59ea5726af0ffa120f9f7e3925afc2d0b"
    );
    static X86_64_MACOS: Artifact = ty_artifact!(
        "x86_64-apple-darwin",
        31,
        "64919a4531c11e0af258d966fd0f87cb8e9db60d708885be50be695f2dce80ca"
    );
    static AARCH64_LINUX: Artifact = ty_artifact!(
        "aarch64-unknown-linux-gnu",
        30,
        "c36bc9968dcc9dd8788bd220eef0b3d988e9e160cb4326ef43fb2796466eddd2"
    );
    static X86_64_LINUX: Artifact = ty_artifact!(
        "x86_64-unknown-linux-gnu",
        37,
        "de0fbbcdecc1de7c6afc6f27719e342786113836ee1dc493c998b5a311e95e2e"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn tombi() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = tombi_artifact!(
        "aarch64-apple-darwin",
        19,
        "0aa9a21ff6b5fd71bc7c22ff748d6fa90c49358d84ce2191adceab62fe4ba240"
    );
    static X86_64_MACOS: Artifact = tombi_artifact!(
        "x86_64-apple-darwin",
        20,
        "1de54fba2182e919404cbc77bb034b6ac1bdfbee184d9a41cbab53d334f588d8"
    );
    static AARCH64_LINUX: Artifact = tombi_artifact!(
        "aarch64-unknown-linux-musl",
        18,
        "4df3a04d485f35069b5a65a93b145aba386591473b8d6a0721e18b3266e90dad"
    );
    static X86_64_LINUX: Artifact = tombi_artifact!(
        "x86_64-unknown-linux-musl",
        22,
        "5290a3849fdc877c1fc403ed424f2b065d3ff43fa34a40fa7d6df5432114c72d"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn emmylua() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = emmylua_artifact!(
        "darwin-arm64",
        19,
        "335023043cbc9ad683a13b24eb79f709a370215daf53673276b9a9663df96504"
    );
    static X86_64_MACOS: Artifact = emmylua_artifact!(
        "darwin-x64",
        20,
        "abc9cbe2e8d28624e0d441fa55055b1196f73251b034356d717b0e58b562f182"
    );
    static AARCH64_LINUX: Artifact = emmylua_artifact!(
        "linux-aarch64-glibc.2.17",
        18,
        "210535be13c31ceefcdd0f8451eb4c0d3d430887fc2c382eaf82484a9187220d"
    );
    static X86_64_LINUX: Artifact = emmylua_artifact!(
        "linux-x64-glibc.2.17",
        20,
        "9731ec340b1b40916555dcb31c1c539beee9fa184997962c9af250c42b316950"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn protols() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = protols_artifact!(
        "aarch64-apple-darwin",
        4,
        "1d1345864055fac1cbdfc1f38bc60b417d925649f710fb5c628e93168f8bde81"
    );
    static X86_64_MACOS: Artifact = protols_artifact!(
        "x86_64-apple-darwin",
        4,
        "b568d90b8cad304ca82d9a50ae23b3834f4ef5d742d71aee8fc8149a31aa8589"
    );
    static AARCH64_LINUX: Artifact = protols_artifact!(
        "aarch64-unknown-linux-gnu",
        4,
        "0e9ce291a05d5d89286689e9013111a4ce91f5f20b694e96e3862abf9f4669dd"
    );
    static X86_64_LINUX: Artifact = protols_artifact!(
        "x86_64-unknown-linux-gnu",
        5,
        "722f844f46a3b07b1d6d8b75c25a04475cab9022f5d933b3fb646c5a69f8cc5d"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn html_class_taso_lsp() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = html_class_taso_lsp_artifact!(
        "aarch64-apple-darwin",
        2,
        "3edf82af5e4d966c5617472ca8002ff1516590a6e70b9c633dadc2567a8ac806"
    );
    static X86_64_MACOS: Artifact = html_class_taso_lsp_artifact!(
        "x86_64-apple-darwin",
        2,
        "c55674d0165a20e8e64326516144a46b7f6bebf7f85d31096320d471b72d3ecd"
    );
    static AARCH64_LINUX: Artifact = html_class_taso_lsp_artifact!(
        "aarch64-unknown-linux-gnu",
        2,
        "2bb1c3a1b07a1967dd565c2293222db389ea0dab4d65fd25018355d8f98c9f73"
    );
    static X86_64_LINUX: Artifact = html_class_taso_lsp_artifact!(
        "x86_64-unknown-linux-gnu",
        2,
        "6bc5bbf8e6640c9273d5a565fba0cbdb5bbc6333f03560ad90e6f7c4f422f5c5"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn bash_taso_lsp() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = bash_taso_lsp_artifact!(
        "aarch64-apple-darwin",
        1,
        "11d36da4394cec6a9f9e2643162763b6e5aaf1b7cd786f4f6be265f1abd46028"
    );
    static X86_64_MACOS: Artifact = bash_taso_lsp_artifact!(
        "x86_64-apple-darwin",
        1,
        "7e1657c8a820ba6decc0a08a22b0bd1a124d6a6de4a17e9da8f06623a2c854ea"
    );
    static AARCH64_LINUX: Artifact = bash_taso_lsp_artifact!(
        "aarch64-unknown-linux-gnu",
        1,
        "e0e32d43879b94945c306faed3a3d579677825dc8e9462cb090867d096083a77"
    );
    static X86_64_LINUX: Artifact = bash_taso_lsp_artifact!(
        "x86_64-unknown-linux-gnu",
        1,
        "8475685a9cfee9ae49a9dc05ecf9ff5e0fb3c3df76fa57d315368366cc19fc8c"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn gql_taso_lsp() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = gql_taso_lsp_artifact!(
        "aarch64-apple-darwin",
        1,
        "8ad89f5ca2e0c9bea92fe035c40b66e05f542c9e56820dca953ce8a01f56446b"
    );
    static X86_64_MACOS: Artifact = gql_taso_lsp_artifact!(
        "x86_64-apple-darwin",
        1,
        "062e7ea43bb205220c004399a3196c9bf0b5debb43125725668707487539eb40"
    );
    static AARCH64_LINUX: Artifact = gql_taso_lsp_artifact!(
        "aarch64-unknown-linux-gnu",
        1,
        "ef0feea2e88dd0fbaaef77b8961bd5c8a2ab81765cf607dd2cbfff3fa55d20a9"
    );
    static X86_64_LINUX: Artifact = gql_taso_lsp_artifact!(
        "x86_64-unknown-linux-gnu",
        1,
        "9165be2d5b65f147b7d52ac85233423a574ea6fe8d957dbff33aeab5507baf08"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

fn terraform_ls() -> Option<&'static Artifact> {
    static AARCH64_MACOS: Artifact = terraform_ls_artifact!(
        "darwin_arm64",
        44,
        "07748aa989fc3b9f6e4538ff83bc2e607ebc20c7587ce6556ae555d631e70b1b"
    );
    static X86_64_MACOS: Artifact = terraform_ls_artifact!(
        "darwin_amd64",
        45,
        "25814afdbec9163de4ad8db58960195b9fc65ddc5405a5df7163bbdbd08b5325"
    );
    static AARCH64_LINUX: Artifact = terraform_ls_artifact!(
        "linux_arm64",
        43,
        "a72a6d9f72580cfc30cc06d3c973fd5f55790f62e3ddb195998435070d9af36d"
    );
    static X86_64_LINUX: Artifact = terraform_ls_artifact!(
        "linux_amd64",
        45,
        "fe2a158e4a1a8ec8047dae9e06c439b468412aa579929ba28b2e1258cedef9c0"
    );
    for_this_platform(&AARCH64_MACOS, &X86_64_MACOS, &AARCH64_LINUX, &X86_64_LINUX)
}

/// この OS・CPU 向けのもの。
fn for_this_platform(
    aarch64_macos: &'static Artifact,
    x86_64_macos: &'static Artifact,
    aarch64_linux: &'static Artifact,
    x86_64_linux: &'static Artifact,
) -> Option<&'static Artifact> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(aarch64_macos),
        ("macos", "x86_64") => Some(x86_64_macos),
        ("linux", "aarch64") => Some(aarch64_linux),
        ("linux", "x86_64") => Some(x86_64_linux),
        _ => None,
    }
}

/// インストールの進み具合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// ファイルを取得している。割合（%）は、分かるまで `None`。
    Downloading(Option<u8>),
    /// 確かめて展開している。または、npm がパッケージを入れている（npm は割合を出さない）。
    Installing,
}

impl Artifact {
    /// 最初の進み具合。
    pub fn first_step(&self) -> Progress {
        match self.fetch {
            Fetch::File { .. } => Progress::Downloading(None),
            Fetch::Npm { .. } => Progress::Installing,
        }
    }

    fn install_dir(&self, base: &Path) -> PathBuf {
        base.join(self.slug).join(self.version)
    }

    /// インストールしてあれば、そのディレクトリ。
    pub fn installed(&self, base: &Path) -> Option<PathBuf> {
        let dir = self.install_dir(base);
        dir.join(self.marker).is_file().then_some(dir)
    }

    /// ほかのバージョンをインストールしてあるか。
    pub fn has_other_version(&self, base: &Path) -> bool {
        !self.other_versions(base).is_empty()
    }

    /// インストールしてある、ほかのバージョンのディレクトリ。
    fn other_versions(&self, base: &Path) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(base.join(self.slug)) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter(|entry| {
                let name = entry.file_name();
                // `.` で始まるのは、インストールの途中のもの。
                name != self.version && !name.as_encoded_bytes().starts_with(b".")
            })
            .map(|entry| entry.path())
            .collect()
    }
}

/// `artifact` をダウンロードして `base` の下にインストールし、そのディレクトリを返す。
/// 済んだら、ほかのバージョンを消す（失敗したときは残す）。
/// npm は `search_path` から探す。進み具合が変わるたびに `report` を呼ぶ。
/// 時間がかかるので、バックグラウンドで呼ぶ。
pub fn install(
    artifact: &Artifact,
    base: &Path,
    search_path: &[PathBuf],
    report: &dyn Fn(Progress),
) -> Result<PathBuf> {
    // 同じアプリの別のウィンドウも同時にインストールしうるので、呼び出しごとに名前を変える。
    static STAGING: AtomicUsize = AtomicUsize::new(0);
    if let Some(dir) = artifact.installed(base) {
        return Ok(dir);
    }
    let parent = base.join(artifact.slug);
    fs::create_dir_all(&parent).with_context(|| {
        let parent = parent.display();
        tr_format!(
            "{parent} を作れません",
            "Couldn't create {parent}",
            "{parent}을(를) 만들 수 없습니다"
        )
    })?;
    remove_abandoned(&parent);
    // 途中で失敗しても、インストール先に壊れたものが残らないよう、隣で作ってから置き換える。
    let staging = parent.join(format!(
        ".{}-{}-{}",
        artifact.version,
        std::process::id(),
        STAGING.fetch_add(1, Ordering::Relaxed)
    ));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir(&staging)?;
    let result = populate(artifact, &staging, search_path, report);
    let finished = result.and_then(|()| {
        let target = artifact.install_dir(base);
        match fs::rename(&staging, &target) {
            Ok(()) => Ok(target),
            // ほかのウィンドウが先にインストールした。
            Err(_) if artifact.installed(base).is_some() => Ok(target),
            Err(error) => Err(error.into()),
        }
    });
    if staging.exists() {
        fs::remove_dir_all(&staging).ok();
    }
    if finished.is_ok() {
        for old in artifact.other_versions(base) {
            // 消せなくても、新しいものは使える。次に入れ替えるときに、また消す。
            fs::remove_dir_all(old).ok();
        }
    }
    finished
}

/// インストールの途中でアプリが終わって残ったものを、`parent` から消す。名前は
/// `.<バージョン>-<アプリのプロセスの番号>-<連番>`。
fn remove_abandoned(parent: &Path) {
    for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let owner = name
            .to_str()
            .filter(|name| name.starts_with('.'))
            .and_then(|name| name.rsplit('-').nth(1))
            .and_then(|pid| pid.parse().ok())
            .and_then(Pid::from_raw);
        // 権限がなくて確かめられないものは、動いているとみなす。
        if owner.is_some_and(|pid| test_kill_process(pid) == Err(Errno::SRCH)) {
            fs::remove_dir_all(entry.path()).ok();
        }
    }
}

/// `staging` に `artifact` の中身を用意する。
fn populate(
    artifact: &Artifact,
    staging: &Path,
    search_path: &[PathBuf],
    report: &dyn Fn(Progress),
) -> Result<()> {
    match &artifact.fetch {
        Fetch::File {
            url,
            digest,
            format,
        } => {
            let download = staging.join(".download");
            fetch(url, &download, |percent| {
                report(Progress::Downloading(Some(percent)));
            })?;
            report(Progress::Installing);
            verify(&download, digest)?;
            unpack(&download, format, artifact.marker, staging)?;
            if download.exists() {
                fs::remove_file(&download)?;
            }
            let marker = staging.join(artifact.marker);
            if !marker.is_file() {
                let marker = artifact.marker;
                bail!(tr_format!(
                    "展開したファイルに {marker} がありません",
                    "{marker} is missing from the extracted files",
                    "압축을 푼 파일에 {marker}이(가) 없습니다"
                ));
            }
            make_executable(&marker)
        }
        Fetch::Npm { manifest, lockfile } => {
            fs::write(staging.join("package.json"), manifest)?;
            fs::write(staging.join("package-lock.json"), lockfile)?;
            npm_ci(staging, search_path)?;
            if !staging.join(artifact.marker).is_file() {
                let marker = artifact.marker;
                bail!(tr_format!(
                    "インストールしたパッケージに {marker} がありません",
                    "{marker} is missing from the installed package",
                    "설치한 패키지에 {marker}이(가) 없습니다"
                ));
            }
            Ok(())
        }
    }
}

/// `dir` の `package-lock.json` のとおりに入れる。ハッシュは npm が確かめる。
fn npm_ci(dir: &Path, search_path: &[PathBuf]) -> Result<()> {
    let npm = find_executable("npm", search_path).context(tr!(
        "npm が見つかりません（Node.js を入れてください）",
        "npm was not found (install Node.js)",
        "npm을 찾을 수 없습니다(Node.js를 설치하세요)"
    ))?;
    // npm は `#!/usr/bin/env node` で動くので、GUI から起動して PATH に Node がなくても
    // 見つかるよう、探した場所を PATH にする。
    let path = std::env::join_paths(search_path).context(tr!(
        "PATH を作れません",
        "Couldn't build PATH",
        "PATH를 만들 수 없습니다"
    ))?;
    let output = ProcessGroup::output(
        Command::new(npm)
            .args([
                "ci",
                "--ignore-scripts",
                "--omit=dev",
                "--no-audit",
                "--no-fund",
            ])
            .args(["--no-update-notifier", "--loglevel=error"])
            .current_dir(dir)
            .env("PATH", path),
    )
    .context(tr!(
        "npm を実行できません",
        "Couldn't run npm",
        "npm을 실행할 수 없습니다"
    ))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.trim();
        bail!(tr_format!(
            "npm でインストールできません: {reason}",
            "npm couldn't install the package: {reason}",
            "npm으로 설치할 수 없습니다: {reason}"
        ));
    }
    Ok(())
}

/// `file` のハッシュが `digest` と一致するかを確かめる。
fn verify(file: &Path, digest: &Digest) -> Result<()> {
    let (actual, expected) = match digest {
        Digest::Sha256(expected) => (hash_file::<Sha256>(file)?, *expected),
        Digest::Sha512(expected) => (hash_file::<Sha512>(file)?, *expected),
    };
    if !actual.eq_ignore_ascii_case(expected) {
        bail!(tr!(
            "ダウンロードしたファイルのハッシュが一致しません（改ざんか破損のおそれがあります）",
            "The downloaded file's hash doesn't match (it may have been tampered with or corrupted)",
            "다운로드한 파일의 해시가 일치하지 않습니다(변조되었거나 손상되었을 수 있습니다)"
        ));
    }
    Ok(())
}

fn unpack(download: &Path, format: &Format, file: &str, staging: &Path) -> Result<()> {
    match format {
        Format::Plain => fs::rename(download, staging.join(file))?,
        Format::Gzip => {
            let output = fs::File::create(staging.join(file))?;
            let status = ProcessGroup::new()?
                .spawn(
                    Command::new("gunzip")
                        .arg("--stdout")
                        .arg("--")
                        .arg(download)
                        .stdin(Stdio::null())
                        .stdout(output),
                )
                .and_then(|gunzip| Ok(gunzip.wait()?))
                .context(tr!(
                    "gunzip を実行できません",
                    "Couldn't run gunzip",
                    "gunzip을 실행할 수 없습니다"
                ))?;
            if !status.success() {
                bail!(tr!(
                    "展開できません（gunzip）",
                    "Couldn't extract the file (gunzip)",
                    "압축을 풀 수 없습니다(gunzip)"
                ));
            }
        }
        Format::TarGz | Format::WrappedTarGz => {
            let wrapped = matches!(format, Format::WrappedTarGz);
            let output = ProcessGroup::output(
                Command::new("tar")
                    .arg("-xzf")
                    .arg(download)
                    .arg("-C")
                    .arg(staging)
                    .args(wrapped.then_some("--strip-components=1")),
            )
            .context(tr!(
                "tar を実行できません",
                "Couldn't run tar",
                "tar를 실행할 수 없습니다"
            ))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let reason = stderr.trim();
                bail!(tr_format!(
                    "展開できません（tar）: {reason}",
                    "Couldn't extract the file (tar): {reason}",
                    "압축을 풀 수 없습니다(tar): {reason}"
                ));
            }
        }
        Format::Zip => {
            let output = ProcessGroup::output(
                Command::new("unzip")
                    .arg("-q")
                    .arg(download)
                    .arg("-d")
                    .arg(staging),
            )
            .context(tr!(
                "unzip を実行できません",
                "Couldn't run unzip",
                "unzip을 실행할 수 없습니다"
            ))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let reason = stderr.trim();
                bail!(tr_format!(
                    "展開できません（unzip）: {reason}",
                    "Couldn't extract the file (unzip): {reason}",
                    "압축을 풀 수 없습니다(unzip): {reason}"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::process::Command;

    use super::{
        Digest, Fetch, Format, Package, Progress, artifact, hash_file, install, unpack, verify,
    };

    const PACKAGES: [Package; 17] = [
        Package::RustAnalyzer,
        Package::Tsc,
        Package::Vtsls,
        Package::VueServers,
        Package::WebServers,
        Package::PhpTasoLsp,
        Package::LaravelLsp,
        Package::YamlServer,
        Package::DockerfileServer,
        Package::BashTasoLsp,
        Package::Ty,
        Package::Tombi,
        Package::TerraformLs,
        Package::GqlTasoLsp,
        Package::HtmlClassTasoLsp,
        Package::EmmyLua,
        Package::Protols,
    ];

    #[test]
    fn the_taso_servers_are_taken_from_the_release_of_their_version() {
        for (package, name) in [
            (Package::PhpTasoLsp, "php-taso-lsp"),
            (Package::BashTasoLsp, "bash-taso-lsp"),
            (Package::GqlTasoLsp, "gql-taso-lsp"),
            (Package::HtmlClassTasoLsp, "html-class-taso-lsp"),
        ] {
            let Some(artifact) = artifact(package) else {
                return;
            };
            let version = artifact.version;
            let Fetch::File {
                url,
                digest,
                format,
            } = &artifact.fetch
            else {
                panic!("リリースのファイルを取っていない");
            };
            let release = format!("https://github.com/faiare/{name}/releases/download/v{version}/");
            let file = url.strip_prefix(&release).expect(url);
            assert!(file.starts_with(&format!("{name}-{version}-")), "{url}");
            assert!(file.contains(std::env::consts::ARCH), "{url}");
            assert!(file.ends_with(".tar.gz"), "{url}");
            let source = artifact.source.label();
            assert!(source.contains(file), "{source}");
            assert!(matches!(digest, Digest::Sha256(_)));
            assert!(matches!(format, Format::WrappedTarGz));
            assert_eq!(artifact.slug, name);
            assert_eq!(artifact.marker, name);
        }
        if let Some(artifact) = artifact(Package::GqlTasoLsp) {
            assert_eq!(artifact.version, "0.1.1");
        }
    }

    #[test]
    fn emmylua_and_protols_are_taken_from_the_release_of_their_version() {
        for (package, repository, name, marker) in [
            (
                Package::EmmyLua,
                "EmmyLuaLs/emmylua-analyzer-rust",
                "emmylua",
                "emmylua_ls",
            ),
            (Package::Protols, "coder3101/protols", "protols", "protols"),
        ] {
            let Some(artifact) = artifact(package) else {
                return;
            };
            let version = artifact.version;
            let Fetch::File {
                url,
                digest,
                format,
            } = &artifact.fetch
            else {
                panic!("リリースのファイルを取っていない");
            };
            let release = format!("https://github.com/{repository}/releases/download/{version}/");
            let file = url.strip_prefix(&release).expect(url);
            assert!(file.starts_with(&format!("{marker}-")), "{url}");
            assert!(file.ends_with(".tar.gz"), "{url}");
            let source = artifact.source.label();
            assert!(source.contains(file), "{source}");
            assert!(matches!(digest, Digest::Sha256(_)));
            // 実行ファイルは、ディレクトリに包まれていない。
            assert!(matches!(format, Format::TarGz));
            assert_eq!(artifact.slug, name);
            assert_eq!(artifact.marker, marker);
        }
    }

    #[test]
    fn every_supported_platform_has_pinned_artifacts() {
        if !matches!(
            (std::env::consts::OS, std::env::consts::ARCH),
            ("macos" | "linux", "aarch64" | "x86_64")
        ) {
            return;
        }
        for package in PACKAGES {
            let artifact = artifact(package).unwrap();
            match &artifact.fetch {
                Fetch::File { url, digest, .. } => {
                    assert!(url.starts_with("https://"), "{package:?}");
                    let (hex, length) = match digest {
                        Digest::Sha256(hex) => (hex, 64),
                        Digest::Sha512(hex) => (hex, 128),
                    };
                    assert_eq!(hex.len(), length);
                    assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
                }
                Fetch::Npm { manifest, lockfile } => {
                    serde_json::from_str::<serde_json::Value>(manifest).unwrap();
                    let lockfile: serde_json::Value = serde_json::from_str(lockfile).unwrap();
                    let packages = lockfile["packages"].as_object().unwrap();
                    // ルート（""）以外のすべてが、npm の公式のレジストリから、ハッシュ付きで入る。
                    for (path, entry) in packages.iter().filter(|(path, _)| !path.is_empty()) {
                        let resolved = entry["resolved"].as_str().unwrap_or_default();
                        let integrity = entry["integrity"].as_str().unwrap_or_default();
                        assert!(
                            resolved.starts_with("https://registry.npmjs.org/"),
                            "{path}"
                        );
                        assert!(integrity.starts_with("sha512-"), "{path}");
                    }
                }
            }
        }
    }

    #[test]
    fn verify_accepts_the_right_hash_and_rejects_others() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, "abc").unwrap();
        // "abc" の SHA-256。
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hash_file::<sha2::Sha256>(&file).unwrap(), sha256);
        assert!(verify(&file, &Digest::Sha256(sha256)).is_ok());
        assert!(
            verify(
                &file,
                &Digest::Sha256("0000000000000000000000000000000000000000000000000000000000000000")
            )
            .is_err()
        );
    }

    #[test]
    fn unpacks_gzip_and_tar_gz() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("server");
        fs::write(&source, "#!/bin/sh\n").unwrap();
        assert!(
            Command::new("gzip")
                .arg("-k")
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        let gz_staging = dir.path().join("gz");
        fs::create_dir(&gz_staging).unwrap();
        unpack(
            &source.with_extension("gz"),
            &Format::Gzip,
            "server",
            &gz_staging,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(gz_staging.join("server")).unwrap(),
            "#!/bin/sh\n"
        );

        let package = dir.path().join("package/lib");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("tsc"), "bin").unwrap();
        let tarball = dir.path().join("p.tgz");
        assert!(
            Command::new("tar")
                .arg("-czf")
                .arg(&tarball)
                .arg("-C")
                .arg(dir.path())
                .arg("package")
                .status()
                .unwrap()
                .success()
        );
        let tar_staging = dir.path().join("tar");
        fs::create_dir(&tar_staging).unwrap();
        unpack(&tarball, &Format::TarGz, "package/lib/tsc", &tar_staging).unwrap();
        assert_eq!(
            fs::read_to_string(tar_staging.join("package/lib/tsc")).unwrap(),
            "bin"
        );
    }

    #[test]
    fn unpacks_a_wrapped_tar_gz_without_its_top_directory() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = dir.path().join("server-1.0-target");
        fs::create_dir_all(wrapper.join("docs")).unwrap();
        fs::write(wrapper.join("server"), "bin").unwrap();
        fs::write(wrapper.join("docs/LICENSE"), "license").unwrap();
        let tarball = dir.path().join("p.tar.gz");
        assert!(
            Command::new("tar")
                .arg("-czf")
                .arg(&tarball)
                .arg("-C")
                .arg(dir.path())
                .arg("server-1.0-target")
                .status()
                .unwrap()
                .success()
        );
        let staging = dir.path().join("staging");
        fs::create_dir(&staging).unwrap();

        unpack(&tarball, &Format::WrappedTarGz, "server", &staging).unwrap();

        assert_eq!(fs::read_to_string(staging.join("server")).unwrap(), "bin");
        assert_eq!(
            fs::read_to_string(staging.join("docs/LICENSE")).unwrap(),
            "license"
        );
        assert!(!staging.join("server-1.0-target").exists());
    }

    /// 中身が `script` の `npm` を置いた、実行ファイルを探すディレクトリ。
    #[cfg(unix)]
    fn fake_npm(dir: &std::path::Path, script: &str) -> Vec<std::path::PathBuf> {
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("npm"), format!("#!/bin/sh\n{script}\n")).unwrap();
        super::make_executable(&bin.join("npm")).unwrap();
        vec![bin]
    }

    #[cfg(unix)]
    #[test]
    fn installing_a_version_removes_the_others_of_the_same_server_only() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("servers");
        let artifact = artifact(Package::Vtsls).unwrap();
        for old in [
            "vtsls/0.0.1/node_modules",
            "vtsls/0.0.2",
            "typescript/0.0.1",
        ] {
            fs::create_dir_all(base.join(old)).unwrap();
        }
        // ほかに動いているアプリが、インストールしている途中のもの。
        fs::create_dir_all(base.join("vtsls/.0.0.2-1-0")).unwrap();
        // 途中で終わったアプリが残したもの。
        let mut ended = Command::new("/bin/sh").args(["-c", ":"]).spawn().unwrap();
        ended.wait().unwrap();
        let abandoned = base.join(format!("vtsls/.0.0.2-{}-0/node_modules", ended.id()));
        fs::create_dir_all(&abandoned).unwrap();
        let marker = std::path::Path::new(artifact.marker);
        let npm = fake_npm(
            dir.path(),
            &format!(
                "/bin/mkdir -p {}\necho > {}",
                marker.parent().unwrap().display(),
                marker.display()
            ),
        );

        let installed = install(artifact, &base, &npm, &|_| {}).unwrap();

        assert_eq!(artifact.installed(&base), Some(installed));
        assert!(!artifact.has_other_version(&base));
        assert!(!base.join("vtsls/0.0.1").exists());
        assert!(!base.join("vtsls/0.0.2").exists());
        assert!(base.join("vtsls/.0.0.2-1-0").exists());
        assert!(!abandoned.parent().unwrap().exists());
        assert!(base.join("typescript/0.0.1").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_installation_keeps_the_other_versions() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("servers");
        let artifact = artifact(Package::Vtsls).unwrap();
        fs::create_dir_all(base.join("vtsls/0.0.1")).unwrap();
        let npm = fake_npm(dir.path(), "exit 1");

        assert!(install(artifact, &base, &npm, &|_| {}).is_err());

        assert_eq!(artifact.installed(&base), None);
        assert!(base.join("vtsls/0.0.1").exists());
    }

    /// ネットワークから実際にダウンロードする（npm のパッケージには Node.js が要る）。
    /// `cargo test -- --ignored` で実行する。
    #[test]
    #[ignore = "ネットワークを使う"]
    fn installs_the_pinned_servers_from_the_network() {
        let dir = tempfile::tempdir().unwrap();
        let search_path = crate::lsp::servers::search_path(
            std::env::var_os("PATH").as_deref(),
            crate::app_data::home_dir().as_deref(),
        );
        for package in PACKAGES {
            let artifact = artifact(package).unwrap();
            let steps = RefCell::new(Vec::new());
            let installed = install(artifact, dir.path(), &search_path, &|step| {
                steps.borrow_mut().push(step);
            })
            .unwrap();
            if let Fetch::File { .. } = artifact.fetch {
                let steps = steps.into_inner();
                assert!(
                    steps.ends_with(&[Progress::Downloading(Some(100)), Progress::Installing]),
                    "{package:?}: {steps:?}"
                );
            }
            assert_eq!(artifact.installed(dir.path()), Some(installed.clone()));
            if let Package::RustAnalyzer | Package::Tsc = package {
                let output = Command::new(installed.join(artifact.marker))
                    .arg("--version")
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{package:?}");
            }
        }
    }

    #[test]
    fn unpacks_zip() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("terraform-ls"), "bin").unwrap();
        fs::write(dir.path().join("LICENSE.txt"), "license").unwrap();
        let archive = dir.path().join("p.zip");
        assert!(
            Command::new("python3")
                .args(["-I", "-m", "zipfile", "-c"])
                .arg(&archive)
                .arg(dir.path().join("terraform-ls"))
                .arg(dir.path().join("LICENSE.txt"))
                .status()
                .unwrap()
                .success()
        );
        let staging = dir.path().join("staging");
        fs::create_dir(&staging).unwrap();

        unpack(&archive, &Format::Zip, "terraform-ls", &staging).unwrap();

        assert_eq!(
            fs::read_to_string(staging.join("terraform-ls")).unwrap(),
            "bin"
        );
        assert_eq!(
            fs::read_to_string(staging.join("LICENSE.txt")).unwrap(),
            "license"
        );
    }

    #[test]
    fn ty_tombi_and_terraform_ls_are_taken_from_the_release_of_their_version() {
        for package in [Package::Ty, Package::Tombi, Package::TerraformLs] {
            let Some(artifact) = artifact(package) else {
                continue;
            };
            let Fetch::File { url, .. } = &artifact.fetch else {
                panic!("リリースのファイルを取っていない: {package:?}");
            };
            assert!(url.contains(artifact.version), "{url}");
        }
    }
}

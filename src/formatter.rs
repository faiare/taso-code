//! プロジェクトのフォーマッタによる整形。
//!
//! 使うのは、プロジェクトに入っているもの（`node_modules` の Prettier・Biome・oxfmt、`vendor` の
//! Pint・PHP CS Fixer）、Cargo のプロジェクトの rustfmt、Go の gofmt と、設定のある Python の Ruff・Black
//! （[`python`]）。プロジェクトの設定に従ったり、プロジェクトの中のプログラムを動かしたりするので、
//! 信頼したプロジェクトでだけ使う。ないときの整形の決まりは [`editorconfig`] が読む。
//!
//! 選択範囲だけの整形は、範囲を指定できるフォーマッタでだけ行う（[`PartOption`]）。

pub mod editorconfig;
mod python;

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};

use crate::child_process::ProcessGroup;
use crate::editing::reformat::{follow, whole_lines};
use crate::languages;
use crate::localization::{tr, tr_format};

/// 終わらないフォーマッタを止めるまでの時間。
const TIMEOUT: Duration = Duration::from_secs(30);

/// 終わったかを確かめる間隔。
const POLL: Duration = Duration::from_millis(5);

/// 1 つのファイルを整形するコマンド。
#[derive(Debug, PartialEq, Eq)]
pub struct Formatter {
    pub name: &'static str,
    program: PathBuf,
    args: Vec<OsString>,
    dir: PathBuf,
    input: Input,
    part: PartOption,
    /// 設定に書かれていなくて、ファイルの種類が分からないと断られたら足す、Prettier のプラグイン。
    plugin: Option<&'static str>,
}

/// 対応しているフォーマッタ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Rustfmt,
    Gofmt,
    Ruff,
    Black,
    Pint,
    PhpCsFixer,
    Oxfmt,
    Biome,
    Prettier,
}

impl Tool {
    const ALL: [Self; 9] = [
        Self::Rustfmt,
        Self::Gofmt,
        Self::Ruff,
        Self::Black,
        Self::Pint,
        Self::PhpCsFixer,
        Self::Oxfmt,
        Self::Biome,
        Self::Prettier,
    ];

    /// `language`（`languages::language_for`）を整形できるもの。
    pub fn for_language(language: &str) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|tool| tool.supports(language))
            .collect()
    }

    fn supports(self, language: &str) -> bool {
        match self {
            Self::Rustfmt => language == "rust",
            Self::Gofmt => language == "go",
            Self::Ruff | Self::Black => language == "python",
            Self::Pint | Self::PhpCsFixer => language == "php",
            Self::Oxfmt => matches!(
                language,
                "typescript"
                    | "tsx"
                    | "javascript"
                    | "json"
                    | "css"
                    | "graphql"
                    | "html"
                    | "vue"
                    | "astro"
                    | "svelte"
                    | "yaml"
                    | "markdown"
                    | "toml"
            ),
            Self::Biome => matches!(
                language,
                "typescript"
                    | "tsx"
                    | "javascript"
                    | "json"
                    | "css"
                    | "graphql"
                    | "astro"
                    | "svelte"
            ),
            Self::Prettier => matches!(
                language,
                "typescript"
                    | "tsx"
                    | "javascript"
                    | "json"
                    | "css"
                    | "graphql"
                    | "html"
                    | "vue"
                    // プラグインがあるときだけ（`prettier_plugin`）。
                    | "astro"
                    | "svelte"
                    | "yaml"
                    | "markdown"
            ),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rustfmt => "rustfmt",
            Self::Gofmt => "gofmt",
            Self::Ruff => "Ruff",
            Self::Black => "Black",
            Self::Pint => "Pint",
            Self::PhpCsFixer => "PHP CS Fixer",
            Self::Oxfmt => "oxfmt",
            Self::Biome => "Biome",
            Self::Prettier => "Prettier",
        }
    }
}

/// ファイルの一部だけを整形させるオプション。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PartOption {
    /// 一部だけの整形ができない。
    None,
    /// ほかの種類のファイルならできる。
    NotForLanguage,
    Prettier,
    Ruff,
    Black,
    /// 安定版にはなく、nightly だけにある。
    Rustfmt,
}

impl PartOption {
    /// `text` の `part` だけを整形させる引数と、対応していない版が断るオプションの名前。
    fn args(self, text: &str, part: &Range<usize>) -> Option<(Vec<String>, &'static str)> {
        let lines = whole_lines(text, part);
        // 1 から数えた、最初と最後の行。
        let first = text[..lines.start].matches('\n').count() + 1;
        let last = first + text[lines].lines().count().saturating_sub(1);
        Some(match self {
            Self::None | Self::NotForLanguage => return None,
            Self::Prettier => {
                // JavaScript の文字列の位置（UTF-16）で数える。
                let units = |end: usize| text[..end].encode_utf16().count();
                let args = vec![
                    format!("--range-start={}", units(part.start)),
                    format!("--range-end={}", units(part.end)),
                    // 決まった改行に揃えると、範囲の外の改行まで変わる。
                    "--end-of-line=auto".to_owned(),
                ];
                (args, "--range-start")
            }
            // 終わりの行は含まれない。
            Self::Ruff => (vec![format!("--range={first}-{}", last + 1)], "--range"),
            Self::Black => (
                vec![format!("--line-ranges={first}-{last}")],
                "--line-ranges",
            ),
            Self::Rustfmt => {
                let ranges = format!(r#"[{{"file":"stdin","range":[{first},{last}]}}]"#);
                let args = vec![
                    "--unstable-features".to_owned(),
                    "--file-lines".to_owned(),
                    ranges,
                ];
                (args, "unstable-features")
            }
        })
    }
}

/// 失敗の理由 `output` が、オプション `option` を知らないというものか。
fn rejects_option(output: &str, option: &str) -> bool {
    output.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        line.contains(option)
            && [
                "unrecognized option",
                "unexpected argument",
                "no such option",
            ]
            .iter()
            .any(|reason| line.contains(reason))
    })
}

/// 失敗の理由 `reason` が、Prettier がファイルの種類か、設定に書かれたパーサーを知らないというものか。
fn lacks_parser(reason: &str) -> bool {
    ["No parser could be inferred", "Couldn't resolve parser"]
        .iter()
        .any(|message| reason.contains(message))
}

/// 選択範囲だけの整形を、`name` ができないこと。
pub fn part_unsupported(name: &str) -> anyhow::Error {
    anyhow!(tr_format!(
        "{name} は、選択範囲だけの整形に対応していません",
        "{name} can't reformat only the selection",
        "{name}은(는) 선택 영역만 서식 지정하는 기능을 지원하지 않습니다"
    ))
}

#[derive(Debug, PartialEq, Eq)]
enum Input {
    /// 標準入力で渡し、標準出力で受け取る。
    Stdin,
    /// 一時ファイルに書いて渡し、書き換えさせる。パスは引数の最後に付ける。
    File,
}

impl Formatter {
    /// `root` のプロジェクトの `path`（言語は `language`）に使うフォーマッタ。なければ `None`。
    ///
    /// `search_path` は、プロジェクトに入っていないもの（rustfmt など）を探すディレクトリ。
    /// `chosen` があれば、それだけを探す（設定のファイルがなくても使う）。なければ、プロジェクトの
    /// 設定から選ぶ。
    pub fn find(
        path: &Path,
        root: &Path,
        language: &str,
        search_path: &[PathBuf],
        chosen: Option<Tool>,
    ) -> Option<Self> {
        // ファイルに近いディレクトリを優先する（モノレポのパッケージなど）。
        let dirs = || {
            path.ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(root))
        };
        match language {
            "rust" => {
                let manifests: Vec<PathBuf> = dirs()
                    .map(|dir| dir.join("Cargo.toml"))
                    .filter(|manifest| manifest.is_file())
                    .collect();
                let dir = path.parent().filter(|_| !manifests.is_empty())?;
                let mut args = vec!["--emit".into(), "stdout".into()];
                // 標準入力で渡すと、`Cargo.toml` のエディションは読まれない。
                if let Some(edition) = manifests.iter().find_map(|manifest| edition(manifest)) {
                    args.extend(["--edition".into(), edition.into()]);
                }
                Some(Self {
                    name: Tool::Rustfmt.name(),
                    program: on_search_path("rustfmt", search_path)?,
                    args,
                    // `rustfmt.toml` と `rust-toolchain.toml` は、作業ディレクトリから探される。
                    dir: dir.to_path_buf(),
                    input: Input::Stdin,
                    part: PartOption::Rustfmt,
                    plugin: None,
                })
            }
            // 設定を持たないので、Go のファイルならいつでも使う。
            "go" => Some(Self {
                name: Tool::Gofmt.name(),
                program: on_search_path("gofmt", search_path)?,
                args: Vec::new(),
                dir: path.parent()?.to_path_buf(),
                input: Input::Stdin,
                part: PartOption::None,
                plugin: None,
            }),
            "python" => python::find(path, &dirs().collect::<Vec<_>>(), search_path, chosen),
            "php" => dirs().find_map(|dir| match chosen {
                Some(Tool::Pint) => pint(dir),
                Some(Tool::PhpCsFixer) => php_cs_fixer(dir, false),
                _ => pint(dir).or_else(|| php_cs_fixer(dir, true)),
            }),
            _ => dirs().find_map(|dir| {
                let bin = dir.join("node_modules/.bin");
                let biome = |needs_config| biome(path, root, dir, &bin, language, needs_config);
                let oxfmt = |needs_config| oxfmt(path, root, dir, &bin, language, needs_config);
                let prettier = || prettier(path, root, dir, &bin, language);
                match chosen {
                    Some(Tool::Oxfmt) => oxfmt(false),
                    Some(Tool::Biome) => biome(false),
                    Some(Tool::Prettier) => prettier(),
                    // Biome は、既定では Astro のフロントマターと Svelte の `<script>` しか整形しない。
                    // Prettier のプラグインが入っていれば、そちらで整形するプロジェクトとみなす。
                    _ if prettier_plugin(language).is_some() => {
                        oxfmt(true).or_else(prettier).or_else(|| biome(true))
                    }
                    // oxfmt は整形しかしないが、Biome の設定は lint だけのこともある。
                    _ => oxfmt(true).or_else(|| biome(true)).or_else(prettier),
                }
            }),
        }
    }

    /// `text`（`path` の中身）を整形したもの。`search_path` を `PATH` にして動かす。
    pub fn run(&self, path: &Path, text: &str, search_path: &[PathBuf]) -> Result<String> {
        self.run_with(path, text, search_path, None)
    }

    /// `text` のうち `parts`（前から順に並び、重ならない）だけを整形したもの。フォーマッタは、
    /// 範囲を行や文の単位に広げることがある。一部だけの整形ができなければ、何もせず誤りを返す。
    pub fn run_parts(
        &self,
        path: &Path,
        text: &str,
        parts: &[Range<usize>],
        search_path: &[PathBuf],
    ) -> Result<String> {
        let mut text = text.to_owned();
        let mut parts = parts.to_vec();
        // 1 度に 1 つの範囲しか渡せないものがある。前の範囲がずれにくいよう、後ろから行う。
        for ix in (0..parts.len()).rev() {
            let Some((args, option)) = self.part.args(&text, &parts[ix]) else {
                if self.part == PartOption::NotForLanguage {
                    let name = self.name;
                    bail!(tr_format!(
                        "{name} は、この種類のファイルでは、選択範囲だけの整形に対応していません",
                        "{name} can't reformat only the selection in this type of file",
                        "{name}은(는) 이 유형의 파일에서 선택 영역만 서식 지정하는 기능을 지원하지 않습니다"
                    ));
                }
                return Err(part_unsupported(self.name));
            };
            let formatted = self.run_with(path, &text, search_path, Some((args, option)))?;
            parts = follow(&text, &formatted, &parts);
            text = formatted;
        }
        Ok(text)
    }

    /// `part` は、一部だけを整形させる引数と、対応していない版が断るオプションの名前。
    fn run_with(
        &self,
        path: &Path,
        text: &str,
        search_path: &[PathBuf],
        part: Option<(Vec<String>, &str)>,
    ) -> Result<String> {
        let result = self.run_once(path, text, search_path, part.clone(), None);
        // 引数で渡すと、設定に書かれたプラグインが外れるので、初めからは渡さない。
        match (&result, self.plugin) {
            (Err(error), Some(_)) if lacks_parser(&error.to_string()) => {
                self.run_once(path, text, search_path, part, self.plugin)
            }
            _ => result,
        }
    }

    fn run_once(
        &self,
        path: &Path,
        text: &str,
        search_path: &[PathBuf],
        part: Option<(Vec<String>, &str)>,
        plugin: Option<&str>,
    ) -> Result<String> {
        let (part_args, part_option) = part.unzip();
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .args(part_args.unwrap_or_default())
            .args(plugin.map(|plugin| format!("--plugin={plugin}")))
            .current_dir(&self.dir)
            .env("PATH", std::env::join_paths(search_path)?)
            // TypeScript の設定を読むときなどの Node.js の警告が、失敗の理由より先に出る。
            .env("NODE_NO_WARNINGS", "1");
        match self.input {
            Input::Stdin => {
                let output = self.output(command, Some(text), part_option)?;
                // 除外の設定に当たるファイルに、何も出さずに成功するものがある（Black 25.1 など）。
                // そのまま使うと、中身が消える。
                Ok(if output.is_empty() && !text.trim().is_empty() {
                    text.to_owned()
                } else {
                    output
                })
            }
            Input::File => {
                let scratch = Scratch::new()?;
                // ファイルの名前で決まりを変えるフォーマッタがあるので、名前は揃える。
                let file = scratch
                    .0
                    .join(named_as(path, "php").file_name().context(tr!(
                        "名前がありません",
                        "The file has no name",
                        "파일 이름이 없습니다"
                    ))?);
                fs::write(&file, text)?;
                self.output(
                    {
                        command.arg(&file);
                        command
                    },
                    None,
                    part_option,
                )?;
                Ok(fs::read_to_string(&file)?)
            }
        }
    }

    /// `command` に `input` を渡して動かし、標準出力を返す。`part_option` は、一部だけを整形させる
    /// オプションの名前。
    fn output(
        &self,
        mut command: Command,
        input: Option<&str>,
        part_option: Option<&str>,
    ) -> Result<String> {
        let name = self.name;
        let mut group = ProcessGroup::new()?;
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = group.spawn(&mut command).map_err(|error| {
            anyhow!(tr_format!(
                "{name} を起動できません: {error}",
                "Couldn't start {name}: {error}",
                "{name}을(를) 시작할 수 없습니다: {error}"
            ))
        })?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        // 出力がたまると止まるので、書くのも読むのも並行して行う。
        thread::scope(|scope| {
            if let (Some(mut stdin), Some(input)) = (stdin, input) {
                // 読まずに終わったときの失敗は、終了コードで分かる。
                scope.spawn(move || stdin.write_all(input.as_bytes()).ok());
            }
            let stdout = scope.spawn(move || read_all(stdout));
            let stderr = scope.spawn(move || read_all(stderr));
            let started = Instant::now();
            let status = loop {
                if let Some(status) = group.try_wait()? {
                    break status;
                }
                if started.elapsed() > TIMEOUT {
                    // 孫のプロセスが残ると出力が閉じず、読み終わらない。
                    group.kill();
                    bail!(tr_format!(
                        "{name} が時間内に終わりませんでした",
                        "{name} timed out",
                        "{name}이(가) 제시간에 끝나지 않았습니다"
                    ));
                }
                thread::sleep(POLL);
            };
            let output = stdout.join().map_err(|_| {
                anyhow!(tr!(
                    "出力を読めませんでした",
                    "Couldn't read the output",
                    "출력을 읽지 못했습니다"
                ))
            })?;
            let errors = stderr.join().map_err(|_| {
                anyhow!(tr!(
                    "出力を読めませんでした",
                    "Couldn't read the output",
                    "출력을 읽지 못했습니다"
                ))
            })?;
            if !status.success() {
                let errors = String::from_utf8_lossy(&errors).into_owned();
                if part_option.is_some_and(|option| rejects_option(&errors, option)) {
                    return Err(part_unsupported(self.name));
                }
                // PHP のフォーマッタは、理由を標準出力に書く。
                let reason = [errors, String::from_utf8_lossy(&output).into_owned()]
                    .iter()
                    .flat_map(|text| text.lines())
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .map_or_else(|| status.to_string(), str::to_owned);
                bail!("{name}: {reason}");
            }
            Ok(String::from_utf8(output)?)
        })
    }
}

fn on_search_path(program: &str, search_path: &[PathBuf]) -> Option<PathBuf> {
    search_path
        .iter()
        .map(|dir| dir.join(program))
        .find(|program| program.is_file())
}

fn read_all(pipe: Option<impl std::io::Read>) -> Vec<u8> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        // 途中で切れても、読めたところまでを使う。
        pipe.read_to_end(&mut bytes).ok();
    }
    bytes
}

/// 使い終わったら消す、一時ディレクトリ。
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "taso-code-format-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // すでにあれば失敗する（ほかの利用者が先に置いたものに書かない）。
        let mut builder = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

/// `Cargo.toml` に書かれたエディション（`workspace.package` のものも含む）。
fn edition(manifest: &Path) -> Option<String> {
    fs::read_to_string(manifest).ok()?.lines().find_map(|line| {
        let value = line.trim().strip_prefix("edition")?.trim_start();
        let value = value.strip_prefix('=')?.trim_start().strip_prefix('"')?;
        Some(value.split_once('"')?.0.to_owned())
    })
}

/// 作業ディレクトリを `dir` にして動かす、PHP のフォーマッタ。
fn php_formatter(tool: Tool, dir: &Path, program: PathBuf, args: Vec<OsString>) -> Formatter {
    Formatter {
        name: tool.name(),
        program,
        args,
        dir: dir.to_path_buf(),
        input: Input::File,
        part: PartOption::None,
        plugin: None,
    }
}

fn pint(dir: &Path) -> Option<Formatter> {
    let program = dir.join("vendor/bin/pint");
    program
        .is_file()
        .then(|| php_formatter(Tool::Pint, dir, program, Vec::new()))
}

/// `needs_config` なら、設定のファイルがあるときだけ使う。
fn php_cs_fixer(dir: &Path, needs_config: bool) -> Option<Formatter> {
    let program = dir.join("vendor/bin/php-cs-fixer");
    let config = [".php-cs-fixer.php", ".php-cs-fixer.dist.php"]
        .iter()
        .map(|name| dir.join(name))
        .find(|config| config.is_file());
    (program.is_file() && (config.is_some() || !needs_config)).then(|| {
        let mut args = vec!["fix".into(), "--using-cache=no".into()];
        if let Some(config) = config {
            let mut config_arg = OsString::from("--config=");
            config_arg.push(config);
            args.push(config_arg);
        }
        php_formatter(Tool::PhpCsFixer, dir, program, args)
    })
}

/// `path` に近い順に `root` まで探した、`names` のどれかのファイルがあるディレクトリ。
///
/// モノレポでは設定と `node_modules` の階層が違うことがあるので、設定は `node_modules` と別に探す。
fn config_dir<'a>(path: &'a Path, root: &Path, names: &[&str]) -> Option<&'a Path> {
    path.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| names.iter().any(|name| dir.join(name).is_file()))
}

/// `language` として整形させるときの、`path` の名前。
///
/// フォーマッタは拡張子から種類を決めるので、利用者がほかの種類を選んだファイルには、その種類の
/// 拡張子を足す（設定のファイルを探す場所は変わらない）。
fn named_as(path: &Path, language: &str) -> PathBuf {
    let extension = match language {
        _ if languages::language_for(path) == language => return path.to_path_buf(),
        "typescript" => "ts",
        "javascript" => "js",
        "python" => "py",
        "markdown" => "md",
        // ほかは、言語の名前がそのまま拡張子になる。
        _ => language,
    };
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    name.into()
}

/// `dir` の `bin` にある oxfmt。`needs_config` なら、設定のファイルがあるときだけ使う。
fn oxfmt(
    path: &Path,
    root: &Path,
    dir: &Path,
    bin: &Path,
    language: &str,
    needs_config: bool,
) -> Option<Formatter> {
    let program = bin.join("oxfmt");
    let configs = [
        ".oxfmtrc.json",
        ".oxfmtrc.jsonc",
        "oxfmt.config.ts",
        "oxfmt.config.mts",
    ];
    if !Tool::Oxfmt.supports(language)
        || !program.is_file()
        || (needs_config && config_dir(path, root, &configs).is_none())
    {
        return None;
    }
    let mut file = OsString::from("--stdin-filepath=");
    file.push(named_as(path, language));
    Some(Formatter {
        name: Tool::Oxfmt.name(),
        program,
        args: vec![file],
        // 設定は `path` から上に探され、`.prettierignore` は作業ディレクトリから探される。
        dir: dir.to_path_buf(),
        input: Input::Stdin,
        part: PartOption::None,
        plugin: None,
    })
}

/// `dir` の `bin` にある Biome。`needs_config` なら、設定のファイルがあるときだけ使う。
fn biome(
    path: &Path,
    root: &Path,
    dir: &Path,
    bin: &Path,
    language: &str,
    needs_config: bool,
) -> Option<Formatter> {
    let program = bin.join("biome");
    if !Tool::Biome.supports(language) || !program.is_file() {
        return None;
    }
    let dir =
        config_dir(path, root, &["biome.json", "biome.jsonc"]).or((!needs_config).then_some(dir))?;
    let mut file = OsString::from("--stdin-file-path=");
    file.push(named_as(path, language));
    Some(Formatter {
        name: Tool::Biome.name(),
        program,
        args: vec!["format".into(), file],
        dir: dir.to_path_buf(),
        input: Input::Stdin,
        part: PartOption::None,
        plugin: None,
    })
}

/// Prettier が `language` を整形するのに要るプラグイン。
fn prettier_plugin(language: &str) -> Option<&'static str> {
    match language {
        "astro" => Some("prettier-plugin-astro"),
        "svelte" => Some("prettier-plugin-svelte"),
        _ => None,
    }
}

fn prettier(path: &Path, root: &Path, dir: &Path, bin: &Path, language: &str) -> Option<Formatter> {
    let program = bin.join("prettier");
    let plugin = prettier_plugin(language);
    let has_plugin = plugin.is_none_or(|plugin| {
        path.ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
            .any(|dir| dir.join("node_modules").join(plugin).is_dir())
    });
    (Tool::Prettier.supports(language) && has_plugin && program.is_file()).then(|| Formatter {
        name: Tool::Prettier.name(),
        program,
        args: vec!["--stdin-filepath".into(), named_as(path, language).into()],
        // `.prettierignore` は、作業ディレクトリから探される。
        dir: dir.to_path_buf(),
        input: Input::Stdin,
        // ほかの言語では、範囲を無視して何もしないか（CSS・Astro など）、全体を整形する（Vue）。
        part: if matches!(
            language,
            "typescript" | "tsx" | "javascript" | "json" | "graphql"
        ) {
            PartOption::Prettier
        } else {
            PartOption::NotForLanguage
        },
        plugin,
    })
}

#[cfg(test)]
mod tests;

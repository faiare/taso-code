//! プロジェクトのフォーマッタによる整形。
//!
//! 使うのは、プロジェクトに入っているもの（`node_modules` の Prettier・Biome、`vendor` の Pint・
//! PHP CS Fixer）、Cargo のプロジェクトの rustfmt、Go の gofmt と、設定のある Python の Ruff・Black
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

/// 選択範囲だけの整形を、`name` ができないこと。
pub fn part_unsupported(name: &str) -> anyhow::Error {
    anyhow!("{name} は、選択範囲だけの整形に対応していません")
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
    pub fn find(path: &Path, root: &Path, language: &str, search_path: &[PathBuf]) -> Option<Self> {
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
                    name: "rustfmt",
                    program: on_search_path("rustfmt", search_path)?,
                    args,
                    // `rustfmt.toml` と `rust-toolchain.toml` は、作業ディレクトリから探される。
                    dir: dir.to_path_buf(),
                    input: Input::Stdin,
                    part: PartOption::Rustfmt,
                })
            }
            // 設定を持たないので、Go のファイルならいつでも使う。
            "go" => Some(Self {
                name: "gofmt",
                program: on_search_path("gofmt", search_path)?,
                args: Vec::new(),
                dir: path.parent()?.to_path_buf(),
                input: Input::Stdin,
                part: PartOption::None,
            }),
            "python" => python::find(path, &dirs().collect::<Vec<_>>(), search_path),
            "php" => dirs().find_map(php_formatter),
            _ => dirs().find_map(|dir| {
                let bin = dir.join("node_modules/.bin");
                biome(path, root, &bin, language).or_else(|| prettier(path, dir, &bin, language))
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
                    bail!(
                        "{} は、この種類のファイルでは、選択範囲だけの整形に対応していません",
                        self.name
                    );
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
        let (part_args, part_option) = part.unzip();
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .args(part_args.unwrap_or_default())
            .current_dir(&self.dir)
            .env("PATH", std::env::join_paths(search_path)?);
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
                    .join(path.file_name().context("名前がありません")?);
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
        let mut group = ProcessGroup::new()?;
        command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = group
            .spawn(&mut command)
            .map_err(|error| anyhow!("{} を起動できません: {error}", self.name))?;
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
                    bail!("{} が時間内に終わりませんでした", self.name);
                }
                thread::sleep(POLL);
            };
            let output = stdout
                .join()
                .map_err(|_| anyhow!("出力を読めませんでした"))?;
            let errors = stderr
                .join()
                .map_err(|_| anyhow!("出力を読めませんでした"))?;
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
                bail!("{}: {reason}", self.name);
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

fn php_formatter(dir: &Path) -> Option<Formatter> {
    let formatter = |name, program: PathBuf, args: Vec<OsString>| Formatter {
        name,
        program,
        args,
        dir: dir.to_path_buf(),
        input: Input::File,
        part: PartOption::None,
    };
    let pint = dir.join("vendor/bin/pint");
    if pint.is_file() {
        return Some(formatter("Pint", pint, Vec::new()));
    }
    let fixer = dir.join("vendor/bin/php-cs-fixer");
    let config = [".php-cs-fixer.php", ".php-cs-fixer.dist.php"]
        .iter()
        .map(|name| dir.join(name))
        .find(|config| config.is_file())?;
    fixer.is_file().then(|| {
        let mut config_arg = OsString::from("--config=");
        config_arg.push(config);
        formatter(
            "PHP CS Fixer",
            fixer,
            vec!["fix".into(), "--using-cache=no".into(), config_arg],
        )
    })
}

/// モノレポでは設定と `node_modules` の階層が違うことがあるので、設定は `bin` と別に探す。
fn biome(path: &Path, root: &Path, bin: &Path, language: &str) -> Option<Formatter> {
    let supported = matches!(
        language,
        "typescript" | "tsx" | "javascript" | "json" | "css" | "graphql"
    );
    let program = bin.join("biome");
    let dir = path
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| {
            ["biome.json", "biome.jsonc"]
                .iter()
                .any(|name| dir.join(name).is_file())
        })?;
    (supported && program.is_file()).then(|| {
        let mut file = OsString::from("--stdin-file-path=");
        file.push(path);
        Formatter {
            name: "Biome",
            program,
            args: vec!["format".into(), file],
            dir: dir.to_path_buf(),
            input: Input::Stdin,
            part: PartOption::None,
        }
    })
}

fn prettier(path: &Path, dir: &Path, bin: &Path, language: &str) -> Option<Formatter> {
    let supported = matches!(
        language,
        "typescript"
            | "tsx"
            | "javascript"
            | "json"
            | "css"
            | "graphql"
            | "html"
            | "vue"
            | "yaml"
            | "markdown"
    );
    let program = bin.join("prettier");
    (supported && program.is_file()).then(|| Formatter {
        name: "Prettier",
        program,
        args: vec!["--stdin-filepath".into(), path.into()],
        // `.prettierignore` は、作業ディレクトリから探される。
        dir: dir.to_path_buf(),
        input: Input::Stdin,
        // ほかの言語では、範囲を無視して何もしないか（CSS など）、全体を整形する（Vue）。
        part: if matches!(
            language,
            "typescript" | "tsx" | "javascript" | "json" | "graphql"
        ) {
            PartOption::Prettier
        } else {
            PartOption::NotForLanguage
        },
    })
}

#[cfg(test)]
mod tests;

//! プロジェクトのフォーマッタによる整形。
//!
//! 使うのは、プロジェクトに入っているもの（`node_modules` の Prettier・Biome、`vendor` の Pint・
//! PHP CS Fixer）、Cargo のプロジェクトの rustfmt、Go の gofmt と、設定のある Python の Ruff・Black
//! （[`python`]）。プロジェクトの設定に従ったり、プロジェクトの中のプログラムを動かしたりするので、
//! 信頼したプロジェクトでだけ使う。ないときの整形の決まりは [`editorconfig`] が読む。

pub mod editorconfig;
mod python;

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use rustix::process::{Pid, Signal, kill_process_group};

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
                })
            }
            // 設定を持たないので、Go のファイルならいつでも使う。
            "go" => Some(Self {
                name: "gofmt",
                program: on_search_path("gofmt", search_path)?,
                args: Vec::new(),
                dir: path.parent()?.to_path_buf(),
                input: Input::Stdin,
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
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.dir)
            .env("PATH", std::env::join_paths(search_path)?);
        match self.input {
            Input::Stdin => {
                let output = self.output(command, Some(text))?;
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
                )?;
                Ok(fs::read_to_string(&file)?)
            }
        }
    }

    /// `command` に `input` を渡して動かし、標準出力を返す。
    fn output(&self, mut command: Command, input: Option<&str>) -> Result<String> {
        let mut child = command
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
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
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                if started.elapsed() > TIMEOUT {
                    // 孫のプロセスが残ると出力が閉じず、読み終わらない。
                    kill_process_group(Pid::from_child(&child), Signal::KILL)?;
                    child.wait()?;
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
    })
}

#[cfg(test)]
mod tests;

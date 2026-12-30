//! プロジェクトの中から、実行の構成にできるコマンドを見つける。
//!
//! ファイルを読むだけで決め、`npm` や `cargo` などのプログラムは動かさない（制限モードでも使うため）。

pub mod parse;

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, FileType};
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use gpui_kit::SharedString;
use serde_json::Value;

use super::DebugTarget;
use crate::debugger::adapters::LANGUAGES;
use crate::exclusions::ExcludedDirs;
use crate::localization::tr;
use parse::{TomlTable, make_targets, shell_word, toml_tables};

/// 降りる深さ（プロジェクトのルートが 0）と、調べるディレクトリの数の上限。
const MAX_DEPTH: usize = 4;
const MAX_DIRS: usize = 2_000;
/// 1 つのディレクトリで見る名前の数の上限。
const MAX_ENTRIES: usize = 10_000;
/// 見つける数の上限。全体と、1 つのファイル（ディレクトリ）から。
const MAX_CANDIDATES: usize = 300;
const MAX_PER_SOURCE: usize = 100;
/// これより大きいファイルは読まない。
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// 実行の構成にできるコマンド。
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// 構成の名前の案。
    pub name: String,
    /// シェルに渡す 1 行。
    pub command: String,
    /// 作業ディレクトリ。プロジェクトのルートからのパスで、ルートなら空。
    pub directory: String,
    pub source: Source,
}

/// デバッグの構成の案。
#[derive(Clone, Debug, PartialEq)]
pub struct DebugCandidate {
    /// 構成の名前の案。
    pub name: String,
    pub directory: String,
    pub target: DebugTarget,
}

/// プロジェクトから見つけたもの。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detected {
    pub commands: Vec<Candidate>,
    pub debug: Vec<DebugCandidate>,
}

/// コマンドを見つけた所。
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// ファイルかディレクトリの、プロジェクトのルートからのパス。
    Path(String),
    /// ルートの直下のシェルスクリプト。
    ShellScripts,
}

impl Source {
    pub fn label(&self) -> SharedString {
        match self {
            Self::Path(path) => path.clone().into(),
            Self::ShellScripts => tr!("シェルスクリプト", "Shell scripts", "셸 스크립트").into(),
        }
    }
}

impl Candidate {
    /// `file` という名前のファイルから見つけたか。
    pub fn is_in(&self, file: &str) -> bool {
        matches!(&self.source, Source::Path(path) if path.rsplit('/').next() == Some(file))
    }

    /// コマンドと、ルートでなければ作業ディレクトリ。
    pub fn label(&self) -> String {
        with_directory(&self.command, &self.directory)
    }
}

fn with_directory(text: &str, directory: &str) -> String {
    if directory.is_empty() {
        text.to_owned()
    } else {
        format!("{text} ({directory})")
    }
}

/// `text` に打った語をすべて含む候補の番号。`text` で始まるものを先にし、同じなら見つけた順。
pub fn matching(candidates: &[Candidate], text: &str) -> Vec<usize> {
    let text = text.trim_start().to_lowercase();
    let mut found: Vec<(bool, usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(ix, candidate)| {
            let command = candidate.command.to_lowercase();
            text.split_whitespace()
                .all(|word| command.contains(word))
                .then(|| (!command.starts_with(&text), ix))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, ix)| ix).collect()
}

/// `root` の中のコマンド。浅いディレクトリのものから並べる。`excluded` と、`.` で始まるディレクトリ
/// （`.git` など）の中は見ない。ディスクを読むので、バックグラウンドで呼ぶ。
pub fn detect(root: &Path, excluded: &ExcludedDirs) -> Detected {
    let mut found = Vec::new();
    let mut debug = Vec::new();
    let mut pending = VecDeque::from([Pending {
        directory: String::new(),
        depth: 0,
        manager: "npm",
    }]);
    let mut seen = 0;
    while let Some(Pending {
        directory,
        depth,
        manager,
    }) = pending.pop_front()
    {
        seen += 1;
        if seen > MAX_DIRS || found.len() >= MAX_CANDIDATES {
            break;
        }
        let path = root.join(&directory);
        let place = Place {
            entries: list(&path),
            path: &path,
            directory: &directory,
        };
        let before = found.len();
        let manager = place.detect(manager, excluded, &mut found);
        place.suggest(&found[before..], &mut debug);
        if depth == MAX_DEPTH {
            continue;
        }
        for (name, kind) in &place.entries {
            // リンクの先には入らない（輪になっていることがある）。
            if !kind.is_dir() || name.starts_with('.') || !is_plain(name) {
                continue;
            }
            if excluded.is_excluded_dir(&path.join(name)) {
                continue;
            }
            pending.push_back(Pending {
                directory: place.relative(name),
                depth: depth + 1,
                manager,
            });
        }
    }
    found.truncate(MAX_CANDIDATES);
    debug.truncate(MAX_CANDIDATES);
    Detected {
        commands: found,
        debug,
    }
}

/// これから調べるディレクトリ。
struct Pending {
    directory: String,
    depth: usize,
    /// 上のディレクトリで使っている、`package.json` のパッケージマネージャー。
    manager: &'static str,
}

/// ダイアログの 1 行の欄に、そのまま入れられる名前か（保存するとき、前後の空白は除かれる）。
fn is_plain(name: &str) -> bool {
    name.trim() == name && !name.contains(char::is_control)
}

/// `dir` の直下の名前と種類。UTF-8 でない名前は除く。
fn list(dir: &Path) -> BTreeMap<String, FileType> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .take(MAX_ENTRIES)
        .flatten()
        .filter_map(|entry| {
            Some((
                entry.file_name().into_string().ok()?,
                entry.file_type().ok()?,
            ))
        })
        .collect()
}

/// 普通のファイル（リンクなら、その先）の中身。大きすぎるものや、読むと待たされうるもの
/// （名前付きパイプなど）は読まない。
fn read(path: &Path) -> Option<Vec<u8>> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut contents = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_FILE_BYTES)
        .read_to_end(&mut contents)
        .ok()?;
    Some(contents)
}

fn read_text(path: &Path) -> Option<String> {
    Some(String::from_utf8_lossy(&read(path)?).into_owned())
}

fn read_json(path: &Path) -> Option<Value> {
    let contents = read(path)?;
    let contents = contents.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&contents);
    serde_json::from_slice(contents).ok()
}

/// 調べている 1 つのディレクトリ。
pub struct Place<'a> {
    pub path: &'a Path,
    /// プロジェクトのルートからのパス。
    directory: &'a str,
    entries: BTreeMap<String, FileType>,
}

impl Place<'_> {
    pub fn has(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    /// `name` に、ルートでなければここのパスを添えた、構成の名前。
    pub fn named(&self, name: &str) -> String {
        with_directory(name, self.directory)
    }

    fn relative(&self, name: &str) -> String {
        if self.directory.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.directory)
        }
    }

    fn path_source(&self, name: &str) -> Source {
        Source::Path(self.relative(name))
    }

    /// ここでデバッグできるものを `found` に足す。`commands` は、ここで見つけたコマンド。
    fn suggest(&self, commands: &[Candidate], found: &mut Vec<DebugCandidate>) {
        for language in LANGUAGES {
            let suggestions = language.suggest(self, commands).into_iter();
            found.extend(
                suggestions
                    .take(MAX_PER_SOURCE)
                    .map(|suggestion| DebugCandidate {
                        name: suggestion.name,
                        directory: self.directory.to_owned(),
                        target: DebugTarget {
                            language: language.id().to_owned(),
                            values: suggestion.values,
                        },
                    }),
            );
        }
    }

    /// 見つけたものを `found` に足し、ここで使っているパッケージマネージャーを返す。
    /// ここで決まらなければ、上のディレクトリの `inherited` と同じとする。
    fn detect(
        &self,
        inherited: &'static str,
        excluded: &ExcludedDirs,
        found: &mut Vec<Candidate>,
    ) -> &'static str {
        let package = self
            .has("package.json")
            .then(|| read_json(&self.path.join("package.json")))
            .flatten();
        let manager = package
            .as_ref()
            .and_then(declared_manager)
            .or_else(|| self.locked_manager())
            .unwrap_or(inherited);
        if let Some(package) = &package {
            let names = script_names(package).filter(|name| !name.starts_with("//"));
            self.add(
                &self.path_source("package.json"),
                names.map(|name| (name, vec![manager, "run", name])),
                found,
            );
        }
        if self.has("composer.json")
            && let Some(composer) = read_json(&self.path.join("composer.json"))
        {
            let names = script_names(&composer).filter(|name| !is_composer_event(name));
            self.add(
                &self.path_source("composer.json"),
                names.map(|name| (name, vec!["composer", "run", name])),
                found,
            );
        }
        if self.has("artisan") && self.path.join("artisan").is_file() {
            let commands = ARTISAN
                .iter()
                .map(|name| (*name, vec!["php", "artisan", name]));
            self.add(&self.path_source("artisan"), commands, found);
        }
        if self.has("Cargo.toml")
            && let Some(text) = read_text(&self.path.join("Cargo.toml"))
        {
            let commands = self.cargo(&toml_tables(&text));
            let commands = commands
                .iter()
                .map(|(name, words)| (&**name, words.iter().map(|word| &**word).collect()));
            self.add(&self.path_source("Cargo.toml"), commands, found);
        }
        // `make` が読む順。
        if let Some(name) = ["GNUmakefile", "makefile", "Makefile"]
            .into_iter()
            .find(|name| self.has(name))
            && let Some(text) = read_text(&self.path.join(name))
        {
            let targets = make_targets(&text);
            let commands = targets
                .iter()
                .map(|target| (&**target, vec!["make", target]));
            self.add(&self.path_source(name), commands, found);
        }
        if self.directory.is_empty() {
            self.add_shell_scripts("", &self.entries, found);
        }
        for dir in ["scripts", "bin"] {
            let path = self.path.join(dir);
            if self.entries.get(dir).is_some_and(FileType::is_dir)
                && !excluded.is_excluded_dir(&path)
            {
                self.add_shell_scripts(dir, &list(&path), found);
            }
        }
        manager
    }

    /// `source` で見つけた、名前とコマンドの語の並びを足す。
    fn add<'a>(
        &self,
        source: &Source,
        commands: impl Iterator<Item = (&'a str, Vec<&'a str>)>,
        found: &mut Vec<Candidate>,
    ) {
        let candidates = commands.filter_map(|(name, words)| {
            // `-` で始まる名前は、オプションとして読まれてしまう。
            if name.starts_with('-') {
                return None;
            }
            let words: Option<Vec<_>> = words.into_iter().map(shell_word).collect();
            Some(Candidate {
                name: self.named(name),
                command: words?.join(" "),
                directory: self.directory.to_owned(),
                source: source.clone(),
            })
        });
        found.extend(candidates.take(MAX_PER_SOURCE));
    }

    /// 直下の `dir`（空ならここ）の `entries` から、実行できるシェルスクリプトを足す。
    fn add_shell_scripts(
        &self,
        dir: &str,
        entries: &BTreeMap<String, FileType>,
        found: &mut Vec<Candidate>,
    ) {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let scripts: Vec<(&str, String)> = entries
            .iter()
            .filter(|(name, kind)| {
                !kind.is_dir() && is_shell_script(&self.path.join(dir).join(name))
            })
            .map(|(name, _)| (&**name, format!("./{prefix}{name}")))
            .collect();
        let source = if dir.is_empty() {
            Source::ShellScripts
        } else {
            self.path_source(dir)
        };
        self.add(
            &source,
            scripts.iter().map(|(name, path)| (*name, vec![&**path])),
            found,
        );
    }

    fn locked_manager(&self) -> Option<&'static str> {
        [
            ("pnpm-lock.yaml", "pnpm"),
            ("yarn.lock", "yarn"),
            ("bun.lock", "bun"),
            ("bun.lockb", "bun"),
            ("package-lock.json", "npm"),
            ("npm-shrinkwrap.json", "npm"),
        ]
        .into_iter()
        .find_map(|(lock, manager)| self.has(lock).then_some(manager))
    }

    /// `Cargo.toml` の `tables` から決まる、名前とコマンドの語の並び。
    fn cargo(&self, tables: &[TomlTable]) -> Vec<(String, Vec<String>)> {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        let mut commands: Vec<(String, Vec<String>)> = Vec::new();
        let package = tables.iter().find(|table| table.name == "package");
        if let Some(package) = package {
            let is_on = |key| package.get(key) != Some("false");
            let mut bins = Vec::new();
            if is_on("autobins") {
                if let Some(name) = package.get("name")
                    && self.path.join("src/main.rs").is_file()
                {
                    bins.push((name.to_owned(), "src/main.rs".to_owned()));
                }
                bins.extend(self.cargo_targets("src/bin"));
            }
            let bins = with_declared(bins, tables, "bin");
            if bins.len() == 1 || package.get("default-run").is_some() {
                commands.push(("cargo run".into(), words(&["cargo", "run"])));
            }
            if bins.len() > 1 {
                for bin in bins {
                    let command = words(&["cargo", "run", "--bin", &bin]);
                    commands.push((bin, command));
                }
            }
            let examples = if is_on("autoexamples") {
                self.cargo_targets("examples")
            } else {
                Vec::new()
            };
            for example in with_declared(examples, tables, "example") {
                let command = words(&["cargo", "run", "--example", &example]);
                commands.push((example, command));
            }
        }
        if package.is_some() || tables.iter().any(|table| table.name == "workspace") {
            commands.push(("cargo build".into(), words(&["cargo", "build"])));
            commands.push(("cargo test".into(), words(&["cargo", "test"])));
        }
        commands
    }

    /// 決まった場所 `dir` にある、`名前.rs` と `名前/main.rs` の名前とパス。
    fn cargo_targets(&self, dir: &str) -> Vec<(String, String)> {
        let path = self.path.join(dir);
        list(&path)
            .into_iter()
            .filter_map(|(file, kind)| {
                if kind.is_dir() {
                    let main = path.join(&file).join("main.rs");
                    return main
                        .is_file()
                        .then(|| (file.clone(), format!("{dir}/{file}/main.rs")));
                }
                let name = file.strip_suffix(".rs")?;
                Some((name.to_owned(), format!("{dir}/{file}")))
            })
            .collect()
    }
}

/// 決まった場所で見つけた `inferred`（名前とパス）と、`[[kind]]` に書いたものを合わせた名前。
/// 同じファイルに別の名前を付けていれば、書いた名前だけにする。
fn with_declared(inferred: Vec<(String, String)>, tables: &[TomlTable], kind: &str) -> Vec<String> {
    let declared: Vec<_> = tables
        .iter()
        .filter(|table| table.name == kind)
        .filter_map(|table| Some((table.get("name")?, table.get("path"))))
        .collect();
    inferred
        .into_iter()
        .filter(|(name, path)| {
            !declared
                .iter()
                .any(|(other, other_path)| other == name || *other_path == Some(&**path))
        })
        .map(|(name, _)| name)
        .chain(declared.iter().map(|(name, _)| (*name).to_owned()))
        .collect()
}

/// `php artisan` の、よく使うもの。
const ARTISAN: [&str; 7] = [
    "serve",
    "test",
    "migrate",
    "queue:work",
    "schedule:work",
    "route:list",
    "tinker",
];

fn script_names(manifest: &Value) -> impl Iterator<Item = &str> {
    manifest
        .get("scripts")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|scripts| scripts.keys().map(String::as_str))
}

/// `packageManager`（`pnpm@9.1.0` など）に書いたパッケージマネージャー。
fn declared_manager(package: &Value) -> Option<&'static str> {
    let declared = package.get("packageManager")?.as_str()?;
    let name = declared.split('@').next()?;
    ["npm", "pnpm", "yarn", "bun"]
        .into_iter()
        .find(|manager| *manager == name)
}

/// Composer が自分で呼ぶもの（`post-autoload-dump` など）か。
fn is_composer_event(name: &str) -> bool {
    (name.starts_with("pre-") || name.starts_with("post-"))
        && [
            "-cmd",
            "-dump",
            "-install",
            "-update",
            "-uninstall",
            "-exec",
            "-download",
            "-run",
            "-create",
        ]
        .iter()
        .any(|end| name.ends_with(end))
}

/// 実行の許可があり、拡張子か先頭の行（`#!`）でシェルスクリプトと分かるファイルか。
fn is_shell_script(path: &Path) -> bool {
    let is_executable = fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0);
    if !is_executable {
        return false;
    }
    let mut head = Vec::new();
    if let Ok(file) = File::open(path) {
        file.take(128).read_to_end(&mut head).ok();
    }
    let head = String::from_utf8_lossy(&head);
    let Some(interpreter) = head.lines().next().and_then(|line| line.strip_prefix("#!")) else {
        return path.extension().is_some_and(|extension| {
            ["sh", "bash", "zsh"]
                .iter()
                .any(|shell| extension == *shell)
        });
    };
    interpreter
        .split([' ', '\t', '/'])
        .any(|word| matches!(word, "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh"))
}

#[cfg(test)]
mod tests;

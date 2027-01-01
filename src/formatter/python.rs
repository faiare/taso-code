//! Python のフォーマッタ（Ruff・Black）を、プロジェクトの設定から選ぶ。

use std::fs;
use std::path::{Path, PathBuf};

use super::{Formatter, Input, PartOption, Tool, named_as, on_search_path};

/// `path` に使うフォーマッタ。`dirs` は、`path` のあるディレクトリからプロジェクトのルートまで。
///
/// どちらの設定もあるときは、近いディレクトリを優先し、同じディレクトリでは次の順に選ぶ。
///
/// 1. Ruff の整形の設定（`format` の表）があれば Ruff。整形に使うことがはっきりしている。
/// 2. `[tool.black]` があれば Black。Black は整形しかしないが、Ruff の設定は lint だけの
///    こともある（lint は Ruff、整形は Black という組み合わせは多い）。
///
/// 整形に使うと分かる設定がどこにもなければ、Ruff の設定があるだけでも Ruff を使う。
///
/// `chosen` があれば、設定がなくてもそれを使う。
pub(super) fn find(
    path: &Path,
    dirs: &[&Path],
    search_path: &[PathBuf],
    chosen: Option<Tool>,
) -> Option<Formatter> {
    let configs = || dirs.iter().map(|dir| (*dir, Config::read(dir)));
    let nearest =
        |has: fn(&Config) -> bool| configs().find_map(|(dir, config)| has(&config).then_some(dir));
    let has_ruff: fn(&Config) -> bool = |config| config.ruff.is_some();
    // 設定がなければ、プロジェクトのルートで動かす。
    let root = dirs.last().copied();
    let (dir, black) = match chosen {
        Some(Tool::Black) => (nearest(|config| config.black).or(root)?, true),
        Some(Tool::Ruff) => (nearest(has_ruff).or(root)?, false),
        _ => configs()
            .find_map(|(dir, config)| match config {
                Config {
                    ruff: Some(Ruff { formats: true }),
                    ..
                } => Some((dir, false)),
                Config { black: true, .. } => Some((dir, true)),
                Config { .. } => None,
            })
            .or_else(|| nearest(has_ruff).map(|dir| (dir, false)))?,
    };
    let (tool, command) = if black {
        (Tool::Black, "black")
    } else {
        (Tool::Ruff, "ruff")
    };
    // `--quiet` でも誤りは出る。付けないと、警告などが失敗の理由より先に出る。
    let mut args = if black {
        // 除外は、設定の `force-exclude` だけが効く（ファイルを直接渡したときと同じ）。
        vec!["--quiet".into()]
    } else {
        // `--force-exclude` がないと、直接渡したファイルには除外の設定が効かない。
        vec!["format".into(), "--quiet".into(), "--force-exclude".into()]
    };
    args.extend([
        "--stdin-filename".into(),
        named_as(path, "python").into(),
        "-".into(),
    ]);
    Some(Formatter {
        name: tool.name(),
        program: in_virtual_environment(command, dirs)
            .or_else(|| on_search_path(command, search_path))?,
        args,
        // 古い Black（23.7 より前）は、設定を作業ディレクトリから探す。
        dir: dir.to_path_buf(),
        input: Input::Stdin,
        part: if black {
            PartOption::Black
        } else {
            PartOption::Ruff
        },
        plugin: None,
    })
}

/// 仮想環境に入っている `command`。
fn in_virtual_environment(command: &str, dirs: &[&Path]) -> Option<PathBuf> {
    dirs.iter()
        .flat_map(|dir| [".venv", "venv"].map(|name| dir.join(name).join("bin").join(command)))
        .find(|program| program.is_file())
}

/// 1 つのディレクトリにある設定。
struct Config {
    ruff: Option<Ruff>,
    black: bool,
}

struct Ruff {
    /// 整形の設定（`format` の表）があるか。
    formats: bool,
}

impl Config {
    fn read(dir: &Path) -> Self {
        let pyproject = fs::read_to_string(dir.join("pyproject.toml")).unwrap_or_default();
        // Ruff は、同じディレクトリではこの順に、最初に見つかったものだけを読む。
        let ruff = [".ruff.toml", "ruff.toml"]
            .iter()
            .map(|name| dir.join(name))
            .find(|file| file.is_file())
            .map(|file| Ruff {
                formats: defines(&fs::read_to_string(file).unwrap_or_default(), &["format"]),
            })
            .or_else(|| {
                defines(&pyproject, &["tool", "ruff"]).then(|| Ruff {
                    formats: defines(&pyproject, &["tool", "ruff", "format"]),
                })
            });
        Self {
            ruff,
            black: defines(&pyproject, &["tool", "black"]),
        }
    }
}

/// TOML の `text` に、表 `table`（その下の表や項目だけのときも含む）があるか。
///
/// 表の見出しと、`ruff.line-length = 88` のような項目の名前だけを行ごとに読む。
fn defines(text: &str, table: &[&str]) -> bool {
    let mut current = Vec::new();
    text.lines().map(str::trim).any(|line| {
        if let Some(header) = line.strip_prefix('[') {
            let header = header.trim_start_matches('[');
            current = keys(header.split(']').next().unwrap_or(header));
            current.starts_with(table)
        } else if let Some((name, _)) = line.split_once('=') {
            let mut item = current.clone();
            item.extend(keys(name));
            item.starts_with(table)
        } else {
            false
        }
    })
}

/// 点で区切った名前（`tool."ruff"` など）を分ける。
fn keys(name: &str) -> Vec<&str> {
    name.split('.')
        .map(|key| key.trim().trim_matches(['"', '\'']))
        .collect()
}

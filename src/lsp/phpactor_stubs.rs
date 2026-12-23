//! Laravel が実行時に作るもののうち、ソースを読むだけの Phpactor には見つけられないものを、
//! スタブと設定で補う。
//!
//! - ファサードなどの別名（`use DB;`）。`class_alias` で作られるので、同じ名前のクラスを
//!   書いたファイルを索引に入れる。
//! - モデルから呼ぶ Builder のメソッド（`Question::find()`）。Model に注釈を足す。
//!
//! 組み込んでいる版の Phpactor の不具合を直して起動するスクリプト（[`write_launcher`]）も
//! 用意する（こちらは Laravel でなくても使う）。

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

use crate::app_data;

const MODEL_STUB: &str = include_str!("stubs/eloquent_model.php");
const LAUNCHER: &str = include_str!("stubs/phpactor_launcher.php");

/// 別名から、もとのクラスの完全な名前（先頭の `\` は付けない）。
pub(super) type Aliases = BTreeMap<String, String>;

/// `root` を開いた Phpactor に渡すスタブと設定を、`base` の下のプロジェクトごとの
/// ディレクトリに書き、`XDG_CONFIG_HOME` にするディレクトリを返す。
///
/// 診断を調べる子プロセスには `--config-extra` が伝わらないので、設定はファイルで渡す。
/// 利用者の設定（`user_config` の下）は読まれなくなるので、引き継ぐ。
pub fn prepare(
    app: &Path,
    root: &Path,
    base: &Path,
    user_config: Option<&Path>,
) -> io::Result<PathBuf> {
    // Phpactor は、自分の作業ディレクトリ（シンボリックリンクを解決したパス）から数える。
    let root = root.canonicalize()?;
    let dir = base.join(directory_name(&root));
    let index = dir.join("index");
    let model = dir.join("model.php");
    let config_home = dir.join("config");
    let phpactor = config_home.join("phpactor");
    fs::create_dir_all(&index)?;
    fs::create_dir_all(&phpactor)?;

    write_if_changed(&index.join("aliases.php"), &alias_stub(&aliases(app)))?;
    write_if_changed(&model, MODEL_STUB)?;

    let user = |name: &str| {
        user_config.and_then(|dir| fs::read_to_string(dir.join("phpactor").join(name)).ok())
    };
    let config = config(user("phpactor.json").as_deref(), &root, &index, &model);
    write_if_changed(&phpactor.join("phpactor.json"), &config)?;
    let yaml = phpactor.join("phpactor.yml");
    match user("phpactor.yml") {
        Some(text) => write_if_changed(&yaml, &text)?,
        None if yaml.exists() => fs::remove_file(yaml)?,
        None => {}
    }
    Ok(config_home)
}

/// `phar` の代わりに PHP に渡すスクリプトを `phar` の隣に書き、その場所を返す。
pub fn write_launcher(phar: &Path) -> io::Result<PathBuf> {
    let launcher = phar.with_file_name("launcher.php");
    write_if_changed(&launcher, LAUNCHER)?;
    Ok(launcher)
}

/// 利用者の設定を置くディレクトリ。
pub fn user_config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(app_data::home_dir()?.join(".config")))
}

pub(super) fn directory_name(root: &Path) -> String {
    Sha256::digest(root.as_os_str().as_encoded_bytes())
        .iter()
        .take(16)
        .fold(String::new(), |mut name, byte| {
            write!(name, "{byte:02x}").ok();
            name
        })
}

/// 中身が同じなら書かない（書くと、Phpactor が索引に入れ直す）。
pub(super) fn write_if_changed(file: &Path, text: &str) -> io::Result<()> {
    if fs::read_to_string(file).is_ok_and(|current| current == text) {
        return Ok(());
    }
    app_data::write_atomically(file, text)
}

/// 利用者の設定（`user`）に、スタブの場所を足した設定。
fn config(user: Option<&str>, root: &Path, index: &Path, model: &Path) -> String {
    let mut config: Map<String, Value> = user
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default();
    for (key, path) in [
        ("indexer.stub_paths", index.to_path_buf()),
        (
            "worse_reflection.additive_stubs",
            relative_from_root(model, root),
        ),
    ] {
        let paths = config
            .entry(key)
            .or_insert_with(|| Value::Array(Vec::new()));
        if !paths.is_array() {
            *paths = Value::Array(Vec::new());
        }
        if let Value::Array(paths) = paths {
            paths.push(path.to_string_lossy().into());
        }
    }
    Value::Object(config).to_string()
}

/// `root` から見た `path`。Phpactor は `additive_stubs` を、絶対パスでもプロジェクトの
/// 下につなぐ。
fn relative_from_root(path: &Path, root: &Path) -> PathBuf {
    let names = |path: &Path| -> PathBuf {
        path.components()
            .filter(|component| matches!(component, Component::Normal(_)))
            .collect()
    };
    names(root)
        .components()
        .map(|_| Component::ParentDir)
        .collect::<PathBuf>()
        .join(names(path))
}

/// `app` で使える別名。Laravel の `RegisterFacades` と同じく、`config/app.php` のもの
/// （書いていなければ Laravel の既定のもの）に、パッケージのものを重ねる。
pub(super) fn aliases(app: &Path) -> Aliases {
    let configured = fs::read_to_string(app.join("config/app.php")).unwrap_or_default();
    let explicit = class_map(&configured, "'aliases'", "");
    let mut aliases = if explicit.is_none() || configured.contains("defaultAliases") {
        fs::read_to_string(
            app.join("vendor/laravel/framework/src/Illuminate/Support/Facades/Facade.php"),
        )
        .ok()
        .and_then(|source| {
            class_map(
                &source,
                "function defaultAliases",
                "Illuminate\\Support\\Facades",
            )
        })
        .unwrap_or_default()
    } else {
        Aliases::new()
    };
    aliases.extend(explicit.unwrap_or_default());
    aliases.extend(package_aliases(app));
    aliases
}

/// PHP のソースの `marker` の後の最初の配列から、1 行に 1 つずつ書かれた
/// `'別名' => クラス::class` を読む。`marker` がなければ `None`。
fn class_map(source: &str, marker: &str, namespace: &str) -> Option<Aliases> {
    let start = source
        .lines()
        .position(|line| !is_comment(line) && line.contains(marker))?;
    let imports = imports(source.lines().take(start));
    let mut depth = 0;
    let mut aliases = Aliases::new();
    for line in source.lines().skip(start).filter(|line| !is_comment(line)) {
        if let Some((alias, class)) = class_entry(line) {
            aliases.insert(alias.to_owned(), resolve(class, namespace, &imports));
        }
        for bracket in line.chars() {
            match bracket {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
        }
        // 配列を閉じたか、配列を書かずに項目が終わった（`Facade::defaultAliases()->toArray(),`）。
        if depth <= 0 && (line.contains(']') || line.trim_end().ends_with([',', ';'])) {
            break;
        }
    }
    Some(aliases)
}

fn is_comment(line: &str) -> bool {
    ["//", "#", "*", "/*"]
        .iter()
        .any(|mark| line.trim_start().starts_with(mark))
}

/// `'DB' => DB::class,` の、別名とクラスの名前。
fn class_entry(line: &str) -> Option<(&str, &str)> {
    let (alias, class) = line.split_once("=>")?;
    let alias = alias.trim().trim_matches(['\'', '"']);
    let (class, _) = class.trim().split_once("::class")?;
    (is_name(alias) && is_class(class)).then_some((alias, class))
}

/// `use A\B;`・`use A\B as C;` の、短い名前から完全な名前。
fn imports<'a>(lines: impl Iterator<Item = &'a str>) -> BTreeMap<&'a str, &'a str> {
    lines
        .filter_map(|line| {
            let import = line.strip_prefix("use ")?.trim().strip_suffix(';')?;
            let (class, name) = import
                .split_once(" as ")
                .unwrap_or_else(|| (import, import.rsplit('\\').next().unwrap_or(import)));
            Some((name, class))
        })
        .collect()
}

fn resolve(class: &str, namespace: &str, imports: &BTreeMap<&str, &str>) -> String {
    if let Some(class) = class.strip_prefix('\\') {
        return class.to_owned();
    }
    let (first, rest) = class
        .split_once('\\')
        .map_or((class, None), |(first, rest)| (first, Some(rest)));
    let first = match imports.get(first) {
        Some(import) => (*import).to_owned(),
        None if namespace.is_empty() => first.to_owned(),
        None => format!("{namespace}\\{first}"),
    };
    rest.map_or_else(|| first.clone(), |rest| format!("{first}\\{rest}"))
}

#[derive(Default, Deserialize)]
struct Extra {
    #[serde(default)]
    laravel: LaravelExtra,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct LaravelExtra {
    aliases: Value,
    dont_discover: Value,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default)]
    extra: Value,
}

#[derive(Deserialize)]
struct Installed {
    packages: Vec<InstalledPackage>,
}

#[derive(Deserialize)]
struct InstalledPackage {
    name: String,
    /// 空なら `[]` と書くパッケージもあるので、形は後で確かめる。
    #[serde(default)]
    extra: Value,
}

/// `extra.laravel`。形が違えば、何も書いていないものとする。
fn laravel_extra(extra: Value) -> LaravelExtra {
    serde_json::from_value::<Extra>(extra)
        .unwrap_or_default()
        .laravel
}

/// パッケージが足す別名。アプリやパッケージが `dont-discover` に挙げたパッケージは除く。
fn package_aliases(app: &Path) -> Aliases {
    let read = |path: &str| fs::read_to_string(app.join(path)).ok();
    let Some(installed) = read("vendor/composer/installed.json")
        .and_then(|text| serde_json::from_str::<Installed>(&text).ok())
    else {
        return Aliases::new();
    };
    let own = read("composer.json")
        .and_then(|text| serde_json::from_str::<Manifest>(&text).ok())
        .map_or_default(|manifest| laravel_extra(manifest.extra));
    let packages: Vec<(String, LaravelExtra)> = installed
        .packages
        .into_iter()
        .map(|package| (package.name, laravel_extra(package.extra)))
        .collect();
    let ignored: Vec<&str> = packages
        .iter()
        .map(|(_, extra)| extra)
        .chain([&own])
        .filter_map(|extra| extra.dont_discover.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if ignored.contains(&"*") {
        return Aliases::new();
    }
    packages
        .iter()
        .filter(|(name, _)| !ignored.contains(&name.as_str()))
        .filter_map(|(_, extra)| extra.aliases.as_object())
        .flatten()
        .filter_map(|(alias, class)| {
            let class = class.as_str()?.trim_start_matches('\\');
            (is_name(alias) && is_class(class)).then(|| (alias.clone(), class.to_owned()))
        })
        .collect()
}

/// 名前空間のない、PHP のクラスの名前か。
fn is_name(name: &str) -> bool {
    !name.starts_with(|first: char| first.is_ascii_digit())
        && !name.is_empty()
        && name
            .chars()
            .all(|char| char == '_' || char.is_ascii_alphanumeric() || !char.is_ascii())
}

fn is_class(class: &str) -> bool {
    class
        .strip_prefix('\\')
        .unwrap_or(class)
        .split('\\')
        .all(is_name)
}

/// 別名のクラスを書いた PHP のソース。
pub(super) fn alias_stub(aliases: &Aliases) -> String {
    let mut stub = "<?php\n\n// Laravel が実行時に作る別名。言語サーバーに見せるために Taso Code が書いたもの。\n\n"
        .to_owned();
    for (alias, class) in aliases {
        writeln!(stub, "class {alias} extends \\{class} {{}}").ok();
    }
    stub
}

#[cfg(test)]
mod tests;

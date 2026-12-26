//! 入っている版。ロックファイルと `node_modules` を読んで決め、プログラムは動かさない。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use super::ecosystem::Ecosystem;
use super::manifest::{Dependency, Manifest};
use super::registries::is_public_npm;
use super::{json, read_text, yaml};

/// npm のロックファイル。同じディレクトリに複数あれば、前のものを使う。
const NPM_LOCKS: [&str; 5] = [
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
];
const COMPOSER_LOCK: &str = "composer.lock";

/// 尋ねてよい相手を決める設定のファイル。
const CONFIGS: [&str; 5] = [
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    "pnpm-workspace.yaml",
    "bunfig.toml",
];

/// 入っている版が、どこから来たか。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Origin {
    #[default]
    Unknown,
    /// 公開のレジストリ。
    Public,
    /// ディスク・Git・別のレジストリ。名前を外に送らない。
    Private,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub version: Option<String>,
    pub origin: Origin,
}

/// `path` が変わると、入っている版か尋ね方が変わりうるか。
pub fn is_relevant(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name == COMPOSER_LOCK
        || NPM_LOCKS.contains(&name)
        || CONFIGS.contains(&name)
        // 入れ直すと、ディレクトリごと替わる。中のファイルは多すぎるので見ない。
        || name == "node_modules"
}

/// `dir` の `manifest` の依存の、入っている版。
pub fn read(
    ecosystem: Ecosystem,
    dir: &Path,
    manifest: &Manifest,
) -> HashMap<Dependency, Installed> {
    let lock = match ecosystem {
        Ecosystem::Npm => NpmLock::find(dir, manifest),
        Ecosystem::Composer => NpmLock::None,
    };
    let composer = match ecosystem {
        Ecosystem::Npm => HashMap::new(),
        Ecosystem::Composer => composer_lock(dir),
    };
    manifest
        .entries
        .iter()
        .map(|entry| {
            let dependency = &entry.dependency;
            let mut installed = match ecosystem {
                Ecosystem::Npm => with_node_modules(lock.get(dependency), dir, &dependency.name),
                Ecosystem::Composer => composer
                    .get(&dependency.name.to_lowercase())
                    .cloned()
                    .unwrap_or_default(),
            };
            // `dev-main` や Git の版は比べられず、レジストリのものでもない。
            if let Some(version) = &installed.version
                && !ecosystem.is_version(version)
            {
                installed.origin = Origin::Private;
            }
            // `file:../a` や、yarn がワークスペースのものに付ける仮の版は、見せても意味がない。
            installed
                .version
                .take_if(|version| version.contains(':') || version == "0.0.0-use.local");
            (dependency.clone(), installed)
        })
        .collect()
}

/// 実際に入っているものがあれば、`locked` より優先する。
fn with_node_modules(locked: Installed, dir: &Path, name: &str) -> Installed {
    #[derive(Deserialize)]
    struct Package {
        version: Option<String>,
    }
    let Some(package) = dir
        .ancestors()
        .map(|dir| dir.join("node_modules").join(name))
        .find(|package| package.join("package.json").is_file())
    else {
        return locked;
    };
    let version = read_text(&package.join("package.json"))
        .and_then(|text| serde_json::from_str::<Package>(&text).ok())
        .and_then(|package| package.version);
    // ワークスペースのパッケージは、`node_modules` の外へのリンクになる。
    let is_local = package.canonicalize().is_ok_and(|real| {
        !real
            .components()
            .any(|component| component == Component::Normal("node_modules".as_ref()))
    });
    Installed {
        version: version.or(locked.version),
        origin: if is_local {
            Origin::Private
        } else {
            locked.origin
        },
    }
}

enum NpmLock {
    None,
    /// 依存の名前ごと。
    ByName(HashMap<String, Installed>),
    /// yarn は、依存の書き方（`名前@範囲`）ごと。
    Yarn(HashMap<String, Installed>),
}

impl NpmLock {
    /// `dir` か、その上で最も近いロックファイル。
    fn find(dir: &Path, manifest: &Manifest) -> Self {
        for root in dir.ancestors() {
            for name in NPM_LOCKS {
                let Some(text) = read_text(&root.join(name)) else {
                    continue;
                };
                let inside = dir.strip_prefix(root).unwrap_or(Path::new(""));
                return match name {
                    "pnpm-lock.yaml" => Self::ByName(pnpm_lock(&text, inside)),
                    "yarn.lock" => Self::Yarn(yarn_lock(&text)),
                    "bun.lock" => Self::ByName(bun_lock(&text, manifest)),
                    _ => Self::ByName(package_lock(&text, inside, manifest)),
                };
            }
        }
        Self::None
    }

    fn get(&self, dependency: &Dependency) -> Installed {
        let Dependency { name, constraint } = dependency;
        let found = match self {
            Self::None => None,
            Self::ByName(packages) => packages.get(name),
            Self::Yarn(packages) => packages
                .get(&format!("{name}@{constraint}"))
                .or_else(|| packages.get(&format!("{name}@npm:{constraint}"))),
        };
        found.cloned().unwrap_or_default()
    }
}

/// npm の `package-lock.json`。版 1 は `dependencies`、2 からは置き場所ごとの `packages`。
fn package_lock(text: &str, inside: &Path, manifest: &Manifest) -> HashMap<String, Installed> {
    #[derive(Deserialize)]
    struct Lock {
        #[serde(default)]
        packages: HashMap<String, Package>,
        #[serde(default)]
        dependencies: HashMap<String, Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        version: Option<String>,
        resolved: Option<String>,
        #[serde(default)]
        link: bool,
    }
    let Ok(lock) = serde_json::from_str::<Lock>(text) else {
        return HashMap::new();
    };
    // パッケージのディレクトリから上へ、`node_modules` を探すのと同じ順。
    let places: Vec<PathBuf> = inside
        .ancestors()
        .map(|dir| dir.join("node_modules"))
        .collect();
    manifest
        .entries
        .iter()
        .filter_map(|entry| {
            let name = &entry.dependency.name;
            let package = places
                .iter()
                .find_map(|place| lock.packages.get(place.join(name).to_str()?))
                .or_else(|| lock.dependencies.get(name))?;
            let origin = match &package.resolved {
                _ if package.link => Origin::Private,
                Some(url) if is_public_npm(url) => Origin::Public,
                Some(_) => Origin::Private,
                None => Origin::Unknown,
            };
            let installed = Installed {
                version: package.version.clone(),
                origin,
            };
            Some((name.clone(), installed))
        })
        .collect()
}

/// pnpm の、`inside` のパッケージの依存。`importers` のない古い形では、根のものが先頭に並ぶ。
fn pnpm_lock(text: &str, inside: &Path) -> HashMap<String, Installed> {
    let importer = match inside.to_str() {
        Some("") | None => ".",
        Some(inside) => inside,
    };
    let is_section = |name: &str| Ecosystem::Npm.sections().contains(&name);
    let mut packages = HashMap::new();
    yaml::walk(text, |path, value| {
        let path = match path {
            ["packages" | "snapshots", ..] => return false,
            ["importers", name, path @ ..] if *name == importer => path,
            path if importer == "." => path,
            _ => return true,
        };
        if let [section, name] | [section, name, "version"] = path
            && is_section(section)
            && !value.is_empty()
        {
            packages.insert((*name).to_owned(), pnpm_version(value));
        }
        true
    });
    packages
}

/// `1.2.3(react@18.0.0)`・`1.2.3_react@18.0.0`・`link:../a`・`別の名前@1.2.3`・`/別の名前/1.2.3`。
fn pnpm_version(value: &str) -> Installed {
    if value.contains(':') {
        return Installed {
            version: None,
            origin: Origin::Private,
        };
    }
    let value = value.split(['(', '_']).next().unwrap_or(value);
    let version = value.rsplit(['@', '/']).next().unwrap_or(value);
    Installed {
        version: Some(version.to_owned()),
        origin: Origin::Unknown,
    }
}

/// `yarn.lock`。1 の独自の形と、2 からの YAML を、行で読む。
fn yarn_lock(text: &str) -> HashMap<String, Installed> {
    let mut packages = HashMap::new();
    let mut descriptors: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            descriptors = line
                .trim_end_matches(':')
                .split(',')
                .map(|descriptor| descriptor.trim().trim_matches('"'))
                .collect();
            continue;
        }
        // 項目の中の入れ子（`dependencies` など）は見ない。
        let Some(field) = line
            .strip_prefix("  ")
            .filter(|line| !line.starts_with(' '))
        else {
            continue;
        };
        let Some((key, value)) = field.split_once(' ') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        for descriptor in &descriptors {
            let package: &mut Installed = packages.entry((*descriptor).to_owned()).or_default();
            match key.trim_end_matches(':') {
                "version" => package.version = Some(value.to_owned()),
                "resolved" => {
                    package.origin = if is_public_npm(value) {
                        Origin::Public
                    } else {
                        Origin::Private
                    };
                }
                // `a@npm:1.2.3`・`a@workspace:packages/a`。別のレジストリなら `::__archiveUrl=` が付く。
                "resolution" if !value.contains("@npm:") || value.contains("::") => {
                    package.origin = Origin::Private;
                }
                _ => {}
            }
        }
    }
    packages
}

/// `bun.lock`。`packages` の値は `["名前@版", "レジストリ", …]` で、公開のレジストリなら 2 つ目が空。
fn bun_lock(text: &str, manifest: &Manifest) -> HashMap<String, Installed> {
    let Some(root) = json::parse(text) else {
        return HashMap::new();
    };
    let packages: HashMap<&str, &json::Node> = root
        .get("packages")
        .map_or_default(json::Node::entries)
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    let owner = manifest.name.as_deref().unwrap_or_default();
    manifest
        .entries
        .iter()
        .filter_map(|entry| {
            let name = &entry.dependency.name;
            // ワークスペースごとに違う版は、`パッケージ/依存` に書いてある。
            let package = packages
                .get(format!("{owner}/{name}").as_str())
                .or_else(|| packages.get(name.as_str()))?;
            let [resolution, rest @ ..] = package.items() else {
                return None;
            };
            let (_, version) = resolution.as_str()?.rsplit_once('@')?;
            let is_custom = rest
                .first()
                .and_then(json::Node::as_str)
                .is_some_and(|registry| !registry.is_empty() && !is_public_npm(registry));
            let installed = if version.contains(':') {
                Installed {
                    version: None,
                    origin: Origin::Private,
                }
            } else {
                Installed {
                    version: Some(version.to_owned()),
                    origin: if is_custom {
                        Origin::Private
                    } else {
                        Origin::Public
                    },
                }
            };
            Some((name.clone(), installed))
        })
        .collect()
}

/// `composer.lock`。Packagist から入れたものには、その `notification-url` が付く。
fn composer_lock(dir: &Path) -> HashMap<String, Installed> {
    #[derive(Deserialize)]
    struct Lock {
        #[serde(default)]
        packages: Vec<Package>,
        #[serde(default, rename = "packages-dev")]
        dev: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        version: String,
        #[serde(rename = "notification-url")]
        notification: Option<String>,
    }
    let Some(lock) = read_text(&dir.join(COMPOSER_LOCK))
        .and_then(|text| serde_json::from_str::<Lock>(&text).ok())
    else {
        return HashMap::new();
    };
    lock.packages
        .into_iter()
        .chain(lock.dev)
        .map(|package| {
            let is_public = package
                .notification
                .is_some_and(|url| url.starts_with("https://packagist.org/"));
            let installed = Installed {
                version: Some(without_v(&package.version).to_owned()),
                origin: if is_public {
                    Origin::Public
                } else {
                    Origin::Private
                },
            };
            (package.name.to_lowercase(), installed)
        })
        .collect()
}

/// Composer の版の `v` を除く。付け方がパッケージごとに違うので、揃えて見せる。
pub fn without_v(version: &str) -> &str {
    version
        .strip_prefix(['v', 'V'])
        .filter(|rest| rest.starts_with(|ch: char| ch.is_ascii_digit()))
        .unwrap_or(version)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Installed, is_relevant, read};
    use crate::dependencies::ecosystem::Ecosystem;
    use crate::dependencies::manifest::Manifest;

    /// `files` を置いた中の `dir` で、`text` の依存の版を「版 出どころ」で返す。
    fn installed(files: &[(&str, &str)], dir: &str, text: &str) -> Vec<String> {
        let root = tempfile::tempdir().unwrap();
        for (name, contents) in files {
            write(root.path(), name, contents);
        }
        let dir = root.path().join(dir);
        fs::create_dir_all(&dir).unwrap();
        describe(Ecosystem::Npm, &dir, text)
    }

    fn write(root: &Path, name: &str, contents: &str) {
        let file = root.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }

    fn describe(ecosystem: Ecosystem, dir: &Path, text: &str) -> Vec<String> {
        let manifest = Manifest::parse(ecosystem, text);
        let found = read(ecosystem, dir, &manifest);
        manifest
            .entries
            .iter()
            .map(|entry| {
                let Installed { version, origin } = &found[&entry.dependency];
                format!("{} {origin:?}", version.as_deref().unwrap_or("-"))
            })
            .collect()
    }

    const TWO: &str = r#"{"name": "app", "dependencies": {"a": "^1.0.0", "@s/b": "~2.0"}}"#;

    #[test]
    fn package_lock_is_read_from_the_nearest_place() {
        let lock = r#"{"lockfileVersion": 3, "packages": {
            "": {"name": "root"},
            "node_modules/a": {"version": "1.0.1", "resolved": "https://registry.npmjs.org/a/-/a-1.0.1.tgz"},
            "packages/app/node_modules/a": {"version": "1.0.2", "resolved": "https://npm.example.com/a.tgz"},
            "node_modules/@s/b": {"resolved": "packages/b", "link": true}}}"#;
        let files = [("package-lock.json", lock)];
        assert_eq!(installed(&files, "", TWO), ["1.0.1 Public", "- Private"]);
        assert_eq!(
            installed(&files, "packages/app", TWO),
            ["1.0.2 Private", "- Private"]
        );
        let old =
            r#"{"dependencies": {"a": {"version": "1.0.3"}, "@s/b": {"version": "file:../b"}}}"#;
        assert_eq!(
            installed(&[("package-lock.json", old)], "", TWO),
            ["1.0.3 Unknown", "- Private"]
        );
    }

    #[test]
    fn pnpm_locks_of_each_shape_are_read() {
        let v9 = "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      a:\n        specifier: ^1.0.0\n        version: 1.0.1(react@18.0.0)\n      '@s/b':\n        specifier: ~2.0\n        version: link:packages/b\n\n  packages/app:\n    dependencies:\n      a:\n        specifier: ^1.0.0\n        version: real@1.0.2\n\npackages:\n\n  a@1.0.9:\n    version: 9.9.9\n";
        let files = [("pnpm-lock.yaml", v9)];
        assert_eq!(installed(&files, "", TWO), ["1.0.1 Unknown", "- Private"]);
        assert_eq!(
            installed(&files, "packages/app", TWO),
            ["1.0.2 Unknown", "- Unknown"]
        );
        let v5 = "lockfileVersion: 5.4\nspecifiers:\n  a: ^1.0.0\ndependencies:\n  a: 1.0.3_react@18.0.0\n  '@s/b': 2.0.1\n";
        assert_eq!(
            installed(&[("pnpm-lock.yaml", v5)], "", TWO),
            ["1.0.3 Unknown", "2.0.1 Unknown"]
        );
    }

    #[test]
    fn yarn_locks_are_looked_up_by_what_is_written() {
        let classic = "# yarn lockfile v1\n\n\na@^0.9.0:\n  version \"0.9.9\"\n\n\"@s/b@~2.0\", \"@s/b@^2.0\":\n  version \"2.0.4\"\n  resolved \"https://npm.example.com/b.tgz#abc\"\n\na@>=1, a@^1.0.0:\n  version \"1.0.1\"\n  resolved \"https://registry.yarnpkg.com/a/-/a-1.0.1.tgz#abc\"\n  dependencies:\n    version \"3\"\n";
        assert_eq!(
            installed(&[("yarn.lock", classic)], "", TWO),
            ["1.0.1 Public", "2.0.4 Private"]
        );
        let berry = "__metadata:\n  version: 8\n\n\"a@npm:^1.0.0, a@npm:^1.0.1\":\n  version: 1.0.2\n  resolution: \"a@npm:1.0.2\"\n\n\"@s/b@npm:~2.0, @s/b@workspace:b\":\n  version: 0.0.0-use.local\n  resolution: \"@s/b@workspace:b\"\n";
        assert_eq!(
            installed(&[("yarn.lock", berry)], "", TWO),
            ["1.0.2 Unknown", "- Private"]
        );
    }

    #[test]
    fn bun_locks_are_read() {
        let lock = r#"{"lockfileVersion": 1, "packages": {
            "a": ["a@1.0.1", "", {}, "sha512-x"],
            "app/a": ["a@1.0.2", "", {}, "sha512-x"],
            "@s/b": ["@s/b@workspace:packages/b"],
        }}"#;
        assert_eq!(
            installed(&[("bun.lock", lock)], "", TWO),
            ["1.0.2 Public", "- Private"]
        );
    }

    #[test]
    fn what_is_in_node_modules_wins_and_links_to_the_outside_are_private() {
        let root = tempfile::tempdir().unwrap();
        let lock = r#"{"packages": {"node_modules/a": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/a"}}}"#;
        write(root.path(), "package-lock.json", lock);
        write(
            root.path(),
            "node_modules/.pnpm/a@1.0.5/node_modules/a/package.json",
            r#"{"version": "1.0.5"}"#,
        );
        write(
            root.path(),
            "packages/b/package.json",
            r#"{"version": "2.0.0"}"#,
        );
        fs::create_dir_all(root.path().join("node_modules/@s")).unwrap();
        let link = |to: &str, from: &str| {
            std::os::unix::fs::symlink(to, root.path().join("node_modules").join(from)).unwrap();
        };
        link(".pnpm/a@1.0.5/node_modules/a", "a");
        link("../../packages/b", "@s/b");
        assert_eq!(
            describe(Ecosystem::Npm, root.path(), TWO),
            ["1.0.5 Public", "2.0.0 Private"]
        );
    }

    #[test]
    fn composer_packages_are_public_only_when_they_came_from_packagist() {
        let root = tempfile::tempdir().unwrap();
        let lock = r#"{"packages": [
            {"name": "a/b", "version": "v1.2.3", "notification-url": "https://packagist.org/downloads/"},
            {"name": "a/c", "version": "1.0.0"}],
            "packages-dev": [{"name": "a/d", "version": "dev-main", "notification-url": "https://packagist.org/downloads/"}]}"#;
        write(root.path(), "composer.lock", lock);
        let text =
            r#"{"require": {"A/b": "^1.0", "a/c": "*"}, "require-dev": {"a/d": "*", "a/e": "*"}}"#;
        assert_eq!(
            describe(Ecosystem::Composer, root.path(), text),
            [
                "1.2.3 Public",
                "1.0.0 Private",
                "dev-main Private",
                "- Unknown"
            ]
        );
    }

    #[test]
    fn nothing_is_known_without_locks_or_with_broken_ones() {
        assert_eq!(installed(&[], "", TWO), ["- Unknown", "- Unknown"]);
        for name in super::NPM_LOCKS {
            assert_eq!(
                installed(&[(name, "\u{0}{[broken: \"")], "", TWO),
                ["- Unknown", "- Unknown"],
                "{name}"
            );
        }
        assert!(is_relevant(Path::new("/p/yarn.lock")));
        assert!(!is_relevant(Path::new("/p/src/main.ts")));
    }
}

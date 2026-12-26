//! どのパッケージを、公開のレジストリに尋ねてよいか。
//!
//! 社内のレジストリのパッケージの名前を外に送らないよう、別のレジストリを使う設定があれば、それに
//! 関わるものは尋ねない。迷うときも尋ねない（版が出ないだけで済む）。設定のファイルにはトークンが
//! 書いてあることがあるので、レジストリの場所の行のほかは、読んでもすぐに捨てる。

use std::collections::HashSet;
use std::path::Path;

use super::ecosystem::Ecosystem;
use super::json;
use super::read_text;
use super::yaml;

/// `https://registry.npmjs.org` と、その別名。
const PUBLIC_NPM_HOSTS: [&str; 2] = ["registry.npmjs.org", "registry.yarnpkg.com"];

/// `url` が、公開の npm のレジストリのものか。
pub fn is_public_npm(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    PUBLIC_NPM_HOSTS.contains(&host)
}

/// 別のレジストリを使う設定。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PrivateRegistries {
    /// 既定のレジストリが、公開のものではない。
    default: bool,
    /// 別のレジストリを使うスコープ（`@` は除く）。
    scopes: HashSet<String>,
    /// Composer に、Packagist のほかの置き場所がある。どのパッケージがそこから来るかは、
    /// ロックファイルでしか分からない。
    repositories: bool,
}

impl PrivateRegistries {
    /// `dir` のパッケージに効く設定を読む。上のディレクトリと、`home` のものも効く。
    pub fn read(ecosystem: Ecosystem, dir: &Path, home: Option<&Path>) -> Self {
        let mut this = Self::default();
        match ecosystem {
            Ecosystem::Npm => {
                let dirs = dir
                    .ancestors()
                    .chain(home.filter(|home| !dir.starts_with(home)));
                for dir in dirs {
                    this.read_npm(dir);
                }
                for name in ["npm_config_registry", "NPM_CONFIG_REGISTRY"] {
                    if let Ok(url) = std::env::var(name) {
                        this.add_default(&url);
                    }
                }
            }
            Ecosystem::Composer => {
                let configs = [".composer/config.json", ".config/composer/config.json"];
                let files = std::iter::once(dir.join("composer.json")).chain(
                    home.into_iter()
                        .flat_map(|home| configs.map(|it| home.join(it))),
                );
                for file in files {
                    if let Some(text) = read_text(&file) {
                        this.add_composer(&text);
                    }
                }
            }
        }
        this
    }

    /// 編集中の、パッケージの記述にある設定も足す。
    pub fn add_manifest(&mut self, ecosystem: Ecosystem, text: &str) {
        if ecosystem == Ecosystem::Composer {
            self.add_composer(text);
        }
    }

    fn read_npm(&mut self, dir: &Path) {
        type Add = fn(&mut PrivateRegistries, &str);
        let files: [(&str, Add); 5] = [
            (".npmrc", Self::add_npmrc),
            (".yarnrc", Self::add_yarnrc),
            (".yarnrc.yml", Self::add_yarn_berry),
            ("pnpm-workspace.yaml", Self::add_pnpm),
            ("bunfig.toml", Self::add_bunfig),
        ];
        for (name, add) in files {
            if let Some(text) = read_text(&dir.join(name)) {
                add(self, &text);
            }
        }
    }

    /// `name` を公開のレジストリに尋ねてよいか。`locked` は、公開のレジストリから入れたと
    /// ロックファイルに書いてあること。
    pub fn allows(&self, ecosystem: Ecosystem, name: &str, locked: bool) -> bool {
        match ecosystem {
            Ecosystem::Npm => {
                let scope = name
                    .strip_prefix('@')
                    .and_then(|name| name.split_once('/'))
                    .map(|(scope, _)| scope);
                !self.default && scope.is_none_or(|scope| !self.scopes.contains(scope))
            }
            Ecosystem::Composer => !self.default && (locked || !self.repositories),
        }
    }

    fn add_default(&mut self, url: &str) {
        self.default |= !is_public_npm(url);
    }

    fn add_scope(&mut self, scope: &str, url: &str) {
        if !is_public_npm(url) {
            self.scopes.insert(scope.trim_start_matches('@').to_owned());
        }
    }

    /// `registry=URL` と `@scope:registry=URL`。
    fn add_npmrc(&mut self, text: &str) {
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches(['"', '\'']);
            match key.trim().split_once(':') {
                None if key.trim() == "registry" => self.add_default(value),
                Some((scope, "registry")) if scope.starts_with('@') => self.add_scope(scope, value),
                _ => {}
            }
        }
    }

    /// yarn 1 の `registry "URL"` と `"@scope:registry" "URL"`。
    fn add_yarnrc(&mut self, text: &str) {
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once(char::is_whitespace) else {
                continue;
            };
            let value = value.trim().trim_matches('"');
            let key = key.trim_matches('"');
            if key == "registry" {
                self.add_default(value);
            } else if let Some(scope) = key.strip_suffix(":registry") {
                self.add_scope(scope, value);
            }
        }
    }

    fn add_yarn_berry(&mut self, text: &str) {
        yaml::walk(text, |path, value| {
            match path {
                ["npmRegistryServer"] => self.add_default(value),
                ["npmScopes", scope, "npmRegistryServer"] => self.add_scope(scope, value),
                _ => {}
            }
            true
        });
    }

    fn add_pnpm(&mut self, text: &str) {
        yaml::walk(text, |path, value| {
            match path {
                ["registry"] | ["registries", "default"] => self.add_default(value),
                ["registries", scope] => self.add_scope(scope, value),
                _ => {}
            }
            true
        });
    }

    /// `[install]` の `registry` と、`[install.scopes]` の項目。値は文字列か、`url` のあるテーブル。
    fn add_bunfig(&mut self, text: &str) {
        let mut section = "";
        for line in text.lines().map(str::trim) {
            if let Some(name) = line.strip_prefix('[') {
                section = name.trim_end_matches(']').trim();
                if let Some(scope) = section.strip_prefix("install.scopes.") {
                    // 場所を確かめずに、別のレジストリとみなす。
                    self.add_scope(scope.trim_matches('"'), "");
                } else if section == "install.registry" {
                    self.default = true;
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().trim_matches('"');
            let url = value
                .split('"')
                .find(|part| part.contains("://"))
                .unwrap_or_default();
            match section {
                "install" if key == "registry" => self.add_default(url),
                "install.scopes" => self.add_scope(key, url),
                _ => {}
            }
        }
    }

    /// `repositories`。`{"packagist.org": false}` は、Packagist を使わない印。
    fn add_composer(&mut self, text: &str) {
        let Some(root) = json::parse(text) else {
            return;
        };
        let Some(repositories) = root.get("repositories") else {
            return;
        };
        let is_packagist = |name: &str| matches!(name, "packagist" | "packagist.org");
        let entries = repositories.entries().iter().chain(
            repositories
                .items()
                .iter()
                .flat_map(|item| item.entries().iter().filter(|(name, _)| is_packagist(name))),
        );
        self.default |= entries
            .into_iter()
            .any(|(name, value)| is_packagist(name) && value.entries().is_empty());
        self.repositories |= !repositories.entries().is_empty() || !repositories.items().is_empty();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{PrivateRegistries, is_public_npm};
    use crate::dependencies::ecosystem::Ecosystem::{Composer, Npm};

    fn allows(files: &[(&str, &str)], name: &str) -> bool {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("packages/a");
        fs::create_dir_all(&dir).unwrap();
        for (file, text) in files {
            let file = match file.strip_prefix("~/") {
                Some(file) => home.path().join(file),
                None => root.path().join(file),
            };
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        PrivateRegistries::read(Npm, &dir, Some(home.path())).allows(Npm, name, false)
    }

    #[test]
    fn only_the_public_registry_is_public() {
        assert!(is_public_npm("https://registry.npmjs.org/a/-/a-1.0.0.tgz"));
        assert!(is_public_npm("https://registry.yarnpkg.com"));
        for url in [
            "https://registry.npmjs.org.example.com/",
            "https://npm.example.com/registry.npmjs.org/",
            "https://user@registry.npmjs.org:81/",
            "${REGISTRY}",
            "",
        ] {
            assert!(!is_public_npm(url), "{url}");
        }
    }

    #[test]
    fn a_scope_of_another_registry_is_not_asked() {
        for (file, text) in [
            (
                ".npmrc",
                "//npm.example.com/:_authToken=x\n@corp:registry = https://npm.example.com/",
            ),
            ("~/.npmrc", "@corp:registry=https://npm.example.com/"),
            ("packages/a/.npmrc", "@corp:registry=${CORP}"),
            (".yarnrc", "\"@corp:registry\" \"https://npm.example.com\""),
            (
                ".yarnrc.yml",
                "npmScopes:\n  corp:\n    npmRegistryServer: \"https://npm.example.com\"",
            ),
            (
                "pnpm-workspace.yaml",
                "registries:\n  '@corp': https://npm.example.com/",
            ),
            (
                "bunfig.toml",
                "[install.scopes]\n\"@corp\" = { token = \"x\", url = \"https://npm.example.com\" }",
            ),
            (
                "bunfig.toml",
                "[install.scopes.corp]\nurl = \"https://npm.example.com\"",
            ),
        ] {
            assert!(!allows(&[(file, text)], "@corp/a"), "{file}: {text}");
            assert!(allows(&[(file, text)], "@types/node"), "{file}: {text}");
            assert!(allows(&[(file, text)], "react"), "{file}: {text}");
        }
    }

    #[test]
    fn nothing_is_asked_when_the_default_registry_is_another_one() {
        for (file, text) in [
            (".npmrc", "registry=https://npm.example.com/"),
            ("~/.npmrc", "registry=https://npm.example.com/"),
            (".yarnrc", "registry \"https://npm.example.com\""),
            (".yarnrc.yml", "npmRegistryServer: https://npm.example.com"),
            (
                "pnpm-workspace.yaml",
                "registries:\n  default: https://npm.example.com/",
            ),
            (
                "bunfig.toml",
                "[install]\nregistry = \"https://npm.example.com\"",
            ),
        ] {
            assert!(!allows(&[(file, text)], "react"), "{file}");
        }
        assert!(allows(
            &[(".npmrc", "registry=https://registry.npmjs.org/")],
            "react"
        ));
    }

    #[test]
    fn packages_of_other_composer_repositories_are_asked_only_when_locked_from_packagist() {
        let read = |text: &str| {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("composer.json"), text).unwrap();
            let registries = PrivateRegistries::read(Composer, dir.path(), None);
            [false, true].map(|locked| registries.allows(Composer, "a/b", locked))
        };
        assert_eq!(read("{}"), [true, true]);
        assert_eq!(read(r#"{"repositories": []}"#), [true, true]);
        let vcs = r#"{"type": "vcs", "url": "https://example.com"}"#;
        assert_eq!(
            read(&format!(r#"{{"repositories": [{vcs}]}}"#)),
            [false, true]
        );
        assert_eq!(
            read(&format!(r#"{{"repositories": {{"x": {vcs}}}}}"#)),
            [false, true]
        );
        for off in [r#"[{"packagist.org": false}]"#, r#"{"packagist": false}"#] {
            assert_eq!(
                read(&format!(r#"{{"repositories": {off}}}"#)),
                [false, false]
            );
        }
    }
}

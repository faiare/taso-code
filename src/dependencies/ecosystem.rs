//! パッケージの仕組み（npm・Composer）と、それぞれの版の比べ方。

use std::cmp::Ordering;
use std::path::Path;

use super::{composer, semver};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ecosystem {
    /// npm・pnpm・yarn・bun。
    Npm,
    Composer,
}

/// 依存に書いてある、使ってよい版の範囲。
pub enum VersionRange {
    Npm(semver::Range),
    Composer(composer::Constraint),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Parsed {
    Npm(semver::Version),
    Composer(composer::Version),
}

impl Ecosystem {
    /// `path` が依存を書くファイルなら、その仕組み。
    pub fn of_manifest(path: &Path) -> Option<Self> {
        match path.file_name()?.to_str()? {
            "package.json" => Some(Self::Npm),
            "composer.json" => Some(Self::Composer),
            _ => None,
        }
    }

    /// 依存を書く項目。
    pub fn sections(self) -> &'static [&'static str] {
        match self {
            Self::Npm => &[
                "dependencies",
                "devDependencies",
                "optionalDependencies",
                "peerDependencies",
            ],
            Self::Composer => &["require", "require-dev"],
        }
    }

    /// 診断の出どころとして見せる名前。
    pub fn registry_name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Composer => "Packagist",
        }
    }

    fn parse(self, version: &str) -> Option<Parsed> {
        match self {
            Self::Npm => semver::Version::parse(version).map(Parsed::Npm),
            Self::Composer => composer::Version::parse(version).map(Parsed::Composer),
        }
    }

    pub fn is_version(self, text: &str) -> bool {
        self.parse(text).is_some()
    }

    pub fn is_stable(self, version: &str) -> bool {
        match self.parse(version) {
            Some(Parsed::Npm(version)) => version.is_stable(),
            Some(Parsed::Composer(version)) => version.is_stable(),
            None => false,
        }
    }

    pub fn compare(self, a: &str, b: &str) -> Option<Ordering> {
        Some(self.parse(a)?.cmp(&self.parse(b)?))
    }

    /// `versions` を新しい順に並べる。版として読めないものは除く。
    pub fn newest_first(self, versions: Vec<String>) -> Vec<String> {
        let mut parsed: Vec<_> = versions
            .into_iter()
            .filter_map(|version| Some((self.parse(&version)?, version)))
            .collect();
        parsed.sort_by(|a, b| b.0.cmp(&a.0));
        parsed.into_iter().map(|(_, version)| version).collect()
    }

    pub fn range(self, text: &str) -> Option<VersionRange> {
        match self {
            Self::Npm => semver::Range::parse(text).map(VersionRange::Npm),
            Self::Composer => composer::Constraint::parse(text).map(VersionRange::Composer),
        }
    }

    /// レジストリに尋ねてよい形の名前か。URL とディスクのパスに使うので、ほかの文字を通さない。
    pub fn is_name(self, name: &str) -> bool {
        let is_part = |part: &str| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte))
        };
        if name.len() > 214 {
            return false;
        }
        match (self, name.split_once('/')) {
            (Self::Npm, None) => is_part(name),
            (Self::Npm, Some((scope, name))) => {
                scope.strip_prefix('@').is_some_and(is_part) && is_part(name)
            }
            // `php` や `ext-json` は、パッケージではない。
            (Self::Composer, None) => false,
            (Self::Composer, Some((vendor, name))) => is_part(vendor) && is_part(name),
        }
    }
}

impl VersionRange {
    pub fn contains(&self, version: &str) -> bool {
        match self {
            Self::Npm(range) => {
                semver::Version::parse(version).is_some_and(|version| range.contains(&version))
            }
            Self::Composer(range) => {
                composer::Version::parse(version).is_some_and(|version| range.contains(&version))
            }
        }
    }

    /// 脆弱性のある範囲として、`version` を含むか。先行版も、ほかの版と同じように比べる。
    pub fn affects(&self, version: &str) -> bool {
        match self {
            Self::Npm(range) => semver::Version::parse(version)
                .is_some_and(|version| range.contains_with_prereleases(&version)),
            Self::Composer(_) => self.contains(version),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Ecosystem::{Composer, Npm};

    #[test]
    fn only_plain_package_names_are_accepted() {
        for name in ["lodash", "@types/node", "lodash.merge", "JSONStream"] {
            assert!(Npm.is_name(name), "{name}");
        }
        for name in [
            "", "..", "../a", "a/b", "@a", "@a/", "@a/../b", "a\"b", "a b", "a/b/c", "日本",
        ] {
            assert!(!Npm.is_name(name), "{name}");
        }
        assert!(Composer.is_name("laravel/framework"));
        for name in ["php", "ext-json", "a/../b", "a/b/c", "a/b?c"] {
            assert!(!Composer.is_name(name), "{name}");
        }
    }
}

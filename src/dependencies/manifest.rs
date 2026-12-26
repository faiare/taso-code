//! `package.json` と `composer.json` に書いてある依存。

use std::ops::Range;

use super::ecosystem::Ecosystem;
use super::json;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Dependency {
    pub name: String,
    pub constraint: String,
}

/// 依存と、`constraint` の書いてある範囲（引用符の内側のバイト）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub dependency: Dependency,
    pub value: Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    /// パッケージ自身の名前。
    pub name: Option<String>,
    pub entries: Vec<Entry>,
}

impl Manifest {
    /// 書きかけでも、読めるところを読む。
    pub fn parse(ecosystem: Ecosystem, text: &str) -> Self {
        let Some(root) = json::parse(text) else {
            return Self::default();
        };
        let entries = ecosystem
            .sections()
            .iter()
            .filter_map(|section| root.get(section))
            .flat_map(json::Node::entries)
            .filter(|(name, _)| ecosystem.is_name(name))
            .filter_map(|(name, value)| {
                Some(Entry {
                    dependency: Dependency {
                        name: name.clone(),
                        constraint: value.as_str()?.trim().to_owned(),
                    },
                    value: value.span.clone(),
                })
            })
            .collect();
        Self {
            name: root
                .get("name")
                .and_then(json::Node::as_str)
                .map(str::to_owned),
            entries,
        }
    }

    /// `offset` が版の文字列の中にある依存。
    pub fn entry_at(&self, offset: usize) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|entry| (entry.value.start..=entry.value.end).contains(&offset))
    }
}

impl Dependency {
    /// レジストリで探す名前と、版の範囲。ディスクや Git から入れるものは `None`。
    pub fn published(&self, ecosystem: Ecosystem) -> Option<(&str, &str)> {
        if ecosystem == Ecosystem::Composer {
            return Some((&self.name, &self.constraint));
        }
        // `npm:別の名前@範囲`。yarn は、名前を省いて `npm:範囲` とも書く。
        if let Some(target) = self.constraint.strip_prefix("npm:") {
            let split = target.rfind('@').filter(|at| *at > 0);
            let (name, range) = match split {
                Some(at) => (&target[..at], &target[at + 1..]),
                None if ecosystem.range(target).is_some() => (self.name.as_str(), target),
                None => (target, "*"),
            };
            return ecosystem.is_name(name).then_some((name, range));
        }
        // `file:`・`workspace:`・`catalog:`・URL・`利用者/リポジトリ`・`./パス`。
        (!self.constraint.contains([':', '/'])).then_some((&self.name, &self.constraint))
    }
}

#[cfg(test)]
mod tests {
    use super::{Dependency, Manifest};
    use crate::dependencies::ecosystem::Ecosystem;

    #[test]
    fn dependencies_are_found_where_they_are_written() {
        let text = r#"{
  "name": "app", "version": "1.0.0",
  "dependencies": {"react": "^18.0.0", "bad name": "1"},
  "scripts": {"test": "1.0.0"},
  "devDependencies": {"@types/node": " ~20 ", "x": 1}
}"#;
        let manifest = Manifest::parse(Ecosystem::Npm, text);
        assert_eq!(manifest.name.as_deref(), Some("app"));
        let found: Vec<_> = manifest
            .entries
            .iter()
            .map(|entry| (entry.dependency.name.as_str(), &text[entry.value.clone()]))
            .collect();
        assert_eq!(found, [("react", "^18.0.0"), ("@types/node", " ~20 ")]);
        assert_eq!(manifest.entries[1].dependency.constraint, "~20");
        let start = manifest.entries[0].value.start;
        assert!(manifest.entry_at(start).is_some());
        assert!(manifest.entry_at(start - 1).is_none());
    }

    #[test]
    fn platform_requirements_of_composer_are_not_packages() {
        let text = r#"{"require": {"php": "^8.2", "ext-json": "*", "laravel/framework": "^12.0"}}"#;
        let manifest = Manifest::parse(Ecosystem::Composer, text);
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.entries[0].dependency.name, "laravel/framework");
    }

    #[test]
    fn only_dependencies_from_a_registry_are_looked_up() {
        let published = |constraint: &str| {
            let dependency = Dependency {
                name: "a".into(),
                constraint: constraint.into(),
            };
            dependency
                .published(Ecosystem::Npm)
                .map(|(name, range)| format!("{name} {range}"))
        };
        assert_eq!(published("^1.0").as_deref(), Some("a ^1.0"));
        assert_eq!(published("latest").as_deref(), Some("a latest"));
        assert_eq!(published("npm:b@^2").as_deref(), Some("b ^2"));
        assert_eq!(published("npm:@s/b@^2").as_deref(), Some("@s/b ^2"));
        assert_eq!(published("npm:@s/b").as_deref(), Some("@s/b *"));
        assert_eq!(published("npm:^2").as_deref(), Some("a ^2"));
        for local in [
            "file:../a",
            "link:../a",
            "workspace:*",
            "workspace:^1.0.0",
            "catalog:",
            "git+ssh://git@example.com/a.git",
            "github:a/b",
            "a/b",
            "../a",
            "https://example.com/a.tgz",
            "npm:../b@1",
        ] {
            assert_eq!(published(local), None, "{local}");
        }
    }
}

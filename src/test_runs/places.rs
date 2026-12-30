//! テストを動かす場所（手元かコンテナか）。利用者が選び、プロジェクトごとに覚える。
//!
//! 推測では決めない。選ぶまでは手元で動かし、コンテナの候補があれば、初めに 1 度だけ知らせる。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::containers::Container;
use super::frameworks;
use crate::exclusions::ExcludedDirs;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとのテストを動かす場所。
pub type TestPlaceStore = ProjectStateStore<TestPlaces>;

/// 動かす場所。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Local,
    /// [`Container::id`] と、画面での名前。
    Container {
        id: String,
        name: String,
    },
}

impl Place {
    pub fn of(container: &Container) -> Self {
        Self::Container {
            id: container.id.clone(),
            name: container.name.clone(),
        }
    }

    pub fn is(&self, container: &Container) -> bool {
        matches!(self, Self::Container { id, .. } if *id == container.id)
    }
}

/// プロジェクトのルートからのディレクトリごとの、選んだ場所。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TestPlaces(BTreeMap<String, Place>);

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for TestPlaces {
    const FILE_NAME: &'static str = "test-places";
    const WHAT: &'static str = "テストを動かす場所";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

impl TestPlaces {
    pub fn get(&self, directory: &str) -> Option<&Place> {
        self.0.get(directory)
    }

    pub fn set(&mut self, directory: String, place: Place) {
        self.0.insert(directory, place);
    }

    /// 選んだコンテナの名前。重なりは除く。
    pub fn container_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for place in self.0.values() {
            if let Place::Container { name, .. } = place
                && !names.contains(&&**name)
            {
                names.push(name);
            }
        }
        names
    }
}

/// 覚えるときの、`directory` の名前。UTF-8 でなければ `None`。
pub fn key(root: &Path, directory: &Path) -> Option<String> {
    let inner = directory.strip_prefix(root).ok()?;
    inner.to_str().map(str::to_owned)
}

/// 場所を選べるディレクトリと、そのコンテナの候補。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub directory: String,
    pub containers: Vec<Container>,
}

/// `root` の中の、コンテナでも動かせるディレクトリ。ファイルを読むだけだが、バックグラウンドで呼ぶ。
pub fn choices(root: &Path, excluded: &ExcludedDirs) -> Vec<Choice> {
    let found = frameworks::projects(root, excluded).into_iter();
    found
        .filter_map(|(framework, directory)| {
            let containers = framework.containers(root, &directory)?;
            Some(Choice {
                directory: key(root, &directory)?,
                containers,
            })
        })
        .filter(|choice| !choice.containers.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Place, ProjectState as _, TestPlaces};

    #[test]
    fn choices_are_saved_for_each_directory() {
        let container = |name: &str| Place::Container {
            id: format!("::{name}"),
            name: name.to_owned(),
        };
        let mut places = TestPlaces::default();
        places.set("a\tb".into(), container("app"));
        places.set("c".into(), container("app"));
        places.set(String::new(), Place::Local);
        let line = places.serialize();
        assert!(!line.contains(['\t', '\n']));
        assert_eq!(TestPlaces::parse(&[&line]), Some(places.clone()));
        assert_eq!(places.container_names(), ["app"]);
        assert_eq!(places.get(""), Some(&Place::Local));
        assert_eq!(places.get("d"), None);
        assert_eq!(TestPlaces::parse(&["x"]), None);
    }
}

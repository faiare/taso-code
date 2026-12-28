//! プロジェクトごとに覚える、対象のリモート。

use serde::{Deserialize, Serialize};

use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとの GitHub の状態。
pub type GithubStore = ProjectStateStore<SavedGithub>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedGithub {
    /// 利用者が選んだリモートの名前。
    pub remote: Option<String>,
}

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for SavedGithub {
    const FILE_NAME: &'static str = "github";
    const WHAT: &'static str = "GitHub の対象のリモート";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

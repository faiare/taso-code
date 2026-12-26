//! プロジェクトごとに覚える、書きかけのメッセージと変更の並べ方。

use std::path::PathBuf;

use gpui_kit::App;
use serde::{Deserialize, Serialize};

use crate::git_log::change_rows::ChangeLayout;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとのコミットのツールウィンドウの状態。
pub type CommitPanelStore = ProjectStateStore<SavedCommitPanel>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedCommitPanel {
    message: String,
    tree: bool,
}

impl SavedCommitPanel {
    pub fn new(message: String, layout: ChangeLayout) -> Self {
        Self {
            message,
            tree: layout == ChangeLayout::Tree,
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn layout(&self) -> ChangeLayout {
        if self.tree {
            ChangeLayout::Tree
        } else {
            ChangeLayout::Groups
        }
    }

    /// `root` の状態として覚える。何も変えていないプロジェクトは記録しない。
    pub fn record(self, root: PathBuf, cx: &mut App) {
        if CommitPanelStore::get(&root, cx).is_some() || self != Self::default() {
            CommitPanelStore::record(root, self, cx);
        }
    }
}

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for SavedCommitPanel {
    const FILE_NAME: &'static str = "commit-panels";
    const WHAT: &'static str = "コミットのツールウィンドウの状態";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{ChangeLayout, ProjectState as _, SavedCommitPanel};

    #[test]
    fn a_message_of_several_lines_is_written_on_one_line_and_read_back() {
        let saved = SavedCommitPanel::new("件名\n\n\t本文".into(), ChangeLayout::Tree);

        let text = saved.serialize();

        assert!(!text.contains(['\t', '\n']), "{text}");
        assert_eq!(SavedCommitPanel::parse(&[&text]), Some(saved));
        assert_eq!(
            SavedCommitPanel::parse(&["{}"]),
            Some(SavedCommitPanel::default())
        );
    }
}

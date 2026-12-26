//! 最近前面に出したファイル。プロジェクトごとに覚え、開き直しても順番を保つ。

use std::path::{Path, PathBuf};

use gpui_kit::App;

use crate::file_ops::rebase;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとの最近のファイル。
pub type RecentFilesStore = ProjectStateStore<RecentFiles>;

/// 1 つのプロジェクトで覚えておく数の上限。
const LIMIT: usize = 50;

/// 新しい順に並べたパス。閉じたファイルも、アプリの外で消えたファイル（ブランチの切り替えで戻ることが
/// ある）も残す。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecentFiles(Vec<PathBuf>);

impl RecentFiles {
    /// `path` を前面に出した。
    pub fn used(&mut self, path: PathBuf) {
        self.0.retain(|other| *other != path);
        self.0.insert(0, path);
        self.0.truncate(LIMIT);
    }

    pub fn iter(&self) -> impl Iterator<Item = &PathBuf> {
        self.0.iter()
    }

    /// `from` が `to` に移った。移した先に前からあった記録は、上書きされたファイルのもの。
    pub fn rename(&mut self, from: &Path, to: &Path) {
        if !self.0.iter().any(|path| path.starts_with(from)) {
            return;
        }
        self.0
            .retain(|path| path.starts_with(from) || !path.starts_with(to));
        for path in &mut self.0 {
            if let Some(new) = rebase(path, from, to) {
                *path = new;
            }
        }
    }

    /// `gone` に当たるファイルを、アプリの中で消した。
    pub fn forget(&mut self, gone: impl Fn(&Path) -> bool) {
        self.0.retain(|path| !gone(path));
    }

    /// `root` のプロジェクトで覚えているもの。
    pub fn load(root: &Path, cx: &App) -> Self {
        // 部品だけを動かすときは、覚える仕組みを用意していない。
        cx.has_global::<RecentFilesStore>()
            .then(|| RecentFilesStore::get(root, cx).cloned())
            .flatten()
            .unwrap_or_default()
    }

    /// `root` のプロジェクトのものとして覚える。
    pub fn remember(&self, root: &Path, cx: &mut App) {
        if cx.has_global::<RecentFilesStore>() && RecentFilesStore::get(root, cx) != Some(self) {
            RecentFilesStore::record(root.to_path_buf(), self.clone(), cx);
        }
    }
}

/// 欄は 1 つで、パスの並びを JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for RecentFiles {
    const FILE_NAME: &'static str = "recent-files";
    const WHAT: &'static str = "最近のファイル";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        // UTF-8 でないパスは JSON に書けない。
        let printable: Vec<&str> = self.0.iter().filter_map(|path| path.to_str()).collect();
        serde_json::to_string(&printable).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        let mut paths: Vec<PathBuf> = serde_json::from_str(fields.first()?).ok()?;
        paths.truncate(LIMIT);
        Some(Self(paths))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{LIMIT, RecentFiles};
    use crate::project_states::ProjectState as _;

    /// `paths` を新しい順に並べたもの。
    fn recent(paths: &[&str]) -> RecentFiles {
        RecentFiles(paths.iter().map(PathBuf::from).collect())
    }

    fn paths(recent: &RecentFiles) -> Vec<&str> {
        recent.iter().filter_map(|path| path.to_str()).collect()
    }

    #[test]
    fn a_file_used_again_comes_first_without_duplicates() {
        let mut recent = RecentFiles::default();
        for name in ["a", "b", "a", "c"] {
            recent.used(PathBuf::from(name));
        }
        assert_eq!(paths(&recent), ["c", "a", "b"]);
    }

    #[test]
    fn the_oldest_files_are_forgotten() {
        let mut recent = RecentFiles::default();
        for ix in 0..=LIMIT {
            recent.used(PathBuf::from(ix.to_string()));
        }
        assert_eq!(recent.iter().count(), LIMIT);
        assert!(!paths(&recent).contains(&"0"));
    }

    #[test]
    fn renamed_files_keep_their_place() {
        let mut files = recent(&["/p/b", "/p/dir/a", "/p/directory", "/p/new/a"]);
        files.rename(Path::new("/p/dir"), Path::new("/p/new"));
        // 上書きされたファイルの記録は、重ねて残さない。
        assert_eq!(paths(&files), ["/p/b", "/p/new/a", "/p/directory"]);
        files.rename(Path::new("/p/other"), Path::new("/p/b"));
        assert_eq!(paths(&files), ["/p/b", "/p/new/a", "/p/directory"]);
    }

    #[test]
    fn saved_files_are_read_back_in_order() {
        let files = recent(&["/p/a\tb", "/p/日本\n"]);
        let saved = files.serialize();
        assert!(!saved.contains(['\t', '\n']));
        assert_eq!(RecentFiles::parse(&[&saved]), Some(files));
        assert_eq!(RecentFiles::parse(&["broken"]), None);
    }
}

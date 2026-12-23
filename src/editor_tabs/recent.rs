//! 最近前面に出したファイル。

use std::path::{Path, PathBuf};

/// 覚えておく数の上限。
const LIMIT: usize = 50;

/// 新しい順に並べたパス。閉じたファイルも残す。
#[derive(Default)]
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

    /// 覚えているパスを、`renamed` が返す新しいパスに合わせる（`None` なら変えない）。
    pub fn rename(&mut self, renamed: impl Fn(&Path) -> Option<PathBuf>) {
        for path in &mut self.0 {
            if let Some(new) = renamed(path) {
                *path = new;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{LIMIT, RecentFiles};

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
        let mut recent = RecentFiles::default();
        recent.used(PathBuf::from("a"));
        recent.used(PathBuf::from("b"));
        recent.rename(|path| (path == Path::new("a")).then(|| PathBuf::from("z")));
        assert_eq!(paths(&recent), ["b", "z"]);
    }
}

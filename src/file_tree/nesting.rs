//! 子がディレクトリ 1 つだけの並び（`jp/co/taso`）を、ツリーの 1 行にまとめる判定と、
//! 利用者が分けて出すと決めた並びの保存。
//!
//! まとめられるかは子を読まないと分からないので、開いたディレクトリの直下から 1 つずつ先読み
//! する。先読みは、子が 1 つでないと分かった所でやめ、数と深さを [`SIBLING_LIMIT`] と
//! [`DEPTH_LIMIT`] に抑える。

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::App;
use serde::{Deserialize, Serialize};

use super::listing::{Listing, is_hidden_name};
use crate::file_ops::rebase;
use crate::project_states::{ProjectState, ProjectStateStore};

/// 直下のディレクトリがこれより多ければ（`node_modules` など）、先読みせず、まとめない。
pub const SIBLING_LIMIT: usize = 200;

/// 1 行にまとめる、下の階層の数。
const DEPTH_LIMIT: usize = 16;

/// アプリ全体で 1 つの、プロジェクトごとの、分けて出すディレクトリ。
pub type SplitDirsStore = ProjectStateStore<SavedSplitDirs>;

/// 子と 1 行にまとめないディレクトリの、プロジェクトからのパス。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedSplitDirs(BTreeSet<PathBuf>);

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for SavedSplitDirs {
    const FILE_NAME: &'static str = "split-dirs";
    const WHAT: &'static str = "ツリーで分けて出すディレクトリ";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        // UTF-8 でないパスは JSON に書けない。
        let printable: BTreeSet<&str> = self.0.iter().filter_map(|path| path.to_str()).collect();
        serde_json::to_string(&printable).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

/// 子と 1 行にまとめないと利用者が決めたディレクトリ。複製は同じ一覧を指す。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SplitDirs(Arc<BTreeSet<PathBuf>>);

impl SplitDirs {
    /// `root` のプロジェクトで覚えているもの。
    pub fn load(root: &Path, cx: &App) -> Self {
        let saved = SplitDirsStore::get(root, cx);
        Self(Arc::new(
            saved
                .into_iter()
                .flat_map(|saved| &saved.0)
                .map(|dir| root.join(dir))
                .collect(),
        ))
    }

    fn save(&self, root: &Path, cx: &mut App) {
        let dirs = self.0.iter().filter_map(|dir| dir.strip_prefix(root).ok());
        let saved = SavedSplitDirs(dirs.map(Path::to_path_buf).collect());
        SplitDirsStore::record(root.to_path_buf(), saved, cx);
    }

    pub fn contains(&self, dir: &Path) -> bool {
        self.0.contains(dir)
    }

    /// `dirs` を分けるか、分けるのをやめて、覚える。
    pub fn set(&mut self, dirs: &[PathBuf], split: bool, root: &Path, cx: &mut App) {
        let all = Arc::make_mut(&mut self.0);
        for dir in dirs {
            if split {
                all.insert(dir.clone());
            } else {
                all.remove(dir);
            }
        }
        self.save(root, cx);
    }

    /// `from` が `to` に移った。決めたことを、移した先に引き継ぐ。
    pub fn renamed(&mut self, from: &Path, to: &Path, root: &Path, cx: &mut App) {
        if !self.0.iter().any(|dir| dir.starts_with(from)) {
            return;
        }
        self.0 = Arc::new(
            self.0
                .iter()
                .map(|dir| rebase(dir, from, to).unwrap_or_else(|| dir.clone()))
                .collect(),
        );
        self.save(root, cx);
    }

    /// `dir` を含む、分けた並び。`dir` から、分けたものが途切れずに続く範囲を、上から並べる。
    pub fn around(&self, dir: &Path) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = dir
            .ancestors()
            .skip(1)
            .take_while(|above| self.contains(above))
            .map(Path::to_path_buf)
            .collect();
        found.reverse();
        // 親が先に並んでいるので、1 度で下までたどれる。
        for split in self.0.iter().filter(|split| split.starts_with(dir)) {
            if split == dir
                || split
                    .parent()
                    .is_some_and(|above| found.iter().any(|f| f == above))
            {
                found.push(split.clone());
            }
        }
        found
    }

    #[cfg(test)]
    pub fn of(dirs: impl IntoIterator<Item = PathBuf>) -> Self {
        Self(Arc::new(dirs.into_iter().collect()))
    }
}

/// `dir` の直下の一覧に、それぞれのディレクトリを 1 行にまとめる範囲を付ける。
/// ディスクを読むので、バックグラウンドで呼ぶ。
pub fn nest(mut listing: Listing, dir: &Path, split: &SplitDirs) -> Listing {
    // リンクの先はたどらない（循環しうるうえ、操作がリンクの先に及んでしまう）。
    let mut dirs: Vec<_> = listing
        .entries_mut()
        .filter(|entry| entry.is_dir() && !entry.is_link())
        .collect();
    if dirs.len() > SIBLING_LIMIT {
        return listing;
    }
    for entry in &mut dirs {
        let head = dir.join(entry.name());
        let levels = levels_below(&head, split);
        entry.set_nested(levels);
    }
    listing
}

/// `head` から始まる行にまとめる、最も深いディレクトリ。
pub fn deepest(head: &Path, split: &SplitDirs) -> PathBuf {
    let mut path = head.to_path_buf();
    if !head.is_symlink() {
        path.extend(levels_below(head, split));
    }
    path
}

/// `head` と 1 行にまとめる、下のディレクトリの名前。
fn levels_below(head: &Path, split: &SplitDirs) -> Vec<OsString> {
    let mut dir = head.to_path_buf();
    let mut levels = Vec::new();
    while levels.len() < DEPTH_LIMIT
        && !split.contains(&dir)
        && let Some(name) = only_child_dir(&dir)
    {
        dir.push(&name);
        levels.push(name);
    }
    levels
}

/// `dir` の、ツリーに出る子がディレクトリ 1 つだけなら（リンクは除く）、その名前。
/// そうでないと分かった所で読むのをやめる。
fn only_child_dir(dir: &Path) -> Option<OsString> {
    let mut only = None;
    for entry in fs::read_dir(dir).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if is_hidden_name(&name) {
            continue;
        }
        if only.is_some() || !entry.file_type().ok()?.is_dir() {
            return None;
        }
        only = Some(name);
    }
    only
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{DEPTH_LIMIT, SIBLING_LIMIT, SavedSplitDirs, SplitDirs, deepest, nest};
    use crate::file_tree::listing::read_listing;
    use crate::project_states::ProjectState as _;

    /// `dirs` と `files` を置いたディレクトリ。
    fn tree(dirs: &[&str], files: &[&str]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for dir in dirs {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        for file in files {
            let path = root.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        root
    }

    /// `head` の行の、`root` からのパス。
    fn merged(root: &Path, head: &str, split: &SplitDirs) -> PathBuf {
        let deepest = deepest(&root.join(head), split);
        deepest.strip_prefix(root).unwrap().to_path_buf()
    }

    #[test]
    fn directories_are_followed_while_they_hold_only_one_directory() {
        let root = tree(
            &["empty/inner"],
            &[
                "jp/co/taso/Main.kt",
                "two/a/x",
                "two/b/x",
                "mixed/a/x",
                "mixed/y",
            ],
        );
        let split = SplitDirs::default();

        assert_eq!(merged(root.path(), "jp", &split), Path::new("jp/co/taso"));
        assert_eq!(
            merged(root.path(), "empty", &split),
            Path::new("empty/inner")
        );
        assert_eq!(merged(root.path(), "two", &split), Path::new("two"));
        assert_eq!(merged(root.path(), "mixed", &split), Path::new("mixed"));
        assert_eq!(merged(root.path(), "gone", &split), Path::new("gone"));
    }

    #[test]
    fn names_the_tree_hides_do_not_count() {
        let root = tree(&[], &["jp/.DS_Store", "jp/co/a.txt"]);
        assert_eq!(
            merged(root.path(), "jp", &SplitDirs::default()),
            Path::new("jp/co")
        );
    }

    #[test]
    fn links_are_neither_followed_nor_merged() {
        let root = tree(&["real/inner", "holder"], &[]);
        let link = |to: &str, at: &str| {
            std::os::unix::fs::symlink(root.path().join(to), root.path().join(at)).unwrap();
        };
        link("real", "link");
        // たどると終わらない。
        link("holder", "holder/again");
        let split = SplitDirs::default();

        assert_eq!(merged(root.path(), "link", &split), Path::new("link"));
        assert_eq!(merged(root.path(), "holder", &split), Path::new("holder"));
        let listing = nest(read_listing(root.path(), 100).unwrap(), root.path(), &split);
        let nested: Vec<_> = listing
            .into_parts()
            .0
            .iter()
            .map(|entry| (entry.name().to_owned(), entry.nested().len()))
            .collect();
        assert_eq!(
            nested,
            [("holder".into(), 0), ("link".into(), 0), ("real".into(), 1)]
        );
    }

    #[test]
    fn split_directories_end_the_row() {
        let root = tree(&["jp/co/taso"], &[]);
        let split = SplitDirs::of([root.path().join("jp/co")]);
        assert_eq!(merged(root.path(), "jp", &split), Path::new("jp/co"));
    }

    #[test]
    fn the_depth_is_limited() {
        let deep = vec!["d"; DEPTH_LIMIT + 5].join("/");
        let root = tree(&[&deep], &[]);
        let merged = merged(root.path(), "d", &SplitDirs::default());
        assert_eq!(merged.components().count(), DEPTH_LIMIT + 1);
    }

    #[test]
    fn nothing_is_merged_where_there_are_too_many_directories() {
        let root = tempfile::tempdir().unwrap();
        let merges = || {
            let listing = read_listing(root.path(), 5_000).unwrap();
            nest(listing, root.path(), &SplitDirs::default())
                .into_parts()
                .0
                .iter()
                .filter(|entry| !entry.nested().is_empty())
                .count()
        };
        for ix in 0..SIBLING_LIMIT {
            fs::create_dir_all(root.path().join(format!("d{ix}/inner"))).unwrap();
        }
        assert_eq!(merges(), SIBLING_LIMIT);
        fs::create_dir(root.path().join("more")).unwrap();
        assert_eq!(merges(), 0);
    }

    #[test]
    fn around_finds_the_whole_split_run() {
        let split =
            SplitDirs::of(["/p/jp", "/p/jp/co", "/p/jp/co/x/y", "/p/other"].map(Into::into));
        let run = [PathBuf::from("/p/jp"), PathBuf::from("/p/jp/co")];
        for dir in ["/p/jp", "/p/jp/co", "/p/jp/co/taso"] {
            assert_eq!(split.around(Path::new(dir)), run, "{dir}");
        }
        assert_eq!(split.around(Path::new("/p")), [] as [PathBuf; 0]);
        assert_eq!(split.around(Path::new("/p/jp/co/x/z")), [] as [PathBuf; 0]);
    }

    #[test]
    fn saved_directories_are_one_field_on_one_line() {
        let saved = SavedSplitDirs(["a\tb/c\nd".into(), "日本".into()].into());
        let text = saved.serialize();
        assert!(!text.contains(['\t', '\n']), "{text}");
        assert_eq!(SavedSplitDirs::parse(&[&text]), Some(saved));
        assert_eq!(SavedSplitDirs::parse(&["{broken"]), None);
    }
}

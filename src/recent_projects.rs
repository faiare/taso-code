//! 最近開いたプロジェクトの一覧と、その保存。
//!
//! 一覧は新しい順に並べ、[`LIMIT`] 件までを持つ。保存先は 1 行に 1 つのパスを書いたテキストファイル。

use std::path::{Path, PathBuf};

use gpui_kit::{App, BorrowAppContext as _, Global};

use crate::app_data::{self, SerialWriter};

/// 覚えておくプロジェクトの数。
const LIMIT: usize = 20;

/// 最近開いたプロジェクトのディレクトリ。新しい順。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentProjects {
    paths: Vec<PathBuf>,
}

impl RecentProjects {
    /// 保存したファイルの中身から読む。空行・重複・上限を超えた分は捨てる。
    #[cfg(test)]
    fn parse(text: &str) -> Self {
        Self::from_paths(app_data::parse_paths(text))
    }

    fn from_paths(mut paths: Vec<PathBuf>) -> Self {
        paths.truncate(LIMIT);
        Self { paths }
    }

    fn serialize(&self) -> String {
        app_data::serialize_paths(&self.paths)
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// `path` を先頭に置く。すでにあれば先頭へ移す。
    fn push(&mut self, path: PathBuf) {
        self.paths.retain(|recent| *recent != path);
        self.paths.insert(0, path);
        self.paths.truncate(LIMIT);
    }

    /// `path` を一覧から除く。
    fn remove(&mut self, path: &Path) {
        self.paths.retain(|recent| recent != path);
    }
}

/// アプリ全体で 1 つの一覧と、その保存先。
pub struct RecentProjectsStore {
    recent: RecentProjects,
    writer: SerialWriter,
}

impl Global for RecentProjectsStore {}

const WHAT: &str = "最近のプロジェクト";

impl RecentProjectsStore {
    /// 既定の保存先から一覧を読み、グローバルに置く。終了時には実行中の保存を待つ。
    pub fn init(cx: &mut App) {
        Self::init_with_file(app_data::default_file("recent-projects"), cx);
    }

    /// [`init`](Self::init) の保存先を `file` にしたもの。`None` なら保存しない。
    pub fn init_with_file(file: Option<PathBuf>, cx: &mut App) {
        let recent = file.as_deref().map_or_default(load);
        cx.set_global(Self {
            recent,
            writer: SerialWriter::new(file, WHAT),
        });
        cx.on_app_quit(|cx| {
            let saving = cx.global_mut::<Self>().writer.take_pending();
            async move {
                if let Some(saving) = saving {
                    saving.await;
                }
            }
        })
        .detach();
    }

    pub fn recent(cx: &App) -> &RecentProjects {
        &cx.global::<Self>().recent
    }

    /// `path` を一覧の先頭に置いて保存する。
    pub fn push(path: PathBuf, cx: &mut App) {
        cx.global_mut::<Self>().recent.push(path);
        Self::save(cx);
    }

    /// `path` を一覧から除いて保存する。
    pub fn remove(path: &Path, cx: &mut App) {
        cx.global_mut::<Self>().recent.remove(path);
        Self::save(cx);
    }

    fn save(cx: &mut App) {
        let text = cx.global::<Self>().recent.serialize();
        cx.update_global::<Self, _>(|store, cx| store.writer.write(text, cx));
    }
}

/// `file` から一覧を読む。ファイルがなければ空。
fn load(file: &Path) -> RecentProjects {
    RecentProjects::from_paths(app_data::load_paths(file, WHAT))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{LIMIT, RecentProjects, load};

    fn paths(recent: &RecentProjects) -> Vec<&str> {
        recent
            .paths()
            .iter()
            .map(|path| path.to_str().unwrap())
            .collect()
    }

    #[test]
    fn push_puts_the_path_first_and_moves_an_existing_one() {
        let mut recent = RecentProjects::default();
        recent.push(PathBuf::from("/a"));
        recent.push(PathBuf::from("/b"));
        recent.push(PathBuf::from("/a"));
        assert_eq!(paths(&recent), ["/a", "/b"]);
    }

    #[test]
    fn push_keeps_at_most_the_limit() {
        let mut recent = RecentProjects::default();
        for ix in 0..=LIMIT {
            recent.push(PathBuf::from(format!("/p{ix}")));
        }
        assert_eq!(recent.paths().len(), LIMIT);
        assert_eq!(recent.paths()[0], Path::new(&format!("/p{LIMIT}")));
        assert!(!recent.paths().contains(&PathBuf::from("/p0")));
    }

    #[test]
    fn remove_drops_the_path() {
        let mut recent = RecentProjects::parse("/a\n/b\n");
        recent.remove(Path::new("/a"));
        assert_eq!(paths(&recent), ["/b"]);
    }

    #[test]
    fn parse_skips_blank_lines_and_duplicates() {
        let recent = RecentProjects::parse("/a\n\n/b\n/a\n");
        assert_eq!(paths(&recent), ["/a", "/b"]);
    }

    #[test]
    fn parse_keeps_at_most_the_limit() {
        let text = (0..LIMIT + 5)
            .map(|ix| format!("/p{ix}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(RecentProjects::parse(&text).paths().len(), LIMIT);
    }

    #[test]
    fn serialize_round_trips_and_skips_paths_with_line_breaks() {
        let mut recent = RecentProjects::default();
        recent.push(PathBuf::from("/with\nbreak"));
        recent.push(PathBuf::from("/b c"));
        recent.push(PathBuf::from("/a"));
        let text = recent.serialize();
        assert_eq!(text, "/a\n/b c\n");
        assert_eq!(paths(&RecentProjects::parse(&text)), ["/a", "/b c"]);
    }

    #[test]
    fn load_of_a_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&dir.path().join("missing")), RecentProjects::default());
    }
}

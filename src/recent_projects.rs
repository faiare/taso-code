//! 最近開いたプロジェクトの一覧と、その保存。
//!
//! 一覧は新しい順に並べ、[`LIMIT`] 件までを持つ。保存先は 1 行に 1 つのパスを書いたテキストファイル。

use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext as _, Global, Task};

/// 覚えておくプロジェクトの数。
const LIMIT: usize = 20;

/// 最近開いたプロジェクトのディレクトリ。新しい順。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentProjects {
    paths: Vec<PathBuf>,
}

impl RecentProjects {
    /// 保存したファイルの中身から読む。空行・重複・上限を超えた分は捨てる。
    fn parse(text: &str) -> Self {
        let mut recent = Self::default();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let path = PathBuf::from(line);
            if !recent.paths.contains(&path) && recent.paths.len() < LIMIT {
                recent.paths.push(path);
            }
        }
        recent
    }

    /// 保存するファイルの中身。1 行に収まらないパス（UTF-8 でない、改行を含む）は書かない。
    fn serialize(&self) -> String {
        self.paths
            .iter()
            .filter_map(|path| path.to_str())
            .filter(|path| !path.contains(['\n', '\r']))
            .flat_map(|path| [path, "\n"])
            .collect()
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
    /// 保存先。決められない環境（ホームディレクトリが分からないなど）では保存しない。
    file: Option<PathBuf>,
    /// 実行中の保存。次の保存はこれを待ってから書き、書く順序を変えない。
    saving: Option<Task<()>>,
}

impl Global for RecentProjectsStore {}

impl RecentProjectsStore {
    /// 既定の保存先から一覧を読み、グローバルに置く。終了時には実行中の保存を待つ。
    pub fn init(cx: &mut App) {
        Self::init_with_file(default_file(), cx);
    }

    /// [`init`](Self::init) の保存先を `file` にしたもの。`None` なら保存しない。
    pub fn init_with_file(file: Option<PathBuf>, cx: &mut App) {
        let recent = file.as_deref().map_or_default(load);
        cx.set_global(Self {
            recent,
            file,
            saving: None,
        });
        cx.on_app_quit(|cx| {
            let saving = cx.global_mut::<Self>().saving.take();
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
        let store = cx.global_mut::<Self>();
        let Some(file) = store.file.clone() else {
            return;
        };
        let text = store.recent.serialize();
        let previous = store.saving.take();
        let saving = cx.background_spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            if let Err(error) = save(&file, &text) {
                eprintln!(
                    "最近のプロジェクトを保存できません（{}）: {error}",
                    file.display()
                );
            }
        });
        cx.global_mut::<Self>().saving = Some(saving);
    }
}

/// `file` から一覧を読む。ファイルがなければ空。
fn load(file: &Path) -> RecentProjects {
    match std::fs::read_to_string(file) {
        Ok(text) => RecentProjects::parse(&text),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!(
                    "最近のプロジェクトを読み込めません（{}）: {error}",
                    file.display()
                );
            }
            RecentProjects::default()
        }
    }
}

/// `text` を `file` に書く。書きかけのファイルが残らないよう、隣に書いてから置き換える。
fn save(file: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = file.with_extension("tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, file)
}

/// 一覧を保存するファイル。OS ごとのアプリのデータを置くディレクトリの下。
fn default_file() -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        home_dir()?.join("Library/Application Support")
    } else if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        match std::env::var_os("XDG_DATA_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => home_dir()?.join(".local/share"),
        }
    };
    Some(base.join("kanata-ide").join("recent-projects"))
}

/// ホームディレクトリ。分からなければ `None`。
pub fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(target_os = "windows") {
        "USERPROFILE"
    } else {
        "HOME"
    };
    std::env::var_os(var)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{LIMIT, RecentProjects, load, save};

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
    fn save_creates_the_directory_and_load_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested/recent-projects");
        save(&file, "/a\n/b\n").unwrap();
        assert_eq!(paths(&load(&file)), ["/a", "/b"]);
        assert!(!file.with_extension("tmp").exists());
    }

    #[test]
    fn load_of_a_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&dir.path().join("missing")), RecentProjects::default());
    }
}

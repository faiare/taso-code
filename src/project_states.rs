//! プロジェクトのディレクトリごとに覚える状態と、その保存。
//!
//! ウィンドウの状態（`window_state`）・ペインの状態（`workbench::saved_panes`）・開いていたファイル
//! （`workbench::session`）・除外するディレクトリ（`exclusions`）・ツリーで分けて出すディレクトリ
//! （`file_tree`）・選んだファイルの種類（`file_types`）・最近のファイル（`editor_tabs::recent`）・
//! 実行の構成（`run_configurations`）・ブックマーク（`bookmarks`）が使う。

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, BorrowAppContext as _, Global};

use crate::app_data::{self, SerialWriter};

/// 覚えておくプロジェクトの数。
const LIMIT: usize = 100;

/// ドラッグしている間などに何度も書かないよう、最後の変更からこれだけ待ってから保存する。
const SAVE_DELAY: Duration = Duration::from_millis(500);

/// プロジェクトごとに覚える状態。
///
/// 保存するファイルでは 1 行が 1 つのプロジェクトで、[`FIELDS`](Self::FIELDS) 個の欄と
/// パスをタブで区切る。パスはタブを含みうるので最後に置く。
pub trait ProjectState: Clone + PartialEq + 'static {
    /// アプリのデータディレクトリに置くファイルの名前。
    const FILE_NAME: &'static str;
    /// エラーの表示に使う名前。
    const WHAT: &'static str;
    /// 欄の数。
    const FIELDS: usize;

    /// タブで区切った [`FIELDS`](Self::FIELDS) 個の欄。欄の中にタブ・改行を含めない。
    fn serialize(&self) -> String;

    /// `fields` は必ず [`FIELDS`](Self::FIELDS) 個ある。読めなければ `None`。
    fn parse(fields: &[&str]) -> Option<Self>;
}

/// プロジェクトのディレクトリごとの状態。新しく記録した順。
#[derive(Debug, PartialEq)]
struct Entries<T>(Vec<(PathBuf, T)>);

impl<T: ProjectState> Entries<T> {
    /// 保存したファイルの中身から読む。読めない行・重複・上限を超えた分は捨てる。
    fn parse(text: &str) -> Self {
        let mut entries = Self(Vec::new());
        for (root, state) in text.lines().filter_map(parse_line) {
            if entries.get(&root).is_none() && entries.0.len() < LIMIT {
                entries.0.push((root, state));
            }
        }
        entries
    }

    /// 保存するファイルの中身。1 行に収まらないパス（UTF-8 でない、改行を含む）は書かない。
    fn serialize(&self) -> String {
        self.0
            .iter()
            .filter_map(|(root, state)| {
                let root = root.to_str().filter(|root| !root.contains(['\n', '\r']))?;
                Some(format!("{}\t{root}\n", state.serialize()))
            })
            .collect()
    }

    fn get(&self, root: &Path) -> Option<&T> {
        self.0
            .iter()
            .find(|(saved_root, _)| saved_root == root)
            .map(|(_, state)| state)
    }

    /// `root` の状態を先頭に置く。変わったかどうかを返す。
    fn record(&mut self, root: PathBuf, state: T) -> bool {
        if self
            .0
            .first()
            .is_some_and(|(first, saved)| *first == root && *saved == state)
        {
            return false;
        }
        self.0.retain(|(saved_root, _)| *saved_root != root);
        self.0.insert(0, (root, state));
        self.0.truncate(LIMIT);
        true
    }
}

fn parse_line<T: ProjectState>(line: &str) -> Option<(PathBuf, T)> {
    let fields: Vec<&str> = line.splitn(T::FIELDS + 1, '\t').collect();
    let (root, fields) = fields.split_last()?;
    if fields.len() != T::FIELDS || root.is_empty() {
        return None;
    }
    Some((PathBuf::from(root), T::parse(fields)?))
}

/// アプリ全体で 1 つの、プロジェクトごとの `T` と、その保存先。
pub struct ProjectStateStore<T> {
    entries: Entries<T>,
    writer: SerialWriter,
    /// 記録した回数。待っている間に次の記録があった保存は、書かずに次に任せる。
    generation: u64,
    /// 記録したがまだ書いていない変更があるか。
    dirty: bool,
}

impl<T: 'static> Global for ProjectStateStore<T> {}

impl<T: ProjectState> ProjectStateStore<T> {
    /// 既定の保存先から読み、グローバルに置く。終了時には待っている保存を済ませる。
    pub fn init(cx: &mut App) {
        Self::init_with_file(app_data::file(T::FILE_NAME, cx), cx);
    }

    /// [`init`](Self::init) の保存先を `file` にしたもの。`None` なら保存しない。
    pub fn init_with_file(file: Option<PathBuf>, cx: &mut App) {
        let entries = file.as_deref().map_or_else(|| Entries(Vec::new()), load);
        cx.set_global(Self {
            entries,
            writer: SerialWriter::new(file, T::WHAT),
            generation: 0,
            dirty: false,
        });
        cx.on_app_quit(Self::flush).detach();
    }

    /// 待っている保存をすぐに始める。返した Future は、書き終えると終わる。
    pub fn flush(cx: &mut App) -> impl Future<Output = ()> + use<T> {
        if cx.global::<Self>().dirty {
            Self::save(cx);
        }
        let saving = cx.global::<Self>().writer.pending();
        async move {
            if let Some(saving) = saving {
                saving.await;
            }
        }
    }

    /// `root` の、最後に記録した状態。
    pub fn get<'a>(root: &Path, cx: &'a App) -> Option<&'a T> {
        cx.global::<Self>().entries.get(root)
    }

    /// `root` の状態を記録し、少し待ってから保存する。
    pub fn record(root: PathBuf, state: T, cx: &mut App) {
        let store = cx.global_mut::<Self>();
        if !store.entries.record(root, state) {
            return;
        }
        store.generation += 1;
        store.dirty = true;
        let generation = store.generation;
        let timer = cx.background_executor().timer(SAVE_DELAY);
        cx.spawn(async move |cx| {
            timer.await;
            cx.update(|cx| {
                if cx.global::<Self>().generation == generation {
                    Self::save(cx);
                }
            });
        })
        .detach();
    }

    fn save(cx: &mut App) {
        let store = cx.global_mut::<Self>();
        store.dirty = false;
        let text = store.entries.serialize();
        cx.update_global::<Self, _>(|store, cx| store.writer.write(text, cx));
    }
}

/// `file` から読む。ファイルがなければ空。
fn load<T: ProjectState>(file: &Path) -> Entries<T> {
    match std::fs::read_to_string(file) {
        Ok(text) => Entries::parse(&text),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("{}を読み込めません（{}）: {error}", T::WHAT, file.display());
            }
            Entries(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gpui_kit::TestAppContext;

    use super::{Entries, LIMIT, ProjectState, ProjectStateStore, SAVE_DELAY, load};

    /// 2 つの欄を持つ状態。
    #[derive(Clone, Debug, PartialEq)]
    struct Pair(u32, u32);

    impl ProjectState for Pair {
        const FILE_NAME: &'static str = "pairs";
        const WHAT: &'static str = "組";
        const FIELDS: usize = 2;

        fn serialize(&self) -> String {
            format!("{}\t{}", self.0, self.1)
        }

        fn parse(fields: &[&str]) -> Option<Self> {
            Some(Self(fields[0].parse().ok()?, fields[1].parse().ok()?))
        }
    }

    #[test]
    fn serialize_and_parse_round_trip() {
        let mut entries = Entries(Vec::new());
        entries.record("/a".into(), Pair(1, 2));
        entries.record("/with\ttab".into(), Pair(3, 4));

        let text = entries.serialize();
        assert_eq!(text, "3\t4\t/with\ttab\n1\t2\t/a\n");
        assert_eq!(Entries::parse(&text), entries);
    }

    #[test]
    fn parse_skips_broken_lines_and_duplicates() {
        let text = "1\t2\t/a\n3\t4\t/a\nx\t2\t/b\n1\t2\t\n1\t2\n\n";
        assert_eq!(
            Entries::parse(text),
            Entries(vec![(PathBuf::from("/a"), Pair(1, 2))])
        );
    }

    #[test]
    fn serialize_skips_paths_with_line_breaks() {
        let mut entries = Entries(Vec::new());
        entries.record("/with\nbreak".into(), Pair(1, 2));
        assert_eq!(entries.serialize(), "");
    }

    #[test]
    fn record_moves_the_root_to_the_front_and_keeps_the_limit() {
        let mut entries = Entries(Vec::new());
        for n in 0..=LIMIT {
            entries.record(format!("/{n}").into(), Pair(1, 2));
        }
        assert_eq!(entries.0.len(), LIMIT);
        assert!(entries.get(Path::new("/0")).is_none());

        assert!(entries.record("/1".into(), Pair(3, 4)));
        assert_eq!(entries.0[0].0, PathBuf::from("/1"));
        assert_eq!(entries.0.len(), LIMIT);
        assert_eq!(entries.get(Path::new("/1")), Some(&Pair(3, 4)));
        // 同じ状態をもう一度記録しても変わらない。
        assert!(!entries.record("/1".into(), Pair(3, 4)));
    }

    #[gpui_kit::test]
    fn store_saves_after_a_delay_and_reads_back(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pairs");
        cx.update(|cx| ProjectStateStore::<Pair>::init_with_file(Some(file.clone()), cx));

        cx.update(|cx| {
            ProjectStateStore::record("/a".into(), Pair(1, 2), cx);
            ProjectStateStore::record("/a".into(), Pair(3, 4), cx);
        });
        cx.run_until_parked();
        assert!(!file.exists());

        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        assert_eq!(load(&file).get(Path::new("/a")), Some(&Pair(3, 4)));
    }

    #[gpui_kit::test]
    fn flush_writes_the_pending_state_without_waiting_for_the_delay(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pairs");
        cx.update(|cx| ProjectStateStore::<Pair>::init_with_file(Some(file.clone()), cx));
        cx.update(|cx| ProjectStateStore::record("/a".into(), Pair(1, 2), cx));

        let flushed = cx.update(ProjectStateStore::<Pair>::flush);
        cx.foreground_executor().block_test(flushed);

        assert_eq!(load(&file).get(Path::new("/a")), Some(&Pair(1, 2)));
    }
}

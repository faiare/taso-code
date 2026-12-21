//! プロジェクトごとのウィンドウの状態（通常・最大化・フルスクリーンと、その大きさと位置）と、その保存。
//!
//! 位置はウィンドウのあるディスプレイを原点にした座標（GPUI の `Window::bounds` と同じ）で持ち、
//! ディスプレイは再起動をまたいでも変わらない UUID で覚える。開くときにどこへ置くかは
//! `windows::placement` が決める。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, BorrowAppContext as _, Bounds, Global, Pixels, WindowBounds, point, px, size};

use crate::app_data::{self, SerialWriter};

/// 覚えておくプロジェクトの数。
const LIMIT: usize = 100;

/// 動かしている間に何度も書かないよう、最後の変更からこれだけ待ってから保存する。
const SAVE_DELAY: Duration = Duration::from_millis(500);

const WHAT: &str = "ウィンドウの状態";

/// ウィンドウの表示のしかた。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    Windowed,
    Maximized,
    Fullscreen,
}

impl WindowMode {
    fn name(self) -> &'static str {
        match self {
            Self::Windowed => "windowed",
            Self::Maximized => "maximized",
            Self::Fullscreen => "fullscreen",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "windowed" => Some(Self::Windowed),
            "maximized" => Some(Self::Maximized),
            "fullscreen" => Some(Self::Fullscreen),
            _ => None,
        }
    }
}

/// 覚えておくウィンドウの状態。
#[derive(Clone, Debug, PartialEq)]
pub struct SavedWindow {
    pub mode: WindowMode,
    /// 通常の表示での大きさと位置。最大化・フルスクリーンなら、戻したときのもの。
    /// ディスプレイを原点にした座標。
    pub bounds: Bounds<Pixels>,
    /// ウィンドウのあったディスプレイの UUID。分からなければ `None`。
    pub display: Option<String>,
}

impl SavedWindow {
    pub fn new(bounds: WindowBounds, display: Option<String>) -> Self {
        let (mode, bounds) = match bounds {
            WindowBounds::Windowed(bounds) => (WindowMode::Windowed, bounds),
            WindowBounds::Maximized(bounds) => (WindowMode::Maximized, bounds),
            WindowBounds::Fullscreen(bounds) => (WindowMode::Fullscreen, bounds),
        };
        Self {
            mode,
            bounds,
            display,
        }
    }
}

/// プロジェクトのディレクトリごとのウィンドウの状態。新しく記録した順。
#[derive(Clone, Debug, Default, PartialEq)]
struct WindowStates {
    entries: Vec<(PathBuf, SavedWindow)>,
}

impl WindowStates {
    /// 保存したファイルの中身から読む。読めない行・重複・上限を超えた分は捨てる。
    ///
    /// 1 行が 1 つのプロジェクトで、タブで区切った「表示のしかた・x・y・幅・高さ・
    /// ディスプレイの UUID（なければ空）・パス」。パスはタブを含みうるので最後に置く。
    fn parse(text: &str) -> Self {
        let mut states = Self::default();
        for (root, saved) in text.lines().filter_map(parse_line) {
            if states.get(&root).is_none() && states.entries.len() < LIMIT {
                states.entries.push((root, saved));
            }
        }
        states
    }

    /// 保存するファイルの中身。1 行に収まらないパス（UTF-8 でない、改行を含む）は書かない。
    fn serialize(&self) -> String {
        let mut text = String::new();
        for (root, saved) in &self.entries {
            let Some(root) = root.to_str().filter(|root| !root.contains(['\n', '\r'])) else {
                continue;
            };
            let Bounds { origin, size } = saved.bounds;
            let _ = writeln!(
                text,
                "{}\t{}\t{}\t{}\t{}\t{}\t{root}",
                saved.mode.name(),
                origin.x.as_f32(),
                origin.y.as_f32(),
                size.width.as_f32(),
                size.height.as_f32(),
                saved.display.as_deref().unwrap_or_default(),
            );
        }
        text
    }

    fn get(&self, root: &Path) -> Option<&SavedWindow> {
        self.entries
            .iter()
            .find(|(saved_root, _)| saved_root == root)
            .map(|(_, saved)| saved)
    }

    /// `root` の状態を先頭に置く。変わったかどうかを返す。
    fn record(&mut self, root: PathBuf, saved: SavedWindow) -> bool {
        if self.entries.first() == Some(&(root.clone(), saved.clone())) {
            return false;
        }
        self.entries.retain(|(saved_root, _)| *saved_root != root);
        self.entries.insert(0, (root, saved));
        self.entries.truncate(LIMIT);
        true
    }
}

fn parse_line(line: &str) -> Option<(PathBuf, SavedWindow)> {
    let mut fields = line.splitn(7, '\t');
    let mode = WindowMode::from_name(fields.next()?)?;
    let mut number = || {
        fields
            .next()?
            .parse::<f32>()
            .ok()
            .filter(|value| value.is_finite())
    };
    let (x, y, width, height) = (number()?, number()?, number()?, number()?);
    if width <= 0. || height <= 0. {
        return None;
    }
    let display = fields.next()?;
    let root = fields.next().filter(|root| !root.is_empty())?;
    Some((
        PathBuf::from(root),
        SavedWindow {
            mode,
            bounds: Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
            display: (!display.is_empty()).then(|| display.to_owned()),
        },
    ))
}

/// アプリ全体で 1 つの、プロジェクトごとのウィンドウの状態と、その保存先。
pub struct WindowStateStore {
    states: WindowStates,
    writer: SerialWriter,
    /// 記録した回数。待っている間に次の記録があった保存は、書かずに次に任せる。
    generation: u64,
    /// 記録したがまだ書いていない変更があるか。
    dirty: bool,
}

impl Global for WindowStateStore {}

impl WindowStateStore {
    /// 既定の保存先から読み、グローバルに置く。終了時には待っている保存を済ませる。
    pub fn init(cx: &mut App) {
        Self::init_with_file(app_data::default_file("window-states"), cx);
    }

    /// [`init`](Self::init) の保存先を `file` にしたもの。`None` なら保存しない。
    pub fn init_with_file(file: Option<PathBuf>, cx: &mut App) {
        let states = file.as_deref().map_or_default(load);
        cx.set_global(Self {
            states,
            writer: SerialWriter::new(file, WHAT),
            generation: 0,
            dirty: false,
        });
        cx.on_app_quit(|cx| {
            if cx.global::<Self>().dirty {
                Self::save(cx);
            }
            let saving = cx.global_mut::<Self>().writer.take_pending();
            async move {
                if let Some(saving) = saving {
                    saving.await;
                }
            }
        })
        .detach();
    }

    /// `root` のウィンドウの、最後に記録した状態。
    pub fn get<'a>(root: &Path, cx: &'a App) -> Option<&'a SavedWindow> {
        cx.global::<Self>().states.get(root)
    }

    /// `root` のウィンドウの状態を記録し、少し待ってから保存する。
    pub fn record(root: PathBuf, saved: SavedWindow, cx: &mut App) {
        let store = cx.global_mut::<Self>();
        if !store.states.record(root, saved) {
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
        let text = store.states.serialize();
        cx.update_global::<Self, _>(|store, cx| store.writer.write(text, cx));
    }
}

/// `file` から読む。ファイルがなければ空。
fn load(file: &Path) -> WindowStates {
    match std::fs::read_to_string(file) {
        Ok(text) => WindowStates::parse(&text),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("{WHAT}を読み込めません（{}）: {error}", file.display());
            }
            WindowStates::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gpui_kit::{Bounds, TestAppContext, WindowBounds, point, px, size};

    use super::{LIMIT, SAVE_DELAY, SavedWindow, WindowMode, WindowStateStore, WindowStates, load};

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn saved(mode: WindowMode, display: Option<&str>) -> SavedWindow {
        SavedWindow {
            mode,
            bounds: bounds(10.5, -20., 1200., 800.),
            display: display.map(str::to_owned),
        }
    }

    #[test]
    fn new_splits_the_window_bounds_into_mode_and_bounds() {
        let restore = bounds(1., 2., 3., 4.);
        assert_eq!(
            SavedWindow::new(WindowBounds::Fullscreen(restore), None),
            SavedWindow {
                mode: WindowMode::Fullscreen,
                bounds: restore,
                display: None,
            }
        );
        assert_eq!(
            SavedWindow::new(WindowBounds::Maximized(restore), None).mode,
            WindowMode::Maximized
        );
    }

    #[test]
    fn serialize_and_parse_round_trip() {
        let mut states = WindowStates::default();
        states.record("/a".into(), saved(WindowMode::Windowed, Some("UUID-1")));
        states.record("/with\ttab".into(), saved(WindowMode::Fullscreen, None));
        states.record("/b".into(), saved(WindowMode::Maximized, Some("UUID-2")));

        let text = states.serialize();
        assert_eq!(
            text.lines().next(),
            Some("maximized\t10.5\t-20\t1200\t800\tUUID-2\t/b")
        );
        assert_eq!(WindowStates::parse(&text), states);
    }

    #[test]
    fn parse_skips_broken_lines_and_duplicates() {
        let text = "\
windowed\t0\t0\t100\t100\t\t/a
windowed\t0\t0\t100\t100\t\t/a
sideways\t0\t0\t100\t100\t\t/b
windowed\t0\t0\t0\t100\t\t/c
windowed\t0\tNaN\t100\t100\t\t/d
windowed\t0\t0\t100\t100\t\t
windowed\t0\t0
";
        let states = WindowStates::parse(text);
        assert_eq!(states.entries.len(), 1);
        assert_eq!(states.entries[0].0, PathBuf::from("/a"));
    }

    #[test]
    fn serialize_skips_paths_with_line_breaks() {
        let mut states = WindowStates::default();
        states.record("/with\nbreak".into(), saved(WindowMode::Windowed, None));
        assert_eq!(states.serialize(), "");
    }

    #[test]
    fn record_moves_the_root_to_the_front_and_keeps_the_limit() {
        let mut states = WindowStates::default();
        for n in 0..=LIMIT {
            states.record(format!("/{n}").into(), saved(WindowMode::Windowed, None));
        }
        assert_eq!(states.entries.len(), LIMIT);
        assert!(states.get(Path::new("/0")).is_none());

        assert!(states.record("/1".into(), saved(WindowMode::Fullscreen, None)));
        assert_eq!(states.entries[0].0, PathBuf::from("/1"));
        assert_eq!(states.entries.len(), LIMIT);
        assert_eq!(
            states.get(Path::new("/1")).map(|saved| saved.mode),
            Some(WindowMode::Fullscreen)
        );
        // 同じ状態をもう一度記録しても変わらない。
        assert!(!states.record("/1".into(), saved(WindowMode::Fullscreen, None)));
    }

    #[gpui_kit::test]
    fn store_saves_after_a_delay_and_reads_back(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("window-states");
        cx.update(|cx| WindowStateStore::init_with_file(Some(file.clone()), cx));

        cx.update(|cx| {
            WindowStateStore::record("/a".into(), saved(WindowMode::Windowed, None), cx);
            WindowStateStore::record("/a".into(), saved(WindowMode::Maximized, None), cx);
        });
        cx.run_until_parked();
        assert!(!file.exists());

        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        let states = load(&file);
        assert_eq!(
            states.get(Path::new("/a")),
            Some(&saved(WindowMode::Maximized, None))
        );
    }
}

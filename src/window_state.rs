//! プロジェクトごとと、単体のファイルのウィンドウの状態（通常・最大化・フルスクリーンと、その
//! 大きさと位置）。
//!
//! 位置はウィンドウのあるディスプレイを原点にした座標（GPUI の `Window::bounds` と同じ）で持ち、
//! ディスプレイは再起動をまたいでも変わらない UUID で覚える。開くときにどこへ置くかは
//! `windows::placement` が決める。

use std::path::Path;

use gpui_kit::{App, Bounds, Pixels, WindowBounds, point, px, size};

use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとのウィンドウの状態。
pub type WindowStateStore = ProjectStateStore<SavedWindow>;

/// アプリ全体で 1 つの、単体のファイルのウィンドウの状態。
pub type FileWindowStateStore = ProjectStateStore<SavedFileWindow>;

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

/// 欄は「表示のしかた・x・y・幅・高さ・ディスプレイの UUID（なければ空）」。
impl ProjectState for SavedWindow {
    const FILE_NAME: &'static str = "window-states";
    const WHAT: &'static str = "ウィンドウの状態";
    const FIELDS: usize = 6;

    fn serialize(&self) -> String {
        let Bounds { origin, size } = self.bounds;
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            self.mode.name(),
            origin.x.as_f32(),
            origin.y.as_f32(),
            size.width.as_f32(),
            size.height.as_f32(),
            self.display.as_deref().unwrap_or_default(),
        )
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        let &[mode, x, y, width, height, display] = fields else {
            return None;
        };
        let number = |field: &str| field.parse::<f32>().ok().filter(|value| value.is_finite());
        let (width, height) = (number(width)?, number(height)?);
        if width <= 0. || height <= 0. {
            return None;
        }
        Some(Self {
            mode: WindowMode::from_name(mode)?,
            bounds: Bounds::new(
                point(px(number(x)?), px(number(y)?)),
                size(px(width), px(height)),
            ),
            display: (!display.is_empty()).then(|| display.to_owned()),
        })
    }
}

/// 単体のファイルのウィンドウの状態。ウィンドウは 1 つなので、状態も 1 つだけ持つ。
/// 読み書きの仕組みはプロジェクトごとの状態と共有し、プロジェクトと混ざらないよう別のファイルに置く。
#[derive(Clone, Debug, PartialEq)]
pub struct SavedFileWindow(SavedWindow);

impl SavedFileWindow {
    /// パスの代わりに使う、決まった名前。
    const KEY: &'static str = "files";

    pub fn get(cx: &App) -> Option<&SavedWindow> {
        FileWindowStateStore::get(Path::new(Self::KEY), cx).map(|saved| &saved.0)
    }

    pub fn record(window: SavedWindow, cx: &mut App) {
        FileWindowStateStore::record(Self::KEY.into(), Self(window), cx);
    }
}

impl ProjectState for SavedFileWindow {
    const FILE_NAME: &'static str = "file-window-state";
    const WHAT: &'static str = "ファイルのウィンドウの状態";
    const FIELDS: usize = SavedWindow::FIELDS;

    fn serialize(&self) -> String {
        self.0.serialize()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        SavedWindow::parse(fields).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, WindowBounds, point, px, size};

    use super::{SavedWindow, WindowMode};
    use crate::project_states::ProjectState as _;

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<gpui_kit::Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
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

    fn parse(text: &str) -> Option<SavedWindow> {
        SavedWindow::parse(&text.split('\t').collect::<Vec<_>>())
    }

    #[test]
    fn serialize_and_parse_round_trip() {
        for (mode, display, text) in [
            (
                WindowMode::Maximized,
                Some("UUID-1"),
                "maximized\t10.5\t-20\t1200\t800\tUUID-1",
            ),
            (
                WindowMode::Fullscreen,
                None,
                "fullscreen\t10.5\t-20\t1200\t800\t",
            ),
        ] {
            let saved = SavedWindow {
                mode,
                bounds: bounds(10.5, -20., 1200., 800.),
                display: display.map(str::to_owned),
            };
            assert_eq!(saved.serialize(), text);
            assert_eq!(parse(text), Some(saved));
        }
    }

    #[test]
    fn parse_rejects_broken_fields() {
        assert!(parse("windowed\t0\t0\t100\t100\t").is_some());
        assert_eq!(parse("sideways\t0\t0\t100\t100\t"), None);
        assert_eq!(parse("windowed\t0\t0\t0\t100\t"), None);
        assert_eq!(parse("windowed\t0\tNaN\t100\t100\t"), None);
    }
}

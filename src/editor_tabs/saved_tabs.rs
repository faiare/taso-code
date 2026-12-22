//! 開いているファイルのタブの、保存しておける形。

use std::path::PathBuf;

use gpui_kit::component::input::{EditorState, Position};
use gpui_kit::{Pixels, Point, point, px};
use serde::{Deserialize, Serialize};

/// 並んでいるファイルのタブと、前面のもの。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedTabs {
    pub tabs: Vec<SavedTab>,
    /// 前面のタブがファイルでなければ `None`。
    pub active: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub path: PathBuf,
    pub view: EditorView,
}

/// エディタのカーソルの位置（行と文字）と、スクロールの位置（ピクセル）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EditorView {
    pub cursor: Position,
    pub scroll: (f32, f32),
}

impl EditorView {
    pub fn of(editor: &EditorState) -> Self {
        let scroll = editor.scroll_offset();
        Self {
            cursor: editor.cursor_position(),
            scroll: (scroll.x.as_f32(), scroll.y.as_f32()),
        }
    }

    pub fn scroll_offset(&self) -> Point<Pixels> {
        point(px(self.scroll.0), px(self.scroll.1))
    }
}

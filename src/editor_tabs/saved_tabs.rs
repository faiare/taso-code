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
    /// 仮のタブのファイル。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tentative: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub path: PathBuf,
    pub view: EditorView,
}

/// エディタのカーソルの位置（行と文字）と、スクロールの位置（ピクセル）、プレビューの出し方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EditorView {
    pub cursor: Position,
    pub scroll: (f32, f32),
    /// 前の版の保存した状態にはない。
    #[serde(default)]
    pub layout: Layout,
}

/// プレビューできるファイルで、エディタとプレビューのどちらを見せるか。
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Layout {
    #[default]
    Editor,
    /// 左にエディタ、右にプレビューを並べる。`editor` はエディタの幅の割合。
    Split {
        editor: f32,
    },
    Preview,
}

impl EditorView {
    pub fn of(editor: &EditorState, layout: Layout) -> Self {
        let scroll = editor.scroll_offset();
        Self {
            cursor: editor.cursor_position(),
            scroll: (scroll.x.as_f32(), scroll.y.as_f32()),
            layout,
        }
    }

    pub fn scroll_offset(&self) -> Point<Pixels> {
        point(px(self.scroll.0), px(self.scroll.1))
    }
}

#[cfg(test)]
mod tests {
    use super::{EditorView, Layout};

    #[test]
    fn a_view_saved_without_a_layout_shows_the_editor() {
        let saved = r#"{"cursor":{"line":3,"character":4},"scroll":[0.0,-60.0]}"#;
        let view: EditorView = serde_json::from_str(saved).unwrap();
        assert_eq!(view.cursor.line, 3);
        assert_eq!(view.layout, Layout::Editor);
    }

    #[test]
    fn layouts_are_read_back() {
        for layout in [
            Layout::Editor,
            Layout::Split { editor: 0.25 },
            Layout::Preview,
        ] {
            let view = EditorView {
                layout,
                ..EditorView::default()
            };
            let text = serde_json::to_string(&view).unwrap();
            assert_eq!(serde_json::from_str::<EditorView>(&text).unwrap(), view);
        }
    }
}

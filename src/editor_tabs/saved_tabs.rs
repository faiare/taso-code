//! 開いているファイルのタブの、保存しておける形。

use std::path::{Path, PathBuf};

use gpui_kit::component::input::{EditorState, Position};
use gpui_kit::{Pixels, Point, point, px};
use serde::{Deserialize, Deserializer, Serialize};

use super::SavedPanes;

/// 並んでいるファイルのタブと、前面のもの。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedTabs {
    pub tabs: Vec<SavedTab>,
    /// 前面のタブがファイルでなければ `None`。
    pub active: Option<PathBuf>,
    /// 仮のタブのファイル。分割ごとに 1 つまで。
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "one_or_many"
    )]
    pub tentative: Vec<PathBuf>,
    /// 分割の形。分割していなければ `None`。分割できなかった版の保存した状態にはない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panes: Option<SavedPanes>,
}

impl SavedTabs {
    /// `keep` を満たさないファイルを、どこからも除く。
    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.tabs.retain(|tab| keep(&tab.path));
        self.active.take_if(|path| !keep(path));
        self.tentative.retain(|path| keep(path));
        if let Some(panes) = &mut self.panes {
            panes.retain(&keep);
        }
    }
}

/// 分割できなかった版は、仮のタブを、並びでなく 1 つのパスで保存した。
fn one_or_many<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<PathBuf>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Many(Vec<PathBuf>),
        One(Option<PathBuf>),
    }
    Ok(match Saved::deserialize(deserializer)? {
        Saved::Many(paths) => paths,
        Saved::One(path) => path.into_iter().collect(),
    })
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
    use std::path::{Path, PathBuf};

    use super::super::panes::Direction;
    use super::{EditorView, Layout, SavedPanes, SavedTabs};

    #[test]
    fn tabs_saved_before_splits_existed_are_read() {
        let view = r#"{"cursor":{"line":3,"character":4},"scroll":[0.0,-60.0]}"#;
        let saved =
            format!(r#"{{"tabs":[{{"path":"/a","view":{view}}}],"active":"/a","tentative":"/a"}}"#);
        let saved: SavedTabs = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved.active, Some(PathBuf::from("/a")));
        assert_eq!(saved.tentative, [PathBuf::from("/a")]);
        assert_eq!(saved.panes, None);
        for tentative in ["", r#","tentative":null"#] {
            let text = format!(r#"{{"tabs":[],"active":null{tentative}}}"#);
            assert_eq!(
                serde_json::from_str::<SavedTabs>(&text).unwrap(),
                SavedTabs::default()
            );
        }
    }

    #[test]
    fn a_dropped_path_is_gone_from_the_splits_too() {
        let pane = |path: &str| {
            Box::new(SavedPanes::Pane {
                files: vec![path.into()],
                active: Some(path.into()),
            })
        };
        let mut saved = SavedTabs {
            active: Some("/a".into()),
            tentative: vec!["/a".into(), "/b".into()],
            panes: Some(SavedPanes::Split {
                direction: Direction::Down,
                ratio: 0.25,
                first: pane("/a"),
                second: pane("/b"),
            }),
            ..SavedTabs::default()
        };
        saved.retain(|path| path != Path::new("/a"));
        assert!(!serde_json::to_string(&saved).unwrap().contains("/a"));
        assert_eq!(saved.tentative, [PathBuf::from("/b")]);
    }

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

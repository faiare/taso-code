//! 行の左の、印の列。ブレークポイントなど、いくつもの機能が 1 つの列を分け合う。
//!
//! 1 行に出せる印は 1 つなので、[`EditorTabs::gutter_for`] に並べた順に、先のものが勝つ。クリックは
//! [`EditorTabs::click_gutter`] が受けて、その行を扱う機能に渡す。

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::input::{
    EditorState, GutterColumn, InputHitArea, LineDecoration, LineDecorationCollection,
    LineDecorationProvider,
};
use gpui_kit::{App, Context, Entity, MouseDownEvent, Pixels, Point, Window};

use super::EditorTabs;

/// 1 つの機能が出す、印と行の背景。
pub(super) type Layer = Rc<dyn LineDecorationProvider>;

/// 優先する順に並べた、1 つのファイルのすべての機能の印。
struct Layers(Vec<Layer>);

impl LineDecorationProvider for Layers {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let mut marked = HashSet::new();
        let mut decorations = Vec::new();
        for layer in &self.0 {
            // 同じ機能の印は、部品と同じく後のものを上に描く。
            let mut own = Vec::new();
            for decoration in layer.line_decorations(rows.clone(), cx) {
                if decoration.gutter_icon().is_none() {
                    decorations.push(decoration);
                } else if marked.contains(&decoration.row()) {
                    let row = LineDecoration::new(decoration.row());
                    decorations.extend(
                        decoration
                            .background()
                            .map(|color| row.with_background(color)),
                    );
                } else {
                    own.push(decoration.row());
                    decorations.push(decoration);
                }
            }
            marked.extend(own);
        }
        decorations
    }

    fn has_gutter_icons(&self) -> bool {
        self.0.iter().any(|layer| layer.has_gutter_icons())
    }
}

/// 1 から数えた行の、0 から数えた番号。
pub(super) fn row_of(line: u32) -> Option<usize> {
    usize::try_from(line).ok()?.checked_sub(1)
}

/// `position` が印の列の上なら、その行（1 から数える）。
fn marked_line(state: &EditorState, position: Point<Pixels>) -> Option<u32> {
    let hit = state.hit_test(position)?;
    let InputHitArea::Gutter {
        column: Some(GutterColumn::Icons),
        ..
    } = hit.area
    else {
        return None;
    };
    u32::try_from(hit.row?).ok()?.checked_add(1)
}

impl EditorTabs {
    /// `path` のファイルに出す印。どの機能も出さないなら `None`（列の幅を取らない）。
    pub(super) fn gutter_for(
        &self,
        path: &Path,
        language: &'static str,
        readonly: bool,
        state: &Entity<EditorState>,
        cx: &mut App,
    ) -> Option<Box<LineDecorationCollection>> {
        let layers: Vec<Layer> = [
            self.breakpoint_layer(path, language, readonly, state, cx),
            // テストの行にブレークポイントを置いたら、見えなくならないよう、そちらを出す。
            self.test_layer(path, language, readonly, state, cx),
            self.bookmark_layer(path, state, cx),
        ]
        .into_iter()
        .flatten()
        .collect();
        if layers.is_empty() {
            return None;
        }
        let gutter = state.update(cx, |state, cx| {
            state.create_line_decorations_collection(Rc::new(Layers(layers)), cx)
        });
        Some(Box::new(gutter))
    }

    /// パスか種類が変わったファイルの印を、付け直す。
    pub(super) fn refresh_gutter(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let Some(file) = self.file_of(state) else {
            return;
        };
        if let Some(old) = file.gutter.take() {
            old.dispose(cx);
        }
        let (path, language, readonly) =
            (file.path.clone(), file.language, file.readonly.is_some());
        let gutter = self.gutter_for(&path, language, readonly, state, cx);
        if let Some(file) = self.file_of(state) {
            file.gutter = gutter;
        }
    }

    /// 印の列か、変更の帯の列を押した。
    pub(super) fn click_gutter(
        &mut self,
        state: &Entity<EditorState>,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.click_change(state, event, window, cx) {
            return;
        }
        if let Some(line) = marked_line(state.read(cx), event.position)
            && !self.click_test(state, line, event, window, cx)
        {
            self.click_breakpoint(state, line, event.button, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ops::Range;
    use std::rc::Rc;

    use gpui_kit::component::input::{LineDecoration, LineDecorationProvider};
    use gpui_kit::{App, Hsla, TestAppContext, black, white};

    use super::Layers;

    struct Fixed(Vec<LineDecoration>);

    impl LineDecorationProvider for Fixed {
        fn line_decorations(&self, _: Range<usize>, _: &App) -> Vec<LineDecoration> {
            self.0.clone()
        }

        fn has_gutter_icons(&self) -> bool {
            true
        }
    }

    #[gpui_kit::test]
    fn the_first_layer_wins_the_icon_but_every_background_stays(cx: &mut TestAppContext) {
        let icon =
            |row, name: &'static str| LineDecoration::new(row).with_gutter_icon(name, black());
        let layers = Layers(vec![
            Rc::new(Fixed(vec![icon(1, "first")])),
            Rc::new(Fixed(vec![
                icon(1, "second").with_background(white()),
                icon(2, "second"),
            ])),
        ]);

        let shown: Vec<(usize, Option<String>, Option<Hsla>)> = cx.update(|cx| {
            let decorations = layers.line_decorations(0..9, cx).into_iter();
            decorations
                .map(|it| {
                    let icon = it.gutter_icon().map(|(icon, _)| icon.to_string());
                    (it.row(), icon, it.background())
                })
                .collect()
        });

        assert_eq!(
            shown,
            [
                (1, Some("first".into()), None),
                (1, None, Some(white())),
                (2, Some("second".into()), None),
            ]
        );
    }
}

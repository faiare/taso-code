//! 移動した先が見やすいよう、エディタをスクロールする。

use gpui_kit::Context;
use gpui_kit::component::input::EditorState;

/// カーソルの行が、見えている範囲の縦の中央に来るようにスクロールする。ファイルの先頭に
/// 近ければ、寄せられるところまでにする（末尾は、部品が余白を足すので寄せられる）。
///
/// まだ一度も描いていないエディタでは、大きさが分からないので何もせず `false` を返す。
pub fn center_cursor(editor: &mut EditorState, cx: &mut Context<EditorState>) -> bool {
    center_offset(editor, editor.cursor(), cx)
}

/// [`center_cursor`] と同じことを、カーソルでなく `offset` の行に行う。
pub fn center_offset(
    editor: &mut EditorState,
    offset: usize,
    cx: &mut Context<EditorState>,
) -> bool {
    let (Some(line_height), Some(bounds)) = (editor.line_height(), editor.text_bounds()) else {
        return false;
    };
    let row = editor.display_map().offset_to_display_row(offset, false);
    let line_height = f64::from(line_height.as_f32());
    let above = (f64::from(bounds.size.height.as_f32()) - line_height) / 2.;
    #[allow(clippy::cast_precision_loss)] // 行数は f64 で正確に表せる。
    let top = row as f64 * line_height;
    editor.set_scroll_y_f64((above - top).min(0.), cx);
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use gpui_kit::component::input::EditorState;
    use gpui_kit::{Entity, TestAppContext};

    /// 描いたエディタで、カーソルの行の中心が、見えている範囲の中心から 1 行未満にあることを
    /// 確かめる（折り返しと折りたたみのないエディタに使う）。
    #[track_caller]
    pub(crate) fn assert_centered(cx: &TestAppContext, editor: &Entity<EditorState>) {
        let (row_center, view_center, line_height) = cx.read(|cx| {
            let editor = editor.read(cx);
            let line_height = editor.line_height().expect("rendered editor").as_f32();
            let height = editor
                .text_bounds()
                .expect("rendered editor")
                .size
                .height
                .as_f32();
            #[allow(clippy::cast_precision_loss)] // テストの行数は f32 で正確に表せる。
            let row = editor.cursor_position().line as f32;
            let row_center = (row + 0.5) * line_height + editor.scroll_offset().y.as_f32();
            (row_center, height / 2., line_height)
        });
        assert!(
            (row_center - view_center).abs() < line_height,
            "row center {row_center}, view center {view_center}, line height {line_height}"
        );
    }
}

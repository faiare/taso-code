//! 移動した先が見やすいよう、エディタをスクロールする。

use std::ops::Range;

use gpui_kit::Context;
use gpui_kit::component::input::{EditorState, Position, RopeExt as _};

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
    place_offset(editor, offset, 0.5, cx)
}

/// `offset` の行を、見えている範囲の上から `ratio`（0 なら上端、1 なら下端）の所に寄せる。
pub fn place_offset(
    editor: &mut EditorState,
    offset: usize,
    ratio: f64,
    cx: &mut Context<EditorState>,
) -> bool {
    let Some((line_height, height)) = sizes(editor) else {
        return false;
    };
    let row = editor.display_map().offset_to_display_row(offset, false);
    let above = (height - line_height).max(0.) * ratio;
    #[allow(clippy::cast_precision_loss)] // 行数は f64 で正確に表せる。
    let top = row as f64 * line_height;
    editor.set_scroll_y_f64((above - top).min(0.), cx);
    true
}

/// `rows` 行だけ、下（負なら上）へスクロールする。続けて位置を尋ねられるよう、描くのを待たずに反映する。
pub fn scroll_rows(editor: &mut EditorState, rows: isize, cx: &mut Context<EditorState>) {
    let Some((line_height, _)) = sizes(editor) else {
        return;
    };
    #[allow(clippy::cast_precision_loss)] // 行数は f64 で正確に表せる。
    editor.scroll_by_y_f64(-(rows as f64) * line_height, cx);
}

/// 上下が切れずに見えている行（折り返しを数える）。まだ描いていなければ `None`。
pub fn whole_rows(editor: &EditorState) -> Option<Range<usize>> {
    /// 端数の誤差で、ちょうど見えている行を外さない。
    const TOLERANCE: f64 = 0.01;
    let (line_height, height) = sizes(editor)?;
    let count = editor.display_map().display_row_count();
    let top = -editor.scroll_y_f64() / line_height;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 行数に収まる。
    let (first, end) = (
        (top - TOLERANCE).ceil().max(0.) as usize,
        (top + height / line_height + TOLERANCE).floor().max(0.) as usize,
    );
    let first = first.min(count.saturating_sub(1));
    Some(first..end.min(count).max(first + 1))
}

/// カーソルを置いてもスクロールしない、最初の行と最後の行の先頭の位置。
pub fn steady_lines(editor: &EditorState) -> Option<(usize, usize)> {
    let mut rows = whole_rows(editor)?;
    let map = editor.display_map();
    // 部品は、カーソルの上下に、これだけの行を見せておく（`cursor_surrounding_padding`）。下は、
    // カーソルの行も数える。
    let (line_height, height) = sizes(editor)?;
    let margin = if height / line_height < 24. { 1 } else { 3 };
    let margin = margin.min((rows.len() - 1) / 2);
    if rows.start > 0 {
        rows.start += margin;
    }
    if rows.end < map.display_row_count() {
        rows.end -= margin.saturating_sub(1);
    }
    let line_of = |row| {
        let line = u32::try_from(map.display_row_to_buffer_line(row)).unwrap_or(u32::MAX);
        editor.text().position_to_offset(&Position::new(line, 0))
    };
    // 折り返した行の途中が一番上なら、その次の行。
    let starts = |row: &usize| map.display_row_column_to_offset(*row, 0) == line_of(*row);
    let first = rows.clone().find(starts).unwrap_or(rows.start);
    Some((line_of(first), line_of(rows.end - 1).max(line_of(first))))
}

/// 1 行の高さと、本文の見えている高さ。
fn sizes(editor: &EditorState) -> Option<(f64, f64)> {
    let (line_height, bounds) = (editor.line_height()?, editor.text_bounds()?);
    Some((
        f64::from(line_height.as_f32()),
        f64::from(bounds.size.height.as_f32()),
    ))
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

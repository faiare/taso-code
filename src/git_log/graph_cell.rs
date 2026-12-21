//! ログの 1 行の左端に描く、コミットグラフの一区切り。

use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, Bounds, Hsla, IntoElement, PathBuilder, Pixels, Styled as _, Window, canvas, fill, point,
    px, size,
};

use crate::git::graph::Half;
use crate::git_state::Loaded;

/// 1 レーンの幅。
pub const LANE_WIDTH: f32 = 14.;
const LINE_WIDTH: f32 = 1.5;
const DOT_SIZE: f32 = 8.;

/// `ix` 行目のグラフ。上下の行と線をつなぐため、高さは行の高さ `height` に合わせる。
/// `is_head` なら点を輪で囲み、今いるコミットだと分かるようにする。
pub fn graph_cell(
    loaded: Arc<Loaded>,
    ix: usize,
    is_head: bool,
    height: Pixels,
    cx: &App,
) -> impl IntoElement {
    let lanes = loaded
        .graph_row(ix)
        .map_or(1, crate::git::graph::GraphRow::width);
    let palette = palette(cx);
    let background = cx.theme().background;
    #[allow(clippy::cast_precision_loss)]
    let width = px(LANE_WIDTH * lanes as f32 + LANE_WIDTH / 2.);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let Some(row) = loaded.graph_row(ix) else {
                return;
            };
            let color = |index: usize| palette[index % palette.len()];
            for edge in &row.edges {
                let (from, to) = match edge.half {
                    Half::Top => (
                        point(lane_x(bounds, edge.from), bounds.top()),
                        point(lane_x(bounds, edge.to), bounds.center().y),
                    ),
                    Half::Bottom => (
                        point(lane_x(bounds, edge.from), bounds.center().y),
                        point(lane_x(bounds, edge.to), bounds.bottom()),
                    ),
                };
                paint_line(window, from, to, color(edge.color));
            }
            let center = point(lane_x(bounds, row.lane), bounds.center().y);
            let dot = color(row.color);
            if is_head {
                let ring = px(DOT_SIZE + 4.);
                window.paint_quad(
                    fill(Bounds::centered_at(center, size(ring, ring)), background)
                        .corner_radii(ring / 2.)
                        .border_widths(px(LINE_WIDTH))
                        .border_color(dot),
                );
            }
            let dot_size = px(DOT_SIZE);
            window.paint_quad(
                fill(Bounds::centered_at(center, size(dot_size, dot_size)), dot)
                    .corner_radii(dot_size / 2.),
            );
        },
    )
    .flex_none()
    .w(width)
    .h(height)
}

fn lane_x(bounds: Bounds<Pixels>, lane: usize) -> Pixels {
    #[allow(clippy::cast_precision_loss)]
    let offset = LANE_WIDTH * lane as f32 + LANE_WIDTH / 2. + LANE_WIDTH / 4.;
    bounds.left() + px(offset)
}

fn paint_line(
    window: &mut Window,
    from: gpui_kit::Point<Pixels>,
    to: gpui_kit::Point<Pixels>,
    color: Hsla,
) {
    let mut path = PathBuilder::stroke(px(LINE_WIDTH));
    path.move_to(from);
    path.line_to(to);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// レーンの色。隣り合うレーンが見分けやすい順に並べる。
fn palette(cx: &App) -> [Hsla; 6] {
    let theme = cx.theme();
    [
        theme.cyan,
        theme.magenta,
        theme.green,
        theme.blue,
        theme.yellow,
        theme.red,
    ]
}

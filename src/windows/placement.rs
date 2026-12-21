//! プロジェクトのウィンドウを開くときに、どのディスプレイのどこへ置くかの判断。
//!
//! 座標はどれもディスプレイを原点にしたもの（GPUI の `Window::bounds`・`visible_bounds` と同じ）。
//!
//! - 覚えている状態があれば、そのディスプレイ（UUID で探す）に戻す。ディスプレイがもうなければ、
//!   代わりのディスプレイ（前面のウィンドウのもの、なければメイン）に置く。
//! - どのディスプレイでも、メニューバーや Dock を除いた見える範囲に収まるよう、大きさと位置を詰める
//!   （解像度が変わった、外したディスプレイの座標のまま、など）。
//! - 覚えている状態がなければ、代わりのディスプレイの中央に置く。
//! - 開いているウィンドウと左上が重なるなら、少しずつずらす（まったく同じ所に重ねない）。

use gpui_kit::{Bounds, DisplayId, Pixels, Point, Size, WindowBounds, point, px};

use crate::window_state::{SavedWindow, WindowMode};

/// 重なったときにずらす量。
const CASCADE_OFFSET: f32 = 25.;

/// 置き場所の候補になるディスプレイ。
#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub id: DisplayId,
    /// 再起動をまたいでも変わらない識別子。取れなければ `None`。
    pub uuid: Option<String>,
    /// メニューバーや Dock を除いた、ウィンドウを置ける範囲。
    pub visible: Bounds<Pixels>,
}

/// 開いているウィンドウの、ディスプレイと左上の位置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenWindow {
    pub display: Option<DisplayId>,
    pub origin: Point<Pixels>,
}

/// 新しいウィンドウの置き場所。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub display: Option<DisplayId>,
    pub bounds: WindowBounds,
}

/// 新しいウィンドウの大きさの決まり。
#[derive(Clone, Copy, Debug)]
pub struct WindowSizes {
    /// 覚えている状態がないときの大きさ。
    pub initial: Size<Pixels>,
    /// これより小さくしない（ディスプレイに収まる範囲で）。
    pub min: Size<Pixels>,
}

/// 新しいウィンドウの置き場所を決める。
///
/// `displays` はいまつながっているディスプレイ、`fallback` は覚えているディスプレイが
/// ないときに使うもの（`displays` になければ先頭を使う）。
pub fn place(
    saved: Option<&SavedWindow>,
    displays: &[Display],
    fallback: Option<DisplayId>,
    sizes: WindowSizes,
    open: &[OpenWindow],
) -> Placement {
    let remembered = saved
        .and_then(|saved| saved.display.as_deref())
        .and_then(|uuid| {
            displays
                .iter()
                .find(|display| display.uuid.as_deref() == Some(uuid))
        });
    let display = remembered
        .or_else(|| displays.iter().find(|display| Some(display.id) == fallback))
        .or_else(|| displays.first());
    let mode = saved.map_or(WindowMode::Windowed, |saved| saved.mode);

    let Some(display) = display else {
        // ディスプレイが分からなければ、詰めずにそのまま置く。
        let bounds = saved.map_or_else(
            || Bounds::new(Point::default(), sizes.initial),
            |saved| saved.bounds,
        );
        return Placement {
            display: None,
            bounds: with_mode(mode, bounds),
        };
    };

    let area = display.visible;
    let bounds = if let Some(saved) = saved {
        clamp(saved.bounds, area, sizes.min)
    } else {
        Bounds::centered_at(area.center(), fit_size(sizes.initial, area.size, sizes.min))
    };
    let occupied: Vec<Point<Pixels>> = open
        .iter()
        .filter(|window| window.display == Some(display.id))
        .map(|window| window.origin)
        .collect();
    Placement {
        display: Some(display.id),
        bounds: with_mode(mode, cascade(bounds, area, &occupied)),
    }
}

fn with_mode(mode: WindowMode, bounds: Bounds<Pixels>) -> WindowBounds {
    match mode {
        WindowMode::Windowed => WindowBounds::Windowed(bounds),
        WindowMode::Maximized => WindowBounds::Maximized(bounds),
        WindowMode::Fullscreen => WindowBounds::Fullscreen(bounds),
    }
}

/// `size` を `area` に収まる大きさにする。`min` までは広げる（`area` を超えない範囲で）。
fn fit_size(size: Size<Pixels>, area: Size<Pixels>, min: Size<Pixels>) -> Size<Pixels> {
    Size {
        width: size.width.max(min.width).min(area.width),
        height: size.height.max(min.height).min(area.height),
    }
}

/// `bounds` を `area` の中に収める。大きすぎれば縮め、はみ出していれば中へ動かす。
fn clamp(bounds: Bounds<Pixels>, area: Bounds<Pixels>, min: Size<Pixels>) -> Bounds<Pixels> {
    let size = fit_size(bounds.size, area.size, min);
    let x = bounds
        .origin
        .x
        .clamp(area.origin.x, area.right() - size.width);
    let y = bounds
        .origin
        .y
        .clamp(area.origin.y, area.bottom() - size.height);
    Bounds::new(point(x, y), size)
}

/// `bounds` の左上が `occupied` のどれかと重なる間、右下へずらす。`area` からはみ出すなら、
/// `area` の左上から並べ直す。
fn cascade(
    mut bounds: Bounds<Pixels>,
    area: Bounds<Pixels>,
    occupied: &[Point<Pixels>],
) -> Bounds<Pixels> {
    let overlaps = |origin: Point<Pixels>| {
        occupied
            .iter()
            .any(|open| (open.x - origin.x).abs() < px(1.) && (open.y - origin.y).abs() < px(1.))
    };
    let offset = px(CASCADE_OFFSET);
    // ずらす先は高々 `occupied` の数だけ塞がっている。
    for _ in 0..=occupied.len() {
        if !overlaps(bounds.origin) {
            break;
        }
        let mut origin = point(bounds.origin.x + offset, bounds.origin.y + offset);
        if origin.x + bounds.size.width > area.right() {
            origin.x = area.origin.x;
        }
        if origin.y + bounds.size.height > area.bottom() {
            origin.y = area.origin.y;
        }
        bounds.origin = origin;
    }
    bounds
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, DisplayId, Pixels, WindowBounds, point, px, size};

    use super::{Display, OpenWindow, Placement, WindowSizes, place};
    use crate::window_state::{SavedWindow, WindowMode};

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn display(n: u32, uuid: &str, visible: Bounds<Pixels>) -> Display {
        Display {
            id: id(n),
            uuid: Some(uuid.to_owned()),
            visible,
        }
    }

    /// 1440×900 のディスプレイで、上 25 がメニューバー。
    fn laptop() -> Display {
        display(1, "LAPTOP", bounds(0., 25., 1440., 875.))
    }

    /// 2560×1440 の外部ディスプレイ。
    fn monitor() -> Display {
        display(2, "MONITOR", bounds(0., 25., 2560., 1415.))
    }

    const SIZES: WindowSizes = WindowSizes {
        initial: gpui_kit::Size {
            width: px(1200.),
            height: px(800.),
        },
        min: gpui_kit::Size {
            width: px(640.),
            height: px(400.),
        },
    };

    fn saved(mode: WindowMode, bounds: Bounds<Pixels>, display: &str) -> SavedWindow {
        SavedWindow {
            mode,
            bounds,
            display: Some(display.to_owned()),
        }
    }

    fn id(n: u32) -> DisplayId {
        DisplayId::new(n.into())
    }

    #[test]
    fn a_saved_window_returns_to_its_display_and_bounds() {
        let saved = saved(
            WindowMode::Windowed,
            bounds(100., 200., 1600., 1000.),
            "MONITOR",
        );
        assert_eq!(
            place(
                Some(&saved),
                &[laptop(), monitor()],
                Some(id(1)),
                SIZES,
                &[]
            ),
            Placement {
                display: Some(id(2)),
                bounds: WindowBounds::Windowed(bounds(100., 200., 1600., 1000.)),
            }
        );
    }

    #[test]
    fn a_window_from_a_missing_display_moves_into_the_fallback_display() {
        let saved = saved(
            WindowMode::Windowed,
            bounds(1800., 600., 1600., 1000.),
            "MONITOR",
        );
        assert_eq!(
            place(Some(&saved), &[laptop()], Some(id(1)), SIZES, &[]),
            Placement {
                display: Some(id(1)),
                // 見える範囲いっぱいまで縮め、中に動かす。
                bounds: WindowBounds::Windowed(bounds(0., 25., 1440., 875.)),
            }
        );
    }

    #[test]
    fn a_window_partly_off_the_display_moves_inside() {
        let saved = saved(
            WindowMode::Windowed,
            bounds(-50., 0., 1000., 600.),
            "LAPTOP",
        );
        assert_eq!(
            place(Some(&saved), &[laptop()], None, SIZES, &[]).bounds,
            WindowBounds::Windowed(bounds(0., 25., 1000., 600.))
        );
        let saved = saved_at(bounds(900., 500., 1000., 600.));
        assert_eq!(
            place(Some(&saved), &[laptop()], None, SIZES, &[]).bounds,
            WindowBounds::Windowed(bounds(440., 300., 1000., 600.))
        );
    }

    fn saved_at(bounds: Bounds<Pixels>) -> SavedWindow {
        saved(WindowMode::Windowed, bounds, "LAPTOP")
    }

    #[test]
    fn a_window_smaller_than_the_minimum_grows_to_it() {
        let saved = saved_at(bounds(10., 30., 100., 50.));
        assert_eq!(
            place(Some(&saved), &[laptop()], None, SIZES, &[]).bounds,
            WindowBounds::Windowed(bounds(10., 30., 640., 400.))
        );
    }

    #[test]
    fn fullscreen_and_maximized_keep_their_mode_with_clamped_restore_bounds() {
        let fullscreen = saved(
            WindowMode::Fullscreen,
            bounds(0., 0., 3000., 2000.),
            "LAPTOP",
        );
        assert_eq!(
            place(Some(&fullscreen), &[laptop()], None, SIZES, &[]).bounds,
            WindowBounds::Fullscreen(bounds(0., 25., 1440., 875.))
        );
        let maximized = saved(
            WindowMode::Maximized,
            bounds(10., 30., 800., 600.),
            "LAPTOP",
        );
        assert_eq!(
            place(Some(&maximized), &[laptop()], None, SIZES, &[]).bounds,
            WindowBounds::Maximized(bounds(10., 30., 800., 600.))
        );
    }

    #[test]
    fn a_new_window_is_centered_on_the_fallback_display() {
        assert_eq!(
            place(None, &[laptop(), monitor()], Some(id(2)), SIZES, &[]),
            Placement {
                display: Some(id(2)),
                bounds: WindowBounds::Windowed(bounds(680., 332.5, 1200., 800.)),
            }
        );
        // 代わりがなければ先頭（メイン）のディスプレイ。
        assert_eq!(
            place(None, &[laptop(), monitor()], None, SIZES, &[]).display,
            Some(id(1))
        );
    }

    #[test]
    fn a_new_window_shrinks_to_a_small_display() {
        let small = display(3, "SMALL", bounds(0., 0., 1000., 700.));
        assert_eq!(
            place(None, &[small], None, SIZES, &[]).bounds,
            WindowBounds::Windowed(bounds(0., 0., 1000., 700.))
        );
    }

    #[test]
    fn a_window_on_top_of_an_open_one_cascades() {
        let open = [
            OpenWindow {
                display: Some(id(2)),
                origin: point(px(680.), px(332.5)),
            },
            OpenWindow {
                display: Some(id(2)),
                origin: point(px(705.), px(357.5)),
            },
            // ほかのディスプレイのウィンドウは関係しない。
            OpenWindow {
                display: Some(id(1)),
                origin: point(px(730.), px(382.5)),
            },
        ];
        assert_eq!(
            place(None, &[laptop(), monitor()], Some(id(2)), SIZES, &open).bounds,
            WindowBounds::Windowed(bounds(730., 382.5, 1200., 800.))
        );
    }

    #[test]
    fn cascading_past_the_edge_starts_again_at_the_top_left() {
        let saved = saved_at(bounds(240., 100., 1200., 800.));
        let open = [OpenWindow {
            display: Some(id(1)),
            origin: point(px(240.), px(100.)),
        }];
        assert_eq!(
            place(Some(&saved), &[laptop()], None, SIZES, &open).bounds,
            WindowBounds::Windowed(bounds(0., 25., 1200., 800.))
        );
    }

    #[test]
    fn without_displays_the_saved_bounds_are_used_as_they_are() {
        let saved = saved_at(bounds(-50., 0., 100., 100.));
        assert_eq!(
            place(Some(&saved), &[], None, SIZES, &[]),
            Placement {
                display: None,
                bounds: WindowBounds::Windowed(bounds(-50., 0., 100., 100.)),
            }
        );
    }
}

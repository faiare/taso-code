//! 左右のペインの幅と下パネルの高さ。
//!
//! 閉じている間も値を残し、開き直すと前の大きさに戻る。

use gpui_kit::{Bounds, Pixels, Point, Rems, Size, rems};

use super::layout::DockSide;

const DEFAULT_SIDE_WIDTH: Rems = rems(18.);
const DEFAULT_BOTTOM_HEIGHT: Rems = rems(16.);
const MIN_SIDE_WIDTH: Rems = rems(10.);
const MIN_BOTTOM_HEIGHT: Rems = rems(6.);
/// ペインを広げても、中央のエディタにはこれだけ残す。
const MIN_CENTER_WIDTH: Rems = rems(10.);
const MIN_CENTER_HEIGHT: Rems = rems(6.);

#[derive(Clone, Debug, PartialEq)]
pub struct DockSizes {
    left: Pixels,
    right: Pixels,
    bottom: Pixels,
}

impl DockSizes {
    pub fn new(rem_size: Pixels) -> Self {
        Self {
            left: DEFAULT_SIDE_WIDTH.to_pixels(rem_size),
            right: DEFAULT_SIDE_WIDTH.to_pixels(rem_size),
            bottom: DEFAULT_BOTTOM_HEIGHT.to_pixels(rem_size),
        }
    }

    /// 覚えておいた大きさから作る。
    pub fn from_saved(left: Pixels, right: Pixels, bottom: Pixels) -> Self {
        Self {
            left,
            right,
            bottom,
        }
    }

    /// `window` の大きさのウィンドウで描くときの、`side` の大きさ。
    ///
    /// 覚えた大きさがいまのウィンドウに収まらなければ、描く大きさだけを詰める。覚えた値は
    /// 変えないので、ウィンドウが広くなれば元の大きさに戻る。
    pub fn shown(&self, side: DockSide, window: Size<Pixels>, rem_size: Pixels) -> Pixels {
        let (min, room) = match side {
            DockSide::Left | DockSide::Right => (
                MIN_SIDE_WIDTH,
                window.width - MIN_CENTER_WIDTH.to_pixels(rem_size),
            ),
            DockSide::Bottom => (
                MIN_BOTTOM_HEIGHT,
                window.height - MIN_CENTER_HEIGHT.to_pixels(rem_size),
            ),
        };
        self.get(side).min(room).max(min.to_pixels(rem_size))
    }

    /// 左右のペインなら幅、下パネルなら高さ。
    pub fn get(&self, side: DockSide) -> Pixels {
        match side {
            DockSide::Left => self.left,
            DockSide::Right => self.right,
            DockSide::Bottom => self.bottom,
        }
    }

    /// `side` の境界をポインタの位置 `pointer` まで動かす。
    ///
    /// `area` は左右のストリップに挟まれた、ペインと下パネルを置く領域。
    /// `opposite` は向かいのペインの幅で、閉じていれば 0（下パネルでは使わない）。
    /// 最小の大きさを下回らず、中央のエディタの最小の大きさを食わないように丸める。
    pub fn resize_to(
        &mut self,
        side: DockSide,
        pointer: Point<Pixels>,
        area: Bounds<Pixels>,
        opposite: Pixels,
        rem_size: Pixels,
    ) {
        let (requested, min, room) = match side {
            DockSide::Left => (
                pointer.x - area.left(),
                MIN_SIDE_WIDTH,
                area.size.width - opposite - MIN_CENTER_WIDTH.to_pixels(rem_size),
            ),
            DockSide::Right => (
                area.right() - pointer.x,
                MIN_SIDE_WIDTH,
                area.size.width - opposite - MIN_CENTER_WIDTH.to_pixels(rem_size),
            ),
            DockSide::Bottom => (
                area.bottom() - pointer.y,
                MIN_BOTTOM_HEIGHT,
                area.size.height - MIN_CENTER_HEIGHT.to_pixels(rem_size),
            ),
        };
        let min = min.to_pixels(rem_size);
        // 窓が狭くて最小の大きさも取れないときは最小を優先し、中央を縮める。
        let clamped = requested.min(room).max(min);
        match side {
            DockSide::Left => self.left = clamped,
            DockSide::Right => self.right = clamped,
            DockSide::Bottom => self.bottom = clamped,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px, size};

    const REM: Pixels = px(16.);

    /// x = 40..1160、y = 0..800 の領域。
    fn area() -> Bounds<Pixels> {
        Bounds::new(point(px(40.), px(0.)), size(px(1120.), px(800.)))
    }

    #[test]
    fn starts_at_the_default_sizes() {
        let sizes = DockSizes::new(REM);
        assert_eq!(sizes.get(DockSide::Left), px(288.));
        assert_eq!(sizes.get(DockSide::Right), px(288.));
        assert_eq!(sizes.get(DockSide::Bottom), px(256.));
    }

    #[test]
    fn shown_fits_the_window_without_forgetting_the_size() {
        let sizes = DockSizes::from_saved(px(900.), px(300.), px(700.));
        let small = size(px(800.), px(500.));
        assert_eq!(sizes.shown(DockSide::Left, small, REM), px(640.));
        assert_eq!(sizes.shown(DockSide::Right, small, REM), px(300.));
        assert_eq!(sizes.shown(DockSide::Bottom, small, REM), px(404.));

        let large = size(px(1600.), px(1000.));
        assert_eq!(sizes.shown(DockSide::Left, large, REM), px(900.));
        assert_eq!(sizes.shown(DockSide::Bottom, large, REM), px(700.));
    }

    #[test]
    fn shown_does_not_go_below_the_minimum() {
        let sizes = DockSizes::from_saved(px(1.), px(300.), px(1.));
        let window = size(px(200.), px(100.));
        assert_eq!(sizes.shown(DockSide::Left, window, REM), px(160.));
        assert_eq!(sizes.shown(DockSide::Right, window, REM), px(160.));
        assert_eq!(sizes.shown(DockSide::Bottom, window, REM), px(96.));
    }

    #[test]
    fn follows_the_pointer_from_the_outer_edge() {
        let mut sizes = DockSizes::new(REM);
        sizes.resize_to(
            DockSide::Left,
            point(px(340.), px(10.)),
            area(),
            px(0.),
            REM,
        );
        sizes.resize_to(
            DockSide::Right,
            point(px(860.), px(10.)),
            area(),
            px(0.),
            REM,
        );
        sizes.resize_to(
            DockSide::Bottom,
            point(px(10.), px(500.)),
            area(),
            px(0.),
            REM,
        );
        assert_eq!(sizes.get(DockSide::Left), px(300.));
        assert_eq!(sizes.get(DockSide::Right), px(300.));
        assert_eq!(sizes.get(DockSide::Bottom), px(300.));
    }

    #[test]
    fn does_not_go_below_the_minimum() {
        let mut sizes = DockSizes::new(REM);
        sizes.resize_to(DockSide::Left, point(px(0.), px(10.)), area(), px(0.), REM);
        sizes.resize_to(
            DockSide::Bottom,
            point(px(10.), px(790.)),
            area(),
            px(0.),
            REM,
        );
        assert_eq!(sizes.get(DockSide::Left), px(160.));
        assert_eq!(sizes.get(DockSide::Bottom), px(96.));
    }

    #[test]
    fn leaves_the_center_its_minimum() {
        let mut sizes = DockSizes::new(REM);
        // 右に 300 のペインがあれば、左は 1120 - 300 - 160 = 660 まで。
        sizes.resize_to(
            DockSide::Left,
            point(px(1100.), px(10.)),
            area(),
            px(300.),
            REM,
        );
        assert_eq!(sizes.get(DockSide::Left), px(660.));

        sizes.resize_to(
            DockSide::Bottom,
            point(px(10.), px(0.)),
            area(),
            px(0.),
            REM,
        );
        assert_eq!(sizes.get(DockSide::Bottom), px(704.));
    }

    #[test]
    fn keeps_the_minimum_when_the_area_is_too_small() {
        let mut sizes = DockSizes::new(REM);
        let narrow = Bounds::new(point(px(0.), px(0.)), size(px(200.), px(100.)));
        sizes.resize_to(
            DockSide::Right,
            point(px(150.), px(10.)),
            narrow,
            px(0.),
            REM,
        );
        assert_eq!(sizes.get(DockSide::Right), px(160.));
    }
}

//! 左右のペインの幅と下パネルの高さ。
//!
//! 閉じている間も値を残し、開き直すと前の大きさに戻る。

use gpui_kit::{Bounds, Pixels, Point, Rems, rems};

use super::layout::DockSide;

const DEFAULT_SIDE_WIDTH: Rems = rems(18.);
const DEFAULT_BOTTOM_HEIGHT: Rems = rems(16.);
const MIN_SIDE_WIDTH: Rems = rems(10.);
const MIN_BOTTOM_HEIGHT: Rems = rems(6.);
/// ペインを広げても、中央のエディタにはこれだけ残す。
const MIN_CENTER_WIDTH: Rems = rems(10.);
const MIN_CENTER_HEIGHT: Rems = rems(6.);

#[derive(Debug)]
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

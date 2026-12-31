//! タブのドラッグ。タブの列に落とせば並べ替えか移動、中身の端に落とせば、その側に分割を作って移す。
//!
//! 部品の `TabBar::on_reorder` は、タブの列の中の並べ替えしか知らせず、ドラッグしているものの型も
//! 公開していない。中身の上でも受けられるよう、ここで自前のドラッグを付ける。
//!
//! `on_drag_move` は、マウスの下にない要素にも、親から子の順に届く。タブの範囲には、列からはみ出して
//! 隠れた分も入る。そこで、まずタブの列が自分の分割に落ちると決め（[`EditorTabs::tab_strip`]）、
//! その分割のタブだけが、どのタブの左右かを決め直す。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::{
    AppContext as _, Bounds, Context, Div, DragMoveEvent, EntityId, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, px, relative,
};

use super::panes::{PaneId, Side, TabAt};
use super::{EditorTabs, OpenTab};

/// 中身の端から、この割合までに落とすと分割する。
const EDGE: f32 = 0.25;

/// ドラッグしているタブ。マウスの横に名前を出す。
#[derive(Clone)]
struct DraggedTab {
    /// ドラッグを始めた `EditorTabs`。ほかのウィンドウには落とせない。
    owner: EntityId,
    /// ドラッグの間に増減しても見失わないよう、位置でなく名前で覚える。
    key: String,
    label: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .max_w(px(200.))
            .truncate()
            .text_sm()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .opacity(0.8)
            .child(self.label.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DropTarget {
    /// タブの左か、`after` なら右。
    Tab { at: TabAt, after: bool },
    /// 分割 `pane` の中身。`side` があれば、その側に新しい分割を作る。
    Body { pane: PaneId, side: Option<Side> },
}

/// `bounds` の中の `at` に落としたときに、分割を作る側。中ほどなら `None`。
fn side_at(bounds: Bounds<Pixels>, at: Point<Pixels>) -> Option<Side> {
    let x = (at.x - bounds.left()) / bounds.size.width;
    let y = (at.y - bounds.top()) / bounds.size.height;
    [
        (Side::Left, x),
        (Side::Right, 1. - x),
        (Side::Up, y),
        (Side::Down, 1. - y),
    ]
    .into_iter()
    .filter(|(_, distance)| *distance < EDGE)
    .min_by(|(_, a), (_, b)| a.total_cmp(b))
    .map(|(side, _)| side)
}

impl EditorTabs {
    /// `at` のタブを、ドラッグして動かせるようにし、ほかのタブを左右に落とせるようにする。
    pub(super) fn draggable(
        &self,
        tab: Tab,
        at: TabAt,
        key: String,
        label: SharedString,
        cx: &Context<Self>,
    ) -> Tab {
        let dragged = DraggedTab {
            owner: cx.entity_id(),
            key,
            label,
        };
        let this = cx.entity().downgrade();
        tab.on_drag(dragged, move |dragged, _, window, cx| {
            // 押したときに、フォーカスはタブに移っている。クリックと違って前面に出す処理が続かない
            // ので、どこで離しても続けて打てるよう、ここで戻す。
            this.update(cx, |this, cx| this.show_active(true, window, cx))
                .ok();
            cx.new(|_| dragged.clone())
        })
        .on_drag_move(
            cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                let (bounds, position) = (event.bounds, event.event.position);
                let is_in_strip = this.drop_target.is_some_and(|target| {
                        matches!(target, DropTarget::Tab { at: aimed, .. } if aimed.pane == at.pane)
                    });
                if is_in_strip && bounds.contains(&position) {
                    let after = position.x > bounds.center().x;
                    this.aim(DropTarget::Tab { at, after }, cx);
                }
            }),
        )
        .children(self.drop_line(at, false, cx))
    }

    /// ドラッグしているタブが `at` の左か、`after` なら右に落ちるときに、そこに出す線。
    ///
    /// タブの子は名前の範囲に入るので、右の線は、閉じるボタンの並びの側に描く。
    pub(super) fn drop_line(&self, at: TabAt, after: bool, cx: &Context<Self>) -> Option<Div> {
        let is_aimed = self.drop_target == Some(DropTarget::Tab { at, after });
        (is_aimed && cx.has_active_drag()).then(|| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(2.))
                .map(|line| if after { line.right_0() } else { line.left_0() })
                .bg(cx.theme().primary)
        })
    }

    /// 分割 `pane` のタブの列 `bar` に、タブを落とせるようにする。余白に落とすと、最後に並ぶ。
    pub(super) fn tab_strip(
        pane: PaneId,
        len: usize,
        bar: TabBar,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let last = TabAt {
            pane,
            ix: len.saturating_sub(1),
        };
        div()
            .flex_none()
            .w_full()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                    if event.bounds.contains(&event.event.position) {
                        let end = DropTarget::Tab {
                            at: last,
                            after: true,
                        };
                        this.aim(end, cx);
                    } else {
                        this.leave(
                            |target| matches!(target, DropTarget::Tab { at, .. } if at.pane == pane),
                            cx,
                        );
                    }
                }),
            )
            .on_drop(cx.listener(Self::drop_tab))
            .child(bar)
    }

    /// ドラッグの間だけ分割 `pane` の中身に重ねて、タブを受けるところ。落ちる範囲に色を付ける。
    pub(super) fn render_drop_zone(
        &self,
        pane: PaneId,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !cx.has_active_drag() {
            return None;
        }
        let side = match self.drop_target {
            Some(DropTarget::Body { pane: aimed, side }) if aimed == pane => Some(side),
            _ => None,
        };
        let shade = side.map(|side| {
            let half = relative(0.5);
            div()
                .absolute()
                .map(|shade| match side {
                    None => shade.inset_0(),
                    Some(Side::Left) => shade.left_0().top_0().h_full().w(half),
                    Some(Side::Right) => shade.right_0().top_0().h_full().w(half),
                    Some(Side::Up) => shade.left_0().top_0().w_full().h(half),
                    Some(Side::Down) => shade.left_0().bottom_0().w_full().h(half),
                })
                .bg(cx.theme().drop_target)
        });
        Some(
            div()
                .id(("pane-drop", pane.number()))
                .test_support()
                .absolute()
                .inset_0()
                .on_drag_move(
                    cx.listener(move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                        let (bounds, position) = (event.bounds, event.event.position);
                        let is_mine = |target: DropTarget| {
                            matches!(target, DropTarget::Body { pane: aimed, .. } if aimed == pane)
                        };
                        if !bounds.contains(&position) {
                            this.leave(is_mine, cx);
                            return;
                        }
                        let side = side_at(bounds, position);
                        let from = this.dragged_from(event.drag(cx), cx);
                        // 落としても何も変わらない所では、色を付けない。
                        let changes = from.is_some_and(|from| match side {
                            Some(_) => this.tabs.can_split_off(from, pane),
                            None => from.pane != pane,
                        });
                        if changes {
                            this.aim(DropTarget::Body { pane, side }, cx);
                        } else {
                            this.leave(is_mine, cx);
                        }
                    }),
                )
                .on_drop(cx.listener(Self::drop_tab))
                .children(shade),
        )
    }

    fn aim(&mut self, target: DropTarget, cx: &mut Context<Self>) {
        if self.drop_target != Some(target) {
            self.drop_target = Some(target);
            cx.notify();
        }
    }

    /// 行き先が `is_mine` を満たすなら、行き先をなくす。
    fn leave(&mut self, is_mine: impl Fn(DropTarget) -> bool, cx: &mut Context<Self>) {
        if self
            .drop_target
            .take_if(|target| is_mine(*target))
            .is_some()
        {
            cx.notify();
        }
    }

    /// ドラッグしているタブの、いまの場所。閉じられたか、ほかのウィンドウのものなら `None`。
    fn dragged_from(&self, dragged: &DraggedTab, cx: &Context<Self>) -> Option<TabAt> {
        if dragged.owner != cx.entity_id() {
            return None;
        }
        self.position_of_key(&dragged.key, cx)
    }

    /// [`OpenTab::key`] が `key` のタブの場所。
    pub(super) fn position_of_key(&self, key: &str, cx: &Context<Self>) -> Option<TabAt> {
        self.tabs.position(|tab: &OpenTab| tab.key(cx) == key)
    }

    fn drop_tab(&mut self, dragged: &DraggedTab, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.drop_target.take();
        let (Some(from), Some(target)) = (self.dragged_from(dragged, cx), target) else {
            return;
        };
        match target {
            DropTarget::Tab { at, after } => {
                let to = at.ix + usize::from(after);
                if from.pane == at.pane {
                    self.keep_at(from, cx);
                    // 動かすタブを抜くと、その右は 1 つ詰まる。
                    let to = if to > from.ix { to - 1 } else { to };
                    self.tabs.reorder(at.pane, from.ix, to);
                    cx.notify();
                } else {
                    self.move_tab(from, at.pane, Some(to), window, cx);
                }
            }
            DropTarget::Body { pane, side: None } => self.move_tab(from, pane, None, window, cx),
            DropTarget::Body {
                pane,
                side: Some(side),
            } => {
                self.keep_at(from, cx);
                if self.tabs.split_off(from, pane, side) {
                    self.show_active(true, window, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::{Side, side_at};

    #[test]
    fn the_nearest_edge_is_split_and_the_middle_is_not() {
        let bounds = Bounds::new(point(px(100.), px(50.)), size(px(400.), px(200.)));
        for (x, y, expected) in [
            (110., 150., Some(Side::Left)),
            (490., 150., Some(Side::Right)),
            (300., 60., Some(Side::Up)),
            (300., 240., Some(Side::Down)),
            (300., 150., None),
            // 角では、割合の近いほうにする。
            (110., 70., Some(Side::Left)),
            (180., 55., Some(Side::Up)),
        ] {
            assert_eq!(side_at(bounds, point(px(x), px(y))), expected, "{x} {y}");
        }
    }
}

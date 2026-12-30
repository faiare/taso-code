//! エディタの分割の操作と、描画。形とタブの並びは [`Panes`](super::panes::Panes) が持つ。
//!
//! 開く・閉じる・移動などは、最後に使った分割に効く。どの分割を使っているかは、マウスのボタンと
//! フォーカスで決める。分割していない間は、見張りも、余分な要素も持たない。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::{
    AnyElement, AppContext as _, Context, DragMoveEvent, Empty, FocusHandle, InteractiveElement,
    IntoElement, ParentElement as _, Pixels, Render, Styled, Subscription, TestSupportExt as _,
    Window, div, prelude::FluentBuilder as _, px, relative,
};

use super::panes::{Direction, PaneId, Shape, Split, SplitId, TabAt};
use super::{EditorTabs, SplitDown, SplitRight};

/// 境界を動かすときに、分割のそれぞれに残す大きさ。
const MIN_PANE: Pixels = px(120.);

/// 1 つの分割のフォーカス。
pub(super) struct PaneFocus {
    pane: PaneId,
    /// 分割の全体。画像やタブのない分割では、ここがフォーカスを受ける。
    handle: FocusHandle,
    _entered: Subscription,
}

/// 分割の境界のドラッグ。ドラッグ中に描くものはない。
#[derive(Clone)]
struct ResizePane(SplitId);

impl Render for ResizePane {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl EditorTabs {
    /// 分割の増減に、フォーカスの見張りを合わせる。
    pub(super) fn watch_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_split() {
            self.pane_focus.clear();
            self.pressed_pane = None;
            return;
        }
        let tabs = &self.tabs;
        self.pane_focus.retain(|focus| tabs.has_pane(focus.pane));
        for pane in tabs.pane_ids() {
            if self.pane_focus.iter().any(|focus| focus.pane == pane) {
                continue;
            }
            let handle = cx.focus_handle();
            let entered = cx.on_focus_in(&handle, window, move |this, _, cx| {
                this.use_pane(pane, cx);
            });
            self.pane_focus.push(PaneFocus {
                pane,
                handle,
                _entered: entered,
            });
        }
    }

    /// 中身がフォーカスを受けないとき（画像・読んでいる途中・タブがない）に、代わりに受けるところ。
    pub(super) fn blank_focus(&self) -> &FocusHandle {
        self.focus_of(self.tabs.active_pane())
            .unwrap_or(&self.focus_handle)
    }

    /// 分割していなければ `None`。
    fn focus_of(&self, pane: PaneId) -> Option<&FocusHandle> {
        let focus = self.pane_focus.iter().find(|focus| focus.pane == pane)?;
        Some(&focus.handle)
    }

    /// これからの操作を `pane` に効かせる。
    fn use_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if self.tabs.activate_pane(pane) {
            self.note_recent(cx);
            cx.notify();
        }
    }

    pub(super) fn split_right(
        &mut self,
        _: &SplitRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(Direction::Right, window, cx);
    }

    pub(super) fn split_down(
        &mut self,
        _: &SplitDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split(Direction::Down, window, cx);
    }

    /// 最後に使った分割を分け、前面のタブを新しいほうに移す（タブが 1 つなら、新しいほうは空にする）。
    fn split(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        self.keep_active(cx);
        if self.tabs.split(direction) {
            self.show_active(true, window, cx);
        }
    }

    /// `step` だけ次（負なら前）の分割に移る。
    pub(super) fn focus_split(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.tabs.neighbour(step)
            && self.tabs.activate_pane(pane)
        {
            self.show_active(true, window, cx);
        }
    }

    /// 前面のタブを、次の分割に移す。
    pub(super) fn move_to_next_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(from), Some(to)) = (self.tabs.active(), self.tabs.neighbour(1)) {
            self.move_tab(from, to, None, window, cx);
        }
    }

    fn move_tab(
        &mut self,
        from: TabAt,
        to: PaneId,
        ix: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keep_at(from, cx);
        if self.tabs.move_tab(from, to, ix) {
            self.show_active(true, window, cx);
        }
    }

    /// タブの列 `pane` にタブを落とした。`from` と `to` は、部品の [`TabBar::on_reorder`] の答え。
    ///
    /// 部品は、ほかの列から落とされても、元の列での番号だけを、同じ列の中の並べ替えとして知らせる。
    /// ドラッグは押した所から始まるので、最後に押した分割から来たものとして扱う。
    ///
    /// [`TabBar::on_reorder`]: gpui_kit::component::tab::TabBar::on_reorder
    pub(super) fn drop_tab(
        &mut self,
        pane: PaneId,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = self.pressed_pane.filter(|source| *source != pane);
        if let Some(source) = source {
            let from = TabAt {
                pane: source,
                ix: from,
            };
            // `to` は、`from` を抜いて詰めた後の位置で届く。ほかの列では詰まらないので戻す。
            let ix = if to > from.ix { to + 1 } else { to };
            self.move_tab(from, pane, Some(ix), window, cx);
        } else {
            self.keep_at(TabAt { pane, ix: from }, cx);
            self.tabs.reorder(pane, from, to);
            cx.notify();
        }
    }

    /// 最後に使った分割にタブがなければ、その分割を閉じる。
    pub(super) fn close_empty_split(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let closed = self.tabs.close_pane(self.tabs.active_pane());
        if closed {
            self.show_active(true, window, cx);
        }
        closed
    }

    /// 見えているタブのうち、まだ読んでいないファイルを読む。
    pub(super) fn load_fronts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let fronts: Vec<TabAt> = self.tabs.fronts().collect();
        for at in fronts {
            self.load_unloaded(at, window, cx);
        }
    }

    pub(super) fn render_shape(&self, shape: &Shape, cx: &Context<Self>) -> AnyElement {
        match shape {
            Shape::Pane(pane) => self.render_split_pane(*pane, cx),
            Shape::Split(split) => self.render_split(split, cx),
        }
    }

    fn render_split(&self, split: &Split, cx: &Context<Self>) -> AnyElement {
        let id = split.id;
        let is_row = split.direction == Direction::Right;
        // 保存した値は、手で書き換えられていることがある。
        let ratio = relative(split.ratio.clamp(0.02, 0.98));
        div()
            .size_full()
            .flex()
            .when(!is_row, Styled::flex_col)
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<ResizePane>, _, cx| {
                    // ドラッグは、入れ子になったすべての境界に届く。
                    if event.drag(cx).0 == id {
                        this.resize_pane(id, is_row, event, cx);
                    }
                }),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .map(|this| {
                        if is_row {
                            this.h_full().w(ratio)
                        } else {
                            this.w_full().h(ratio)
                        }
                    })
                    .overflow_hidden()
                    .child(self.render_shape(&split.first, cx))
                    .child(
                        resize_handle(("resize-pane", id.number()), split.direction.axis())
                            .inside(HandleEdge::Trailing)
                            .on_drag(ResizePane(id), |drag, _, _, cx| cx.new(|_| drag.clone())),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.render_shape(&split.second, cx)),
            )
            .into_any_element()
    }

    fn resize_pane(
        &mut self,
        id: SplitId,
        is_row: bool,
        event: &DragMoveEvent<ResizePane>,
        cx: &mut Context<Self>,
    ) {
        let (bounds, at) = (event.bounds, event.event.position);
        let (length, offset) = if is_row {
            (bounds.size.width, at.x - bounds.left())
        } else {
            (bounds.size.height, at.y - bounds.top())
        };
        if length > px(0.)
            && self
                .tabs
                .resize(id, offset / length, MIN_PANE.as_f32(), length.as_f32())
        {
            cx.notify();
        }
    }

    /// 分けたうちの 1 つ。
    fn render_split_pane(&self, pane: PaneId, cx: &Context<Self>) -> AnyElement {
        let element = div()
            .id(("editor-pane", pane.number()))
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .text_color(cx.theme().foreground)
            .when_some(self.focus_of(pane), InteractiveElement::track_focus)
            // フォーカスの知らせは次に描いた後に届く。押した所での操作（定義へ移動など）が、前の
            // 分割に効かないよう、先に替える。
            .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                this.pressed_pane = Some(pane);
                this.use_pane(pane, cx);
            }));
        self.render_pane(element, pane, cx).into_any_element()
    }
}

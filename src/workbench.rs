//! `JetBrains` 系 IDE に倣った画面の骨組み。
//!
//! 左右の縦長のアイコンストリップに挟まれて、左・中央（エディタ）・右の 3 ペインと、
//! その下に下パネルを置く。左右のペインと下パネルにはツールウィンドウを 1 つずつ開ける。
//! ストリップのアイコンはクリックで開閉し、ドラッグで別の辺へ移せる。
//! 左ストリップの上半分が左ペイン、下半分が下パネル、右ストリップが右ペインに対応する。

mod dock_sizes;
mod layout;
mod tool_window;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::{
    ActiveTheme as _, Placement, Selectable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Axis, Context, DragMoveEvent, Empty, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};

use dock_sizes::DockSizes;
use layout::{DockSide, ToolWindowLayout};
use tool_window::ToolWindow;

pub struct Workbench {
    layout: ToolWindowLayout,
    sizes: DockSizes,
}

impl Workbench {
    pub fn new(window: &mut Window) -> Self {
        let mut layout = ToolWindowLayout::new(ToolWindow::DEFAULT_PLACEMENT);
        layout.toggle(ToolWindow::Project);
        layout.toggle(ToolWindow::Terminal);
        Self {
            layout,
            sizes: DockSizes::new(window.rem_size()),
        }
    }

    fn render_strip(
        &self,
        id: &'static str,
        zones: &[DockSide],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        v_flex().id(id).h_full().flex_none().p_1().children(
            zones
                .iter()
                .enumerate()
                .map(|(ix, side)| self.render_strip_zone(*side, ix > 0, cx)),
        )
    }

    /// ストリップのうち、ドロップすると `side` に置かれる区画。
    fn render_strip_zone(
        &self,
        side: DockSide,
        align_end: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id(side.key())
            .flex_1()
            .gap_1()
            .rounded_md()
            .when(align_end, gpui_kit::Styled::justify_end)
            .drag_over::<DraggedToolWindow>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedToolWindow, _, cx| {
                    this.layout.move_tool(dragged.0, side, None);
                    cx.notify();
                }),
            )
            .children(
                self.layout
                    .tools(side)
                    .map(|tool| self.render_tool_button(tool, side, cx)),
            )
            .into_any_element()
    }

    fn render_tool_button(
        &self,
        tool: ToolWindow,
        side: DockSide,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.layout.is_open(tool);
        let tooltip_placement = if side == DockSide::Right {
            Placement::Left
        } else {
            Placement::Right
        };
        // ドラッグはボタンを包む要素が受け持つ。ドロップすると、このアイコンの直前に並ぶ。
        div()
            .id(tool.key())
            .rounded_md()
            .border_t_2()
            .border_color(gpui_kit::transparent_black())
            .on_drag(DraggedToolWindow(tool), |dragged, _, _, cx| {
                cx.new(|_| dragged.clone())
            })
            .drag_over::<DraggedToolWindow>(|style, _, _, cx| {
                style.border_color(cx.theme().drag_border)
            })
            .on_drop(
                cx.listener(move |this, dragged: &DraggedToolWindow, _, cx| {
                    this.layout.move_tool(dragged.0, side, Some(tool));
                    cx.notify();
                }),
            )
            .child(
                Button::new("toggle")
                    .ghost()
                    .icon(tool.icon())
                    .selected(open)
                    .toggled(open)
                    .tooltip(tool.title())
                    .tooltip_placement(tooltip_placement)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.layout.toggle(tool);
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    /// `side` で開いているツールウィンドウを、境界をドラッグして大きさを変えられる枠に入れて描く。
    /// 閉じていれば `None`。
    fn render_dock(&self, side: DockSide, cx: &Context<Self>) -> Option<AnyElement> {
        let tool = self.layout.open_tool(side)?;
        let extent = self.sizes.get(side);
        // 境界は中央のエディタに接する辺。
        let (axis, edge, handle_id) = match side {
            DockSide::Left => (Axis::Horizontal, HandleEdge::Trailing, "resize-left"),
            DockSide::Right => (Axis::Horizontal, HandleEdge::Leading, "resize-right"),
            DockSide::Bottom => (Axis::Vertical, HandleEdge::Leading, "resize-bottom"),
        };
        Some(
            v_flex()
                .flex_none()
                .relative()
                .overflow_hidden()
                .map(|dock| match side {
                    DockSide::Bottom => dock.w_full().h(extent),
                    DockSide::Left | DockSide::Right => dock.h_full().w(extent),
                })
                .child(
                    h_flex()
                        .h_8()
                        .flex_none()
                        .px_3()
                        .text_sm()
                        .font_semibold()
                        .child(tool.title()),
                )
                .child(div().flex_1().min_h_0().child(tool.render_content(cx)))
                .child(
                    resize_handle(handle_id, axis)
                        .inside(edge)
                        .on_drag(ResizeDock(side), |drag, _, _, cx| cx.new(|_| drag.clone())),
                )
                .into_any_element(),
        )
    }

    /// 開いていれば `side` のペインの幅、閉じていれば 0。
    fn open_width(&self, side: DockSide) -> Pixels {
        if self.layout.open_tool(side).is_some() {
            self.sizes.get(side)
        } else {
            px(0.)
        }
    }

    fn resize_dock(
        &mut self,
        event: &DragMoveEvent<ResizeDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = event.drag(cx).0;
        let opposite = match side {
            DockSide::Left => self.open_width(DockSide::Right),
            DockSide::Right => self.open_width(DockSide::Left),
            DockSide::Bottom => px(0.),
        };
        self.sizes.resize_to(
            side,
            event.event.position,
            event.bounds,
            opposite,
            window.rem_size(),
        );
        cx.notify();
    }

    fn render_editor(cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("開いているファイルはありません")
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // ストリップに挟まれた領域。ペインの大きさはこの領域の端からポインタまでの距離で決まる。
        let dock_area = v_flex()
            .id("dock-area")
            .flex_1()
            .min_w_0()
            .h_full()
            .on_drag_move(cx.listener(Self::resize_dock))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(self.render_dock(DockSide::Left, cx))
                    .child(Self::render_editor(cx))
                    .children(self.render_dock(DockSide::Right, cx)),
            )
            .children(self.render_dock(DockSide::Bottom, cx));

        h_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .h_full()
                    .flex_none()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .child(self.render_strip(
                        "left-strip",
                        &[DockSide::Left, DockSide::Bottom],
                        cx,
                    )),
            )
            .child(dock_area)
            .child(
                div()
                    .h_full()
                    .flex_none()
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(self.render_strip("right-strip", &[DockSide::Right], cx)),
            )
    }
}

/// ペインの境界のドラッグ。ドラッグ中に描くものはない。
#[derive(Clone)]
struct ResizeDock(DockSide);

impl Render for ResizeDock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// ドラッグ中のツールウィンドウ。ドラッグ中はポインタに付いてアイコンを描く。
#[derive(Clone)]
struct DraggedToolWindow(ToolWindow);

impl Render for DraggedToolWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_1p5()
            .rounded_md()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .text_color(cx.theme().popover_foreground)
            .child(self.0.icon())
    }
}

//! `JetBrains` 系 IDE に倣った画面の骨組み。
//!
//! 左右の縦長のアイコンストリップに挟まれて、左・中央（エディタ）・右の 3 ペインと、
//! その下に下パネルを置く。左右のペインと下パネルにはツールウィンドウを 1 つずつ開ける。
//! ストリップのアイコンはクリックで開閉し、ドラッグで別の辺へ移せる。
//! 左ストリップの上半分が左ペイン、下半分が下パネル、右ストリップが右ペインに対応する。

mod layout;
mod tool_window;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::{
    ActiveTheme as _, Placement, Selectable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};

use layout::{DockSide, ToolWindowLayout};
use tool_window::ToolWindow;

pub struct Workbench {
    layout: ToolWindowLayout,
    /// 左・中央・右の 3 ペインの幅。
    columns: Entity<ResizableState>,
    /// 3 ペインと下パネルの高さ。
    rows: Entity<ResizableState>,
}

impl Workbench {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut layout = ToolWindowLayout::new(ToolWindow::DEFAULT_PLACEMENT);
        layout.toggle(ToolWindow::Project);
        layout.toggle(ToolWindow::Terminal);
        Self {
            layout,
            columns: cx.new(|_| ResizableState::default()),
            rows: cx.new(|_| ResizableState::default()),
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

    /// `side` で開いているツールウィンドウ。閉じていれば `None`。
    fn render_dock(&self, side: DockSide, cx: &Context<Self>) -> Option<AnyElement> {
        let tool = self.layout.open_tool(side)?;
        Some(
            v_flex()
                .size_full()
                .min_w_0()
                .min_h_0()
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
                .into_any_element(),
        )
    }

    fn render_editor(cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child("開いているファイルはありません")
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem_size = window.rem_size();
        let side_width = rems(18.).to_pixels(rem_size);
        let side_range = rems(10.).to_pixels(rem_size)..rems(40.).to_pixels(rem_size);
        let bottom_height = rems(16.).to_pixels(rem_size);
        let bottom_range = rems(6.).to_pixels(rem_size)..rems(60.).to_pixels(rem_size);

        let left = self.render_dock(DockSide::Left, cx);
        let right = self.render_dock(DockSide::Right, cx);
        let bottom = self.render_dock(DockSide::Bottom, cx);

        let columns = h_resizable("columns")
            .with_state(&self.columns)
            .child(
                resizable_panel()
                    .size(side_width)
                    .size_range(side_range.clone())
                    .fixed()
                    .visible(left.is_some())
                    .children(left),
            )
            .child(resizable_panel().child(Self::render_editor(cx)))
            .child(
                resizable_panel()
                    .size(side_width)
                    .size_range(side_range)
                    .fixed()
                    .visible(right.is_some())
                    .children(right),
            );

        let rows = v_resizable("rows")
            .with_state(&self.rows)
            .child(resizable_panel().child(columns))
            .child(
                resizable_panel()
                    .size(bottom_height)
                    .size_range(bottom_range)
                    .fixed()
                    .visible(bottom.is_some())
                    .children(bottom),
            );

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
            .child(div().flex_1().min_w_0().h_full().child(rows))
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

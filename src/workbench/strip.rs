//! ツールウィンドウのアイコンを並べる、左右の細い列（ストリップ）。
//!
//! アイコンは、エディタでの入力やスクロールのたびに `Workbench` と一緒に描き直すと重い。別の
//! ビューにして、配置が変わらない間は前のフレームの描画を使い回す。
//!
//! アイコンは、右クリックのメニューで隠したり、ほかの辺へ移したりできる。隠したものは、どの辺のものも
//! 左の列の「…」に入り、選ぶと元の位置に戻る。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Placement, Selectable as _, v_flex};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, StyleRefinement, Styled as _,
    Subscription, WeakEntity, Window, div, prelude::FluentBuilder as _,
};

use super::Workbench;
use super::layout::{DockSide, ToolWindowLayout};
use super::tool_window::ToolWindow;
use crate::localization::tr;

pub struct ToolStrip {
    id: &'static str,
    /// 上から順に、ドロップすると置かれる辺。
    zones: &'static [DockSide],
    workbench: WeakEntity<Workbench>,
    /// 最後に描いた配置。
    layout: ToolWindowLayout,
    _workbench_changes: Subscription,
}

impl ToolStrip {
    /// `layout` は、作っている途中で読めない `workbench` の、今の配置。
    fn new(
        id: &'static str,
        zones: &'static [DockSide],
        layout: ToolWindowLayout,
        workbench: &Entity<Workbench>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            id,
            zones,
            workbench: workbench.downgrade(),
            layout,
            _workbench_changes: cx.observe(workbench, |this, workbench, cx| {
                if this.layout != workbench.read(cx).layout {
                    cx.notify();
                }
            }),
        }
    }

    /// 左（下パネルのアイコンも並べる）と右の列。
    pub fn both(layout: &ToolWindowLayout, cx: &mut Context<Workbench>) -> [Entity<Self>; 2] {
        let workbench = cx.entity();
        [
            ("left-strip", &[DockSide::Left, DockSide::Bottom][..]),
            ("right-strip", &[DockSide::Right][..]),
        ]
        .map(|(id, zones)| cx.new(|cx| Self::new(id, zones, layout.clone(), &workbench, cx)))
    }

    /// 変わらない間は前の描画を使い回す要素。大きさは中身からは決まらないので、ここで決める。
    pub fn element(strip: &Entity<Self>) -> AnyElement {
        strip
            .clone()
            .cached(StyleRefinement::default().h_full().w_10().flex_none())
            .into_any_element()
    }

    /// ドロップすると `side` に置かれる区画。
    fn render_zone(&self, side: DockSide, align_end: bool, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .id(side.key())
            .flex_1()
            .gap_1()
            .rounded_md()
            .when(align_end, gpui_kit::Styled::justify_end)
            .drag_over::<DraggedToolWindow>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(
                cx.listener(move |this, dragged: &DraggedToolWindow, _, cx| {
                    this.move_tool(dragged.0, side, None, cx);
                }),
            )
            .children(
                self.layout
                    .tools(side)
                    .map(|tool| self.render_button(tool, side, cx)),
            )
            .when(side == DockSide::Left, |zone| {
                zone.children(self.render_hidden_tools(cx))
            })
            .into_any_element()
    }

    fn render_button(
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
                    this.move_tool(dragged.0, side, Some(tool), cx);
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.workbench
                            .update(cx, |workbench, cx| workbench.toggle_tool(tool, window, cx))
                            .ok();
                    })),
            )
            .context_menu({
                let this = cx.entity().downgrade();
                move |menu, _, _| tool_menu(menu, &this, tool, side)
            })
            .into_any_element()
    }

    /// 隠したツールウィンドウを入れる「…」。隠したものがなければ出さない。
    fn render_hidden_tools(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let tools: Vec<_> = self.layout.hidden_tools().collect();
        if tools.is_empty() {
            return None;
        }
        let this = cx.entity().downgrade();
        Some(
            Button::new("hidden-tools")
                .ghost()
                .icon(IconName::Ellipsis)
                .tooltip(tr!(
                    "非表示のツールウィンドウ",
                    "Hidden tool windows",
                    "숨긴 도구 창"
                ))
                .tooltip_placement(Placement::Right)
                .dropdown_menu(move |menu, _, _| {
                    tools.iter().fold(menu, |menu, &tool| {
                        let this = this.clone();
                        menu.item(PopupMenuItem::new(tool.title()).icon(tool.icon()).on_click(
                            move |_, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.change_layout(cx, |layout| layout.unhide(tool));
                                })
                                .ok();
                            },
                        ))
                    })
                })
                .into_any_element(),
        )
    }

    /// `tool` を `side` の `before` の前（なければ末尾）に移す。
    fn move_tool(
        &self,
        tool: ToolWindow,
        side: DockSide,
        before: Option<ToolWindow>,
        cx: &mut Context<Self>,
    ) {
        self.change_layout(cx, |layout| layout.move_tool(tool, side, before));
    }

    fn change_layout(&self, cx: &mut Context<Self>, change: impl FnOnce(&mut ToolWindowLayout)) {
        self.workbench
            .update(cx, |workbench, cx| {
                change(&mut workbench.layout);
                cx.notify();
            })
            .ok();
    }
}

/// `side` にある `tool` のアイコンの、右クリックのメニュー。
fn tool_menu(
    menu: PopupMenu,
    strip: &WeakEntity<ToolStrip>,
    tool: ToolWindow,
    side: DockSide,
) -> PopupMenu {
    let hide = {
        let strip = strip.clone();
        PopupMenuItem::new(tr!("非表示", "Hide", "숨기기")).on_click(move |_, _, cx| {
            strip
                .update(cx, |strip, cx| {
                    strip.change_layout(cx, |layout| layout.hide(tool));
                })
                .ok();
        })
    };
    DockSide::ALL
        .into_iter()
        .fold(menu.item(hide).separator(), |menu, to| {
            let (label, icon) = match to {
                DockSide::Left => (
                    tr!("左へ移動", "Move to left", "왼쪽으로 이동"),
                    IconName::PanelLeft,
                ),
                DockSide::Right => (
                    tr!("右へ移動", "Move to right", "오른쪽으로 이동"),
                    IconName::PanelRight,
                ),
                DockSide::Bottom => (
                    tr!("下へ移動", "Move to bottom", "아래로 이동"),
                    IconName::PanelBottom,
                ),
            };
            let strip = strip.clone();
            menu.item(
                PopupMenuItem::new(label)
                    .icon(icon)
                    .disabled(to == side)
                    .on_click(move |_, _, cx| {
                        strip
                            .update(cx, |strip, cx| strip.move_tool(tool, to, None, cx))
                            .ok();
                    }),
            )
        })
}

impl Render for ToolStrip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(workbench) = self.workbench.upgrade() {
            self.layout = workbench.read(cx).layout.clone();
        }
        v_flex().id(self.id).size_full().p_1().children(
            self.zones
                .iter()
                .enumerate()
                .map(|(ix, side)| self.render_zone(*side, ix > 0, cx)),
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

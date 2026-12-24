//! 実行の構成を選んで動かす、タイトルバーの右のボタンとキー。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex,
};
use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Subscription, Window, div, px,
};

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::run_configurations::{
    RunConfiguration, RunConfigurationId, RunConfigurationStore, RunConfigurations, dialog,
};
use crate::run_tabs::{RunTabs, RunTabsEvent};
use crate::terminal::Program;
use crate::windows::{EditRunConfigurations, RunConfigured, StopRunning};

impl Workbench {
    /// 実行のツールウィンドウと、その変化を受ける購読を作る。
    pub(super) fn new_run_tabs(
        shell: Program,
        root: PathBuf,
        trusted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<RunTabs>, [Subscription; 3]) {
        let run = cx.new(|cx| RunTabs::new(shell, root, trusted, cx));
        let subscriptions = [
            cx.subscribe_in(&run, window, Self::run_tabs_event),
            // タイトルバーの実行・停止のボタンを描き直す。
            cx.observe(&run, |_, _, cx| cx.notify()),
            Self::show_notices(&run, window, cx),
        ];
        (run, subscriptions)
    }

    /// 実行のアクションを `element` で受ける。
    pub(super) fn on_run_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(Self::run_configured))
            .on_action(cx.listener(Self::stop_running))
            .on_action(cx.listener(Self::edit_run_configurations))
    }

    fn run_configurations(&self, cx: &Context<Self>) -> RunConfigurations {
        RunConfigurationStore::get(&self.root, cx)
            .cloned()
            .unwrap_or_default()
    }

    fn selected_configuration(&self, cx: &Context<Self>) -> Option<RunConfiguration> {
        RunConfigurationStore::get(&self.root, cx)?
            .selected()
            .cloned()
    }

    /// ⌃R。選んでいる構成を実行する。構成がなければ、足すダイアログを開く。
    fn run_configured(&mut self, _: &RunConfigured, window: &mut Window, cx: &mut Context<Self>) {
        let Some(configuration) = self.selected_configuration(cx) else {
            self.edit_run_configurations(&EditRunConfigurations, window, cx);
            return;
        };
        let shown = self
            .run
            .update(cx, |run, cx| run.run(configuration, window, cx));
        // 続けて書けるよう、フォーカスは移さない。
        if shown && !self.layout.is_open(ToolWindow::Run) {
            self.toggle_tool(ToolWindow::Run, window, cx);
        }
    }

    /// ⌘F2。選んでいる構成のコマンドを止める。
    fn stop_running(&mut self, _: &StopRunning, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(configuration) = self.selected_configuration(cx) {
            self.run
                .update(cx, |run, cx| run.stop(configuration.id, window, cx));
        }
    }

    /// 構成を編集するダイアログを開く。
    fn edit_run_configurations(
        &mut self,
        _: &EditRunConfigurations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        dialog::open(
            &self.run_configurations(cx),
            move |configurations, _, cx| {
                this.update(cx, |this, cx| {
                    RunConfigurationStore::record(this.root.clone(), configurations, cx);
                    cx.notify();
                })
                .ok();
            },
            window,
            cx,
        );
    }

    fn select_configuration(&mut self, id: RunConfigurationId, cx: &mut Context<Self>) {
        let mut configurations = self.run_configurations(cx);
        configurations.select(id);
        RunConfigurationStore::record(self.root.clone(), configurations, cx);
        cx.notify();
    }

    fn run_tabs_event(
        &mut self,
        _: &Entity<RunTabs>,
        event: &RunTabsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RunTabsEvent::Emptied => {
                if self.layout.is_open(ToolWindow::Run) {
                    self.toggle_tool(ToolWindow::Run, window, cx);
                }
            }
        }
    }

    /// タイトルバーの右の、構成を選ぶボタンと、実行・停止のボタン。
    pub(super) fn render_run_controls(&self, cx: &Context<Self>) -> impl IntoElement {
        let controls = h_flex().flex_none().gap_1().pr_2();
        let Some(selected) = self.selected_configuration(cx) else {
            return controls.child(
                Button::new("add-first-run-configuration")
                    .ghost()
                    .small()
                    .icon(IconName::Plus)
                    .label("実行の構成を追加…")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.edit_run_configurations(&EditRunConfigurations, window, cx);
                    })),
            );
        };
        let running = self.run.read(cx).is_running(selected.id, cx);
        let run_tooltip = match (self.trusted, running) {
            (false, _) => "制限モードでは実行できません",
            (true, true) => "止めてから、もう一度実行",
            (true, false) => "実行",
        };
        controls
            .child(self.render_configuration_menu(&selected, cx))
            .child(
                Button::new("run-selected")
                    .ghost()
                    .small()
                    .icon(if running {
                        Icon::new(IconName::RotateCw)
                    } else {
                        Icon::new(IconName::Play)
                    }
                    .text_color(if self.trusted {
                        cx.theme().success
                    } else {
                        cx.theme().muted_foreground
                    }))
                    .tooltip_with_action(run_tooltip, &RunConfigured, Some(super::CONTEXT))
                    // 制限モードでも押せるようにし、押したら理由を知らせる。
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_configured(&RunConfigured, window, cx);
                    })),
            )
            .child(
                Button::new("stop-selected")
                    .ghost()
                    .small()
                    .icon(IconName::Square)
                    .tooltip_with_action("停止", &StopRunning, Some(super::CONTEXT))
                    .disabled(!running)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.stop_running(&StopRunning, window, cx);
                    })),
            )
    }

    fn render_configuration_menu(
        &self,
        selected: &RunConfiguration,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let selected_id = selected.id;
        let items: Vec<(RunConfigurationId, SharedString)> = self
            .run_configurations(cx)
            .iter()
            .map(|item| (item.id, item.name.clone().into()))
            .collect();
        let name = SharedString::from(selected.name.clone());
        Button::new("run-configurations")
            .ghost()
            .small()
            .accessibility_label(name.clone())
            .child(div().max_w(px(200.)).truncate().child(name))
            .dropdown_caret(true)
            .tooltip("実行の構成")
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.scrollable(true).max_h(px(560.));
                for (id, name) in &items {
                    let (id, this) = (*id, this.clone());
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(id == selected_id)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| this.select_configuration(id, cx))
                                    .ok();
                            }),
                    );
                }
                let this = this.clone();
                menu.separator()
                    .item(
                        PopupMenuItem::new("構成を編集…").on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| {
                                this.edit_run_configurations(&EditRunConfigurations, window, cx);
                            })
                            .ok();
                        }),
                    )
            })
    }
}

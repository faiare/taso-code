//! 実行の構成を選んで動かす、タイトルバーの右のボタンとキー。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex,
};
use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, Subscription, Task, WeakEntity, Window, div, px,
};

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::localization::tr;
use crate::notifications::Notice;
use crate::run_configurations::detection::{self, Candidate, Detected};
use crate::run_configurations::{
    RunConfiguration, RunConfigurationId, RunConfigurationStore, RunConfigurations, dialog,
};
use crate::run_tabs::{RunTabs, RunTabsEvent};
use crate::terminal::Program;
use crate::windows::{EditRunConfigurations, RunConfigured, StopRunning};

/// 構成を選ぶメニューに出す、見つけたコマンドの数の上限。残りは、構成のダイアログで選べる。
const MAX_FOUND: usize = 10;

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

    pub(super) fn selected_configuration(&self, cx: &Context<Self>) -> Option<RunConfiguration> {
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
        if configuration.debug.is_some() {
            self.show_notice(
                Notice::warning(tr!(
                    "この構成はデバッグ専用です。虫のボタンで始めてください。",
                    "This configuration is for debugging only. Start it with the bug button.",
                    "이 구성은 디버그 전용입니다. 벌레 버튼으로 시작하세요."
                )),
                window,
                cx,
            );
            return;
        }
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
            self.debugging
                .debugger
                .update(cx, |debugger, cx| debugger.stop(configuration.id, cx));
        }
    }

    /// プロジェクトの中から、構成にできるコマンドを探す。
    fn detect_commands(&self, cx: &mut Context<Self>) -> Task<Detected> {
        let excluded = self
            .exclusions
            .update(cx, |exclusions, cx| exclusions.settled(cx));
        let root = self.root.clone();
        cx.background_spawn(async move { detection::detect(&root, &excluded.await) })
    }

    /// 見つけたコマンドを構成に足して選び、実行する。
    fn run_candidate(
        &mut self,
        candidate: &Candidate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut configurations = self.run_configurations(cx);
        configurations.add(candidate);
        RunConfigurationStore::record(self.root.clone(), configurations, cx);
        cx.notify();
        self.run_configured(&RunConfigured, window, cx);
    }

    /// 構成を編集するダイアログを開く。
    pub(super) fn edit_run_configurations(
        &mut self,
        _: &EditRunConfigurations,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let detected = self.detect_commands(cx);
        dialog::open(
            &self.run_configurations(cx),
            detected,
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
            RunTabsEvent::ShowPath(location) => self.show_path(location, window, cx),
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
                    .label(tr!(
                        "実行の構成を追加…",
                        "Add run configuration…",
                        "실행 구성 추가…"
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.edit_run_configurations(&EditRunConfigurations, window, cx);
                    })),
            );
        };
        let running = self.run.read(cx).is_running(selected.id, cx);
        let debugging = self.debugging.debugger.read(cx).is_live(selected.id, cx);
        let is_command = selected.debug.is_none();
        let run_tooltip = match (self.trusted, running) {
            _ if !is_command => tr!(
                "この構成はデバッグ専用です",
                "This configuration is for debugging only",
                "이 구성은 디버그 전용입니다"
            ),
            (false, _) => tr!(
                "制限モードでは実行できません",
                "Commands can't be run in restricted mode",
                "제한 모드에서는 실행할 수 없습니다"
            ),
            (true, true) => tr!(
                "止めてから、もう一度実行",
                "Stop and run again",
                "중지하고 다시 실행"
            ),
            (true, false) => tr!("実行", "Run", "실행"),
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
                    .text_color(if self.trusted && is_command {
                        cx.theme().success
                    } else {
                        cx.theme().muted_foreground
                    }))
                    .tooltip_with_action(run_tooltip, &RunConfigured, Some(super::CONTEXT))
                    .disabled(!is_command)
                    // 制限モードでも押せるようにし、押したら理由を知らせる。
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run_configured(&RunConfigured, window, cx);
                    })),
            )
            .child(self.render_debug_button(&selected, cx))
            .child(
                Button::new("stop-selected")
                    .ghost()
                    .small()
                    .icon(IconName::Square)
                    .tooltip_with_action(
                        tr!("停止", "Stop", "중지"),
                        &StopRunning,
                        Some(super::CONTEXT),
                    )
                    .disabled(!running && !debugging)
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
        let configurations = self.run_configurations(cx);
        let name = SharedString::from(selected.name.clone());
        Button::new("run-configurations")
            .ghost()
            .small()
            .accessibility_label(name.clone())
            .child(div().max_w(px(200.)).truncate().child(name))
            .dropdown_caret(true)
            .tooltip(tr!("実行の構成", "Run configurations", "실행 구성"))
            .dropdown_menu(move |menu, window, cx| {
                // 開いてから探し、見つかったら下に足す（上の項目の位置は変わらない）。
                let (this, configurations) = (this.clone(), configurations.clone());
                let found = this.clone();
                let shown = configurations.clone();
                cx.spawn_in(window, async move |menu, cx| {
                    let Ok(detected) = found.update(cx, |this, cx| this.detect_commands(cx)) else {
                        return;
                    };
                    let mut candidates = detected.await.commands;
                    candidates.retain(|candidate| !shown.contains(candidate));
                    if candidates.is_empty() {
                        return;
                    }
                    menu.update_in(cx, |menu, window, cx| {
                        menu.rebuild(window, cx, |menu, _, _| {
                            let menu = configuration_items(menu, &found, &shown, selected_id);
                            candidate_items(menu, &found, candidates)
                        });
                    })
                    .ok();
                })
                .detach();
                configuration_items(
                    menu.scrollable(true).max_h(px(560.)),
                    &this,
                    &configurations,
                    selected_id,
                )
            })
    }
}

/// 構成を選ぶ項目と、編集する項目。
fn configuration_items(
    mut menu: PopupMenu,
    workbench: &WeakEntity<Workbench>,
    configurations: &RunConfigurations,
    selected: RunConfigurationId,
) -> PopupMenu {
    for item in configurations.iter() {
        let (id, this) = (item.id, workbench.clone());
        menu = menu.item(
            PopupMenuItem::new(item.name.clone())
                .checked(id == selected)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.select_configuration(id, cx))
                        .ok();
                }),
        );
    }
    let this = workbench.clone();
    menu.separator().item(
        PopupMenuItem::new(tr!("構成を編集…", "Edit configurations…", "구성 편집…")).on_click(
            move |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.edit_run_configurations(&EditRunConfigurations, window, cx);
                })
                .ok();
            },
        ),
    )
}

/// まだ構成にしていない、見つけたコマンドの項目。
fn candidate_items(
    menu: PopupMenu,
    workbench: &WeakEntity<Workbench>,
    candidates: Vec<Candidate>,
) -> PopupMenu {
    let has_more = candidates.len() > MAX_FOUND;
    let mut menu = menu.separator().label(tr!(
        "構成に追加して実行",
        "Add to configurations and run",
        "구성에 추가하고 실행"
    ));
    for candidate in candidates.into_iter().take(MAX_FOUND) {
        let this = workbench.clone();
        menu = menu.item(
            PopupMenuItem::new(candidate.label()).on_click(move |_, window, cx| {
                this.update(cx, |this, cx| this.run_candidate(&candidate, window, cx))
                    .ok();
            }),
        );
    }
    if has_more {
        menu = menu.label(tr!(
            "ほかは「構成を編集…」の「追加」から選べます",
            "More under “Edit configurations…” > “Add”",
            "나머지는 ‘구성 편집…’의 ‘추가’에서 선택할 수 있습니다"
        ));
    }
    menu
}

//! デバッグの開始と操作を、画面の骨組みにつなぐ。

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _};
use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, Styled as _,
    Subscription, Window,
};
use lsp_types::Position;

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::debugger::panel::{DebugPanel, OpenBreakpoint};
use crate::debugger::{Debugger, DebuggerEvent, Step};
use crate::download_dialog;
use crate::editor_tabs::EditorTabs;
use crate::localization::tr;
use crate::run_configurations::RunConfiguration;
use crate::windows::{
    EditRunConfigurations, PauseDebugging, ResumeDebugging, StartDebugging, StepInto, StepOut,
    StepOver,
};

/// デバッグの状態と、そのツールウィンドウ。
pub(super) struct Debugging {
    pub debugger: Entity<Debugger>,
    pub panel: Entity<DebugPanel>,
    _subscriptions: [Subscription; 4],
}

impl Workbench {
    /// デバッグの状態と、そのツールウィンドウを作る。エディタの印も、ここから出す。
    pub(super) fn new_debugging(
        root: &Path,
        trusted: bool,
        editor: &Entity<EditorTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Debugging {
        let adapters = crate::app_data::file("debug-adapters", cx);
        let debugger = cx.new(|cx| Debugger::new(root.to_path_buf(), trusted, adapters, cx));
        editor.update(cx, |editor, cx| editor.show_debugger(debugger.clone(), cx));
        let panel = cx.new(|cx| DebugPanel::new(debugger.clone(), window, cx));
        let subscriptions = [
            cx.subscribe_in(&debugger, window, Self::debugger_event),
            // タイトルバーのデバッグ・停止のボタンを描き直す。
            cx.observe(&debugger, |_, _, cx| cx.notify()),
            Self::show_notices(&debugger, window, cx),
            cx.subscribe_in(&panel, window, |this, _, event, window, cx| {
                let OpenBreakpoint { path, line } = event;
                this.show_source(path.clone(), *line, 1, window, cx);
            }),
        ];
        Debugging {
            debugger,
            panel,
            _subscriptions: subscriptions,
        }
    }

    /// デバッグのアクションを `element` で受ける。
    pub(super) fn on_debug_actions(element: Div, cx: &Context<Self>) -> Div {
        fn on<A: gpui_kit::Action>(
            element: Div,
            f: fn(&mut Debugger, &mut Context<Debugger>),
            cx: &Context<Workbench>,
        ) -> Div {
            element.on_action(cx.listener(move |this, _: &A, _, cx| {
                this.debugging.debugger.update(cx, f);
            }))
        }
        let element = element.on_action(cx.listener(Self::start_debugging));
        let element = on::<ResumeDebugging>(element, Debugger::resume, cx);
        let element = on::<PauseDebugging>(element, Debugger::pause, cx);
        let element = on::<StepOver>(element, |debugger, cx| debugger.step(Step::Over, cx), cx);
        let element = on::<StepInto>(element, |debugger, cx| debugger.step(Step::Into, cx), cx);
        on::<StepOut>(element, |debugger, cx| debugger.step(Step::Out, cx), cx)
    }

    /// 選んでいる構成をデバッグする。構成がなければ、足すダイアログを開く。
    fn start_debugging(&mut self, _: &StartDebugging, window: &mut Window, cx: &mut Context<Self>) {
        let Some(configuration) = self.selected_configuration(cx) else {
            self.edit_run_configurations(&EditRunConfigurations, window, cx);
            return;
        };
        self.debugging
            .debugger
            .update(cx, |debugger, cx| debugger.start(configuration, cx));
    }

    fn debugger_event(
        &mut self,
        debugger: &Entity<Debugger>,
        event: &DebuggerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DebuggerEvent::Started | DebuggerEvent::Paused => {
                self.debugging.panel.update(cx, DebugPanel::show_run);
                if !self.layout.is_open(ToolWindow::Debug) {
                    self.toggle_tool(ToolWindow::Debug, window, cx);
                }
            }
            DebuggerEvent::Show { path, line, column } => {
                self.show_source(path.clone(), *line, *column, window, cx);
            }
            DebuggerEvent::OfferDownload(offer) => {
                let (debugger, offer) = (debugger.downgrade(), offer.clone());
                download_dialog::open_for_adapter(
                    offer.artifact,
                    offer.destination.clone(),
                    move |cx| {
                        debugger
                            .update(cx, |debugger, cx| debugger.download(offer.clone(), cx))
                            .ok();
                    },
                    window,
                    cx,
                );
            }
        }
    }

    /// `path` の `line` 行 `column` 桁（1 から数える）を、エディタで見せる。
    pub(super) fn show_source(
        &mut self,
        path: PathBuf,
        line: u32,
        column: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = Position::new(line.saturating_sub(1), column.saturating_sub(1));
        self.editor.update(cx, |editor, cx| {
            editor.open_at(path, Some(Box::new(move |_| position)), window, cx);
        });
    }

    /// 虫のボタン。コマンドの構成では押せず、理由をツールチップに出す。
    pub(super) fn render_debug_button(
        &self,
        selected: &RunConfiguration,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let is_command = selected.debug.is_none();
        let tooltip = if is_command {
            tr!(
                "コマンドの構成はデバッグできません。構成の「種類」で言語を選びます",
                "Command configurations can't be debugged. Choose a language as the type",
                "명령 구성은 디버그할 수 없습니다. 구성의 유형에서 언어를 선택하세요"
            )
        } else if self.trusted {
            tr!("デバッグ", "Debug", "디버그")
        } else {
            tr!(
                "制限モードではデバッグできません",
                "Debugging isn't available in restricted mode",
                "제한 모드에서는 디버그할 수 없습니다"
            )
        };
        let theme = cx.theme();
        let color = if self.trusted && !is_command {
            theme.success
        } else {
            theme.muted_foreground
        };
        Button::new("debug-selected")
            .ghost()
            .small()
            .icon(Icon::new(IconName::Bug).text_color(color))
            .tooltip_with_action(tooltip, &StartDebugging, Some(super::CONTEXT))
            .disabled(is_command)
            // 制限モードでも押せるようにし、押したら理由を知らせる。
            .on_click(cx.listener(|this, _, window, cx| {
                this.start_debugging(&StartDebugging, window, cx);
            }))
    }
}

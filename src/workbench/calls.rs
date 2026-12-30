//! 呼び出し階層を、画面の骨組みにつなぐ。

use gpui_kit::{AnyElement, AppContext as _, Context, Entity, Subscription, Window};

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::call_hierarchy::{self, CallHierarchy, ShowCallHierarchy};
use crate::localization::tr;
use crate::usages::OpenUsage;

/// 呼び出し階層のツールウィンドウ。
pub(super) struct Calls {
    pub panel: Entity<CallHierarchy>,
    _open: Subscription,
}

impl Workbench {
    pub(super) fn new_calls(
        root: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Calls {
        let panel = cx.new(|_| CallHierarchy::new(root));
        let open = cx.subscribe_in(&panel, window, |this, _, event: &OpenUsage, window, cx| {
            this.jump_to(
                &event.path,
                event.position,
                event.encoding,
                event.tenure,
                window,
                cx,
            );
        });
        Calls { panel, _open: open }
    }

    /// 前面のエディタのカーソルの位置の関数から、呼び出しをツールウィンドウでたどる。
    pub(super) fn show_calls(
        &mut self,
        _: &ShowCallHierarchy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.read(cx).active_editor().cloned() else {
            return;
        };
        if !self.layout.is_open(ToolWindow::Calls) {
            self.toggle_tool(ToolWindow::Calls, window, cx);
        }
        // 制限モードで使えないことは、開いたツールウィンドウが知らせる。
        if let Some(servers) = self.servers() {
            self.calls
                .panel
                .update(cx, |calls, cx| calls.search(&servers, &editor, cx));
        }
    }
}

/// 制限モードで、一覧の代わりに出す文。
pub(super) fn restricted(cx: &gpui_kit::App) -> AnyElement {
    call_hierarchy::message(
        tr!(
            "制限モードでは言語サーバーが動かないので、呼び出しを調べられません",
            "The call hierarchy is unavailable because language servers don't run in restricted \
             mode",
            "제한 모드에서는 언어 서버가 실행되지 않으므로 호출 계층 구조를 표시할 수 없습니다"
        ),
        cx,
    )
}

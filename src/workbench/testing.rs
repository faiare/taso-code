//! テストの実行と結果を、画面の骨組みにつなぐ。

use std::path::{Path, PathBuf};

use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, Subscription, Window,
};

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::editor_tabs::{EditorTabs, TestRequest};
use crate::localization::tr;
use crate::notifications::Notice;
use crate::run_configurations::RunConfiguration;
use crate::test_runs::panel::TestPanel;
use crate::test_runs::runs::{Target, TestRuns, TestRunsEvent};
use crate::windows::{
    DebugTestAtCursor, RerunFailedTests, RunAllTests, RunFileTests, RunTestAtCursor, StopTests,
};

/// テストの実行と、そのツールウィンドウ。
pub(super) struct Testing {
    pub runs: Entity<TestRuns>,
    pub panel: Entity<TestPanel>,
    _subscriptions: [Subscription; 3],
}

impl Workbench {
    /// テストの実行 `runs` を、そのツールウィンドウにつなぐ。エディタの実行のボタンも、ここから出す。
    pub(super) fn new_testing(
        runs: TestRuns,
        editor: &Entity<EditorTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Testing {
        editor.update(cx, EditorTabs::show_tests);
        let runs = cx.new(|_| runs);
        let panel = cx.new(|cx| TestPanel::new(runs.clone(), cx));
        let subscriptions = [
            cx.subscribe_in(&runs, window, Self::test_runs_event),
            Self::show_notices(&runs, window, cx),
            cx.subscribe_in(editor, window, |this, _, request, window, cx| {
                let TestRequest { path, line, debug } = request;
                this.run_tests(Target::Line(path.clone(), *line), *debug, window, cx);
            }),
        ];
        Testing {
            runs,
            panel,
            _subscriptions: subscriptions,
        }
    }

    /// テストのアクションを `element` で受ける。
    pub(super) fn on_test_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &RunTestAtCursor, window, cx| {
                this.run_at_cursor(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &DebugTestAtCursor, window, cx| {
                this.run_at_cursor(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RunFileTests, window, cx| {
                if let Some(path) = this.active_test_file(window, cx) {
                    this.run_tests(Target::File(path), false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RunAllTests, window, cx| {
                this.run_tests(Target::All, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RerunFailedTests, window, cx| {
                if this.testing.runs.read(cx).has_failures() {
                    this.run_tests(Target::Failed, false, window, cx);
                } else {
                    let notice = Notice::info(tr!(
                        "失敗したテストはありません",
                        "There are no failed tests",
                        "실패한 테스트가 없습니다"
                    ));
                    this.show_notice(notice, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &StopTests, _, cx| {
                this.testing.runs.update(cx, TestRuns::stop);
            }))
    }

    /// 前面のエディタの、実行のボタンのある行。
    #[cfg(test)]
    pub fn test_lines(&self, cx: &gpui_kit::App) -> Vec<u32> {
        let editor = self.editor.read(cx);
        let state = editor.active_editor();
        state.map_or_else(Vec::new, |state| editor.test_lines(state, cx))
    }

    fn active_test_file(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<PathBuf> {
        let path = self.editor.read(cx).active_path().map(Path::to_path_buf);
        if path.is_none() {
            let notice = Notice::info(tr!(
                "テストのファイルを開いてから行ってください",
                "Open a test file first",
                "먼저 테스트 파일을 여세요"
            ));
            self.show_notice(notice, window, cx);
        }
        path
    }

    fn run_at_cursor(&mut self, debug: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_test_file(window, cx) else {
            return;
        };
        let editor = self.editor.read(cx);
        let target = match editor.active_editor() {
            Some(state) => Target::Line(path, state.read(cx).cursor_position().line + 1),
            None => Target::File(path),
        };
        self.run_tests(target, debug, window, cx);
    }

    /// 編集しているファイルを保存してから、`target` を実行かデバッグする。
    fn run_tests(
        &mut self,
        target: Target,
        debug: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runs = self.testing.runs.clone();
        if !runs.update(cx, |runs, cx| runs.allows_running(cx)) {
            return;
        }
        let saved = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            this.update_in(cx, |this, window, cx| {
                if this.editor.read(cx).unsaved_count() > 0 {
                    let notice = Notice::warning(tr!(
                        "保存できていない変更があります。保存してから、もう一度行ってください。",
                        "Some changes couldn't be saved. Save them and try again.",
                        "저장하지 못한 변경 사항이 있습니다. 저장한 뒤 다시 시도하세요."
                    ));
                    this.show_notice(notice, window, cx);
                    return;
                }
                runs.update(cx, |runs, cx| {
                    if debug {
                        runs.debug(&target, window, cx);
                    } else {
                        runs.start(target, window, cx);
                    }
                });
            })
            .ok();
        })
        .detach();
    }

    fn test_runs_event(
        &mut self,
        _: &Entity<TestRuns>,
        event: &TestRunsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TestRunsEvent::Started => {
                self.testing.panel.update(cx, TestPanel::show_new_run);
                // 続けて書けるよう、フォーカスは移さない。
                if !self.layout.is_open(ToolWindow::Tests) {
                    self.toggle_tool(ToolWindow::Tests, window, cx);
                }
            }
            TestRunsEvent::Show(at) => {
                self.show_source(at.path.clone(), at.line, 1, window, cx);
            }
            TestRunsEvent::ShowPath(location) => self.show_path(location, window, cx),
            TestRunsEvent::Again { target, debug } => {
                self.run_tests(target.clone(), *debug, window, cx);
            }
            TestRunsEvent::Debug(configuration) => {
                let configuration = RunConfiguration::clone(configuration);
                self.debugging
                    .debugger
                    .update(cx, |debugger, cx| debugger.start(configuration, cx));
            }
        }
    }
}

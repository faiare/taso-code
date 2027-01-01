//! 実行のツールウィンドウ。実行の構成ごとに 1 つのタブで、コマンドをターミナルにつないで動かす。
//!
//! 終わってもタブは閉じず、終了コードと出力を残す。同じ構成をもう一度実行すると同じタブを使い、
//! 動いていれば、止め終わってから起動する。

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    div, px,
};

use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use crate::path_location::PathLocation;
use crate::run_configurations::{RunConfiguration, RunConfigurationId, RunConfigurationStore};
use crate::tabs::Tabs;
use crate::terminal::{Exit, Program, TerminalEvent, TerminalKind, TerminalView};
use crate::terminal_tabs::{CloseTab, NextTab, PreviousTab};
use crate::windows::{RunConfigured, StopRunning};

pub const CONTEXT: &str = "RunTabs";

pub enum RunTabsEvent {
    /// 最後のタブが閉じた。
    Emptied,
    /// 出力の中のパスを見せる。
    ShowPath(PathLocation),
}

impl EventEmitter<RunTabsEvent> for RunTabs {}
impl EventEmitter<Notice> for RunTabs {}

pub struct RunTabs {
    shell: Program,
    root: PathBuf,
    /// 信頼したプロジェクトか。制限モードでは何も実行しない。
    trusted: bool,
    tabs: Tabs<RunTab>,
    focus_handle: FocusHandle,
}

struct RunTab {
    /// 最後に実行したときの構成。
    configuration: RunConfiguration,
    view: Entity<TerminalView>,
    /// 止めるよう頼んだか。
    stop_requested: bool,
    /// 止め終わるのを待っている処理。
    stopping: Option<Task<()>>,
    /// 止め終わったら起動する構成。
    restart: Option<RunConfiguration>,
    _events: Subscription,
}

impl RunTab {
    fn exit(&self, cx: &App) -> Option<Exit> {
        self.view.read(cx).exit()
    }

    /// 動いているか、これから起動し直すか。
    fn is_running(&self, cx: &App) -> bool {
        self.restart.is_some() || self.exit(cx).is_none()
    }

    fn status(&self, cx: &App) -> SharedString {
        if self.restart.is_some() {
            return tr!("起動し直しています…", "Restarting…", "다시 시작하는 중…").into();
        }
        match self.exit(cx) {
            Some(exit) => describe(exit).into(),
            None if self.stop_requested => {
                tr!("停止しています…", "Stopping…", "중지하는 중…").into()
            }
            None => tr!("実行中", "Running", "실행 중").into(),
        }
    }

    fn status_color(&self, cx: &App) -> Hsla {
        let theme = cx.theme();
        match self.exit(cx) {
            _ if self.is_running(cx) => theme.success,
            Some(Exit(Some(status))) if !status.success() && !self.stop_requested => theme.danger,
            _ => theme.muted_foreground,
        }
    }
}

fn describe(Exit(status): Exit) -> String {
    use std::os::unix::process::ExitStatusExt as _;
    let finished = || tr!("終了", "Finished", "종료됨").to_owned();
    let Some(status) = status else {
        return finished();
    };
    match (status.code(), status.signal()) {
        (Some(code), _) => tr_format!("終了コード {code}", "Exit code {code}", "종료 코드 {code}"),
        (None, Some(signal)) => tr_format!(
            "シグナル {signal} で終了",
            "Terminated by signal {signal}",
            "시그널 {signal}(으)로 종료됨"
        ),
        (None, None) => finished(),
    }
}

impl RunTabs {
    /// コマンドは、プロジェクト `root` の中で `shell` に渡して動かす。
    pub fn new(shell: Program, root: PathBuf, trusted: bool, cx: &mut Context<Self>) -> Self {
        Self {
            shell,
            root,
            trusted,
            tabs: Tabs::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// 信頼が変わったことを伝える。信頼を取り消したら、動いているものを止める。
    pub fn set_trusted(&mut self, trusted: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.trusted = trusted;
        if !trusted {
            for ix in 0..self.tabs.len() {
                self.stop_tab(ix, window, cx);
            }
        }
    }

    /// フォーカスがこの中（ターミナルの中を含む）にあるか。
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    fn position(&self, id: RunConfigurationId) -> Option<usize> {
        self.tabs.position(|tab| tab.configuration.id == id)
    }

    /// 動いているコマンドがあるか。
    pub fn is_any_running(&self, cx: &App) -> bool {
        self.tabs.iter().any(|tab| tab.is_running(cx))
    }

    /// 構成 `id` のコマンドが動いているか。
    pub fn is_running(&self, id: RunConfigurationId, cx: &App) -> bool {
        self.position(id)
            .and_then(|ix| self.tabs.get(ix))
            .is_some_and(|tab| tab.is_running(cx))
    }

    /// `configuration` を、そのタブで実行する。動いていれば、止め終わってから起動する。
    /// 実行できなければ知らせを出して `false` を返す。
    pub fn run(
        &mut self,
        configuration: RunConfiguration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.trusted {
            cx.emit(Notice::warning(tr!(
                "制限モードでは実行できません。実行するには、プロジェクトを信頼してください。",
                "Commands can't be run in restricted mode. Trust the project to run them.",
                "제한 모드에서는 실행할 수 없습니다. 실행하려면 프로젝트를 신뢰하세요."
            )));
            return false;
        }
        let Some(ix) = self.position(configuration.id) else {
            let Some(tab) = self.start(configuration, window, cx) else {
                return false;
            };
            self.tabs.insert(tab);
            cx.notify();
            return true;
        };
        self.tabs.activate(ix);
        cx.notify();
        let Some(tab) = self.tabs.get_mut(ix) else {
            return false;
        };
        if tab.stopping.is_some() || tab.exit(cx).is_none() {
            tab.restart = Some(configuration);
            self.begin_stopping(ix, window, cx);
            return true;
        }
        self.replace(ix, configuration, window, cx)
    }

    /// 構成 `id` のコマンドを止める。タブと出力は残す。
    pub fn stop(&mut self, id: RunConfigurationId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.position(id) {
            self.stop_tab(ix, window, cx);
        }
    }

    fn stop_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(ix) else {
            return;
        };
        tab.restart = None;
        if tab.exit(cx).is_none() {
            self.begin_stopping(ix, window, cx);
        }
        cx.notify();
    }

    /// 止めるよう頼み、止め終わったら、頼まれていれば起動し直す。
    fn begin_stopping(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(ix) else {
            return;
        };
        if tab.stopping.is_some() {
            return;
        }
        tab.stop_requested = true;
        let id = tab.configuration.id;
        let stopped = tab.view.read(cx).stop();
        tab.stopping = Some(cx.spawn_in(window, async move |this, cx| {
            // 送り手がなくなるのは、すでに終わっていたとき。
            stopped.await.ok();
            this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.position(id) else {
                    return;
                };
                let Some(tab) = this.tabs.get_mut(ix) else {
                    return;
                };
                tab.stopping = None;
                if let Some(configuration) = tab.restart.take() {
                    this.replace(ix, configuration, window, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// `ix` のタブで `configuration` を起動し、前の出力と入れ替える。
    fn replace(
        &mut self,
        ix: usize,
        configuration: RunConfiguration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(started) = self.start(configuration, window, cx) else {
            return false;
        };
        let Some(tab) = self.tabs.get_mut(ix) else {
            return false;
        };
        let had_focus = tab.view.focus_handle(cx).is_focused(window);
        *tab = started;
        if had_focus {
            tab.view.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
        true
    }

    fn start(
        &self,
        configuration: RunConfiguration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<RunTab> {
        let directory = configuration.working_directory(&self.root);
        let name = &configuration.name;
        if !directory.is_dir() {
            let directory = directory.display();
            cx.emit(Notice::error(tr_format!(
                "「{name}」を実行できません。作業ディレクトリがありません: {directory}",
                "Couldn't run “{name}”. The working directory does not exist: {directory}",
                "‘{name}’을(를) 실행할 수 없습니다. 작업 디렉터리가 없습니다: {directory}"
            )));
            return None;
        }
        let program = self
            .shell
            .running(&configuration.command, configuration.environment.clone());
        let opened = TerminalView::open(
            TerminalKind::Command,
            &program,
            &directory,
            &self.root,
            window,
            cx,
        );
        let view = match opened {
            Ok(view) => view,
            Err(error) => {
                cx.emit(Notice::error(tr_format!(
                    "「{name}」を実行できません: {error}",
                    "Couldn't run “{name}”: {error}",
                    "‘{name}’을(를) 실행할 수 없습니다: {error}"
                )));
                return None;
            }
        };
        let events = cx.subscribe(&view, |_, _, event, cx| match event {
            // タブには構成の名前を出す。
            TerminalEvent::TitleChanged => {}
            TerminalEvent::ShowPath(location) => {
                cx.emit(RunTabsEvent::ShowPath(location.clone()));
            }
            TerminalEvent::Exited => cx.notify(),
        });
        Some(RunTab {
            configuration,
            view,
            stop_requested: false,
            stopping: None,
            restart: None,
            _events: events,
        })
    }

    /// `ix` のタブの構成を、もう一度実行する。直していれば直した後の、消していれば前の構成で動かす。
    fn rerun(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let configuration = RunConfigurationStore::get(&self.root, cx)
            .and_then(|saved| saved.get(tab.configuration.id))
            .unwrap_or(&tab.configuration)
            .clone();
        self.run(configuration, window, cx);
    }

    /// `ix` のタブを閉じる。動いていれば、ターミナルのタブと同じく確かめずに止める。
    fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.contains_focus(window, cx);
        if self.tabs.remove(ix).is_none() {
            return;
        }
        cx.notify();
        if self.tabs.len() == 0 {
            cx.emit(RunTabsEvent::Emptied);
        } else if had_focus {
            self.focus_active(window, cx);
        }
    }

    /// 前面のタブを閉じる。タブがなければ、パネルを閉じるよう知らせる。
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.active() {
            Some(ix) => self.close(ix, window, cx),
            None => cx.emit(RunTabsEvent::Emptied),
        }
    }

    /// 前面の出力にフォーカスを移す。タブがなければ、パネル自身に移す。
    pub fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs
            .active_item()
            .map_or_else(
                || self.focus_handle.clone(),
                |tab| tab.view.focus_handle(cx),
            )
            .focus(window, cx);
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix);
        self.focus_active(window, cx);
        cx.notify();
    }

    fn cycle(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_by(step);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// 前面のタブに `f` を行う。タブがなければ、ウィンドウに任せる。
    fn on_active(
        &mut self,
        f: impl FnOnce(&mut Self, usize, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.tabs.active() {
            Some(ix) => f(self, ix, window, cx),
            None => cx.propagate(),
        }
    }

    fn render_tab(ix: usize, tab: &RunTab, cx: &mut Context<Self>) -> Tab {
        let close = Button::new(ElementId::NamedInteger("close-run".into(), ix as u64))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip(tr!("閉じる", "Close", "닫기"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close(ix, window, cx);
            }));
        // 動いている間に描き直し続けないよう、動く印にしない。
        let mark = div()
            .size(px(6.))
            .ml_2()
            .rounded_full()
            .bg(tab.status_color(cx));
        Tab::new()
            .label(tab.configuration.name.clone())
            .prefix(mark)
            .suffix(close)
    }

    /// 前面のタブの状態と、もう一度実行する・止めるボタン。
    fn render_status(ix: usize, tab: &RunTab, cx: &Context<Self>) -> AnyElement {
        let status = tab.status(cx);
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_xs()
            .child(
                Button::new("rerun")
                    .ghost()
                    .xsmall()
                    .icon(IconName::RotateCw)
                    .tooltip(tr!("もう一度実行", "Run again", "다시 실행"))
                    .on_click(cx.listener(move |this, _, window, cx| this.rerun(ix, window, cx))),
            )
            .child(
                Button::new("stop-run")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Square)
                    .tooltip(tr!("停止", "Stop", "중지"))
                    .disabled(!tab.is_running(cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.stop_tab(ix, window, cx);
                    })),
            )
            .child(
                div()
                    .id("run-status")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(status.clone())
                    .text_color(tab.status_color(cx))
                    .child(status),
            )
            .into_any_element()
    }
}

impl Focusable for RunTabs {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RunTabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = v_flex()
            .id("run-tabs")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_active(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.cycle(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.cycle(-1, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RunConfigured, window, cx| {
                this.on_active(Self::rerun, window, cx);
            }))
            .on_action(cx.listener(|this, _: &StopRunning, window, cx| {
                this.on_active(Self::stop_tab, window, cx);
            }))
            .size_full();
        let (Some(ix), Some(active)) = (self.tabs.active(), self.tabs.active_item()) else {
            return content
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(if self.trusted {
                    tr!(
                        "まだ何も実行していません",
                        "Nothing has been run yet",
                        "아직 실행한 것이 없습니다"
                    )
                } else {
                    tr!(
                        "制限モードでは実行できません",
                        "Commands can't be run in restricted mode",
                        "제한 모드에서는 실행할 수 없습니다"
                    )
                });
        };
        let view = active.view.clone();
        let status = Self::render_status(ix, active, cx);
        content
            .child(
                TabBar::new("run-tab-bar")
                    .selected_index(ix)
                    .on_click(cx.listener(|this, ix: &usize, window, cx| {
                        this.activate(*ix, window, cx);
                    }))
                    .on_reorder({
                        let this = cx.entity().downgrade();
                        move |from, to, _, cx| {
                            this.update(cx, |this, cx| {
                                this.tabs.reorder(from, to);
                                cx.notify();
                            })
                            .ok();
                        }
                    })
                    .children(
                        self.tabs
                            .iter()
                            .enumerate()
                            .map(|(ix, tab)| Self::render_tab(ix, tab, cx))
                            .collect::<Vec<_>>(),
                    ),
            )
            .child(status)
            .child(div().flex_1().min_h_0().child(view))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds,
        WindowOptions, point, px, size,
    };

    use super::{RunTabs, RunTabsEvent};
    use crate::child_process::tests::{is_running, wait_for_pids, wait_until_gone};
    use crate::notifications::Notice;
    use crate::run_configurations::tests::configurations;
    use crate::run_configurations::{RunConfiguration, RunConfigurationStore};
    use crate::terminal::Program;
    use crate::test_wait::wait_until;

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        handle: AnyWindowHandle,
        run: Entity<RunTabs>,
        /// 出した知らせ。
        notices: Rc<RefCell<Vec<String>>>,
        emptied: Rc<RefCell<bool>>,
    }

    async fn setup(cx: &mut TestAppContext, trusted: bool) -> Fixture {
        // シェルの出力は PTY を読むスレッドから届く。
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        cx.update(crate::keymap::init);
        cx.update(|cx| RunConfigurationStore::init_with_file(None, cx));
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let shell = Program {
            path: "/bin/sh".into(),
            arg0: "sh".into(),
            args: Vec::new(),
            env: Vec::new(),
        };
        let (handle, run) = cx
            .update(|cx| {
                let root = root.clone();
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(800.), px(400.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    move |_, cx| cx.new(|cx| RunTabs::new(shell, root, trusted, cx)),
                )
            })
            .await
            .expect("open test window");
        let notices = Rc::new(RefCell::new(Vec::new()));
        let emptied = Rc::new(RefCell::new(false));
        cx.update(|cx| {
            let (notices, emptied) = (notices.clone(), emptied.clone());
            cx.subscribe(&run, move |_, notice: &Notice, _| {
                notices.borrow_mut().push(notice.text());
            })
            .detach();
            cx.subscribe(&run, move |_, event: &RunTabsEvent, _| match event {
                RunTabsEvent::Emptied => *emptied.borrow_mut() = true,
                RunTabsEvent::ShowPath(_) => {}
            })
            .detach();
        });
        Fixture {
            _temp: temp,
            root,
            handle,
            run,
            notices,
            emptied,
        }
    }

    impl Fixture {
        fn run(&self, cx: &mut TestAppContext, configuration: &RunConfiguration) -> bool {
            let started = cx
                .update_window(self.handle, |_, window, cx| {
                    self.run
                        .update(cx, |run, cx| run.run(configuration.clone(), window, cx))
                })
                .unwrap();
            self.render(cx);
            started
        }

        fn render(&self, cx: &mut TestAppContext) {
            cx.run_until_parked();
            cx.update_window(self.handle, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }

        fn click(&self, cx: &mut TestAppContext, id: &'static str) {
            self.render(cx);
            cx.update_window(self.handle, |_, window, cx| window.click(id, cx))
                .unwrap();
            cx.run_until_parked();
        }

        fn status(&self, cx: &mut TestAppContext) -> String {
            cx.read(|cx| {
                let run = self.run.read(cx);
                run.tabs
                    .active_item()
                    .map_or_default(|tab| tab.status(cx).to_string())
            })
        }

        #[track_caller]
        fn wait_status(&self, cx: &mut TestAppContext, status: &str) {
            wait_until(cx, |cx| self.status(cx) == status);
        }

        fn screen(&self, cx: &mut TestAppContext) -> String {
            let view = cx.read(|cx| {
                let run = self.run.read(cx);
                run.tabs.active_item().map(|tab| tab.view.clone())
            });
            let view = view.expect("a tab");
            cx.update(|cx| view.update(cx, |view, _| view.screen_text()))
        }

        fn tab_count(&self, cx: &TestAppContext) -> usize {
            cx.read(|cx| self.run.read(cx).tabs.len())
        }
    }

    fn configuration(command: &str) -> RunConfiguration {
        configurations(&[("dev", command)])
            .selected()
            .unwrap()
            .clone()
    }

    /// `pids` に自分の番号を書いてから動き続けるコマンド。失敗しても残り続けないよう、60 秒で終わる。
    const LONG: &str = "echo $$ > tmp; mv tmp pids; sleep 60; true";

    #[gpui_kit::test]
    async fn a_finished_run_keeps_its_tab_output_and_exit_code(cx: &mut TestAppContext) {
        let f = setup(cx, true).await;
        std::fs::create_dir(f.root.join("sub")).unwrap();
        let mut dev = configuration(r#"echo "$GREETING from $(basename "$PWD")"; exit 3"#);
        dev.directory = "sub".into();
        dev.environment = vec![("GREETING".into(), "it's  me".into())];

        assert!(f.run(cx, &dev));

        f.wait_status(cx, "終了コード 3");
        assert_eq!(f.tab_count(cx), 1);
        assert!(f.screen(cx).contains("it's  me from sub"));
        // 終わったプログラムへの入力は捨てる。
        cx.update_window(f.handle, |_, window, cx| {
            f.run.update(cx, |run, cx| run.focus_active(window, cx));
        })
        .unwrap();
        f.render(cx);
        cx.update_window(f.handle, |_, window, cx| {
            window.input("typed", cx);
            window.press("enter", cx);
        })
        .unwrap();
        f.render(cx);
        assert!(!f.screen(cx).contains("typed"));
    }

    #[gpui_kit::test]
    async fn the_menu_of_the_output_does_not_offer_to_paste(cx: &mut TestAppContext) {
        let f = setup(cx, true).await;
        f.run(cx, &configuration("echo done"));
        f.wait_status(cx, "終了コード 0");
        let labels = cx.read(|cx| {
            let tab = f.run.read(cx).tabs.active_item().unwrap();
            tab.view.read(cx).enabled_menu_labels()
        });
        assert_eq!(labels, ["すべて選択", "消去"]);
    }

    #[gpui_kit::test]
    async fn running_again_stops_the_old_process_first_and_reuses_the_tab(cx: &mut TestAppContext) {
        let f = setup(cx, true).await;
        assert!(f.run(cx, &configuration(LONG)));
        assert_eq!(f.status(cx), "実行中");
        let old = wait_for_pids(&f.root.join("pids"));

        // 新しいほうは、起動したときに古いほうが残っているかを書く。
        let next = configuration(&format!(
            "kill -0 {} 2>/dev/null && echo both || echo alone",
            old[0].as_raw_nonzero()
        ));
        assert!(f.run(cx, &next));

        f.wait_status(cx, "終了コード 0");
        assert!(!is_running(old[0]));
        assert!(f.screen(cx).contains("alone"));
        assert_eq!(f.tab_count(cx), 1);
    }

    #[gpui_kit::test]
    async fn stopping_keeps_the_tab_and_cancels_a_pending_restart(cx: &mut TestAppContext) {
        let f = setup(cx, true).await;
        let dev = configuration(&format!("echo started-$((1 + 1)); {LONG}"));
        f.run(cx, &dev);
        let pids = wait_for_pids(&f.root.join("pids"));
        std::fs::remove_file(f.root.join("pids")).unwrap();

        cx.update_window(f.handle, |_, window, cx| {
            f.run.update(cx, |run, cx| {
                run.run(dev.clone(), window, cx);
                run.stop(dev.id, window, cx);
            });
        })
        .unwrap();

        wait_until_gone(&pids);
        wait_until(cx, |cx| {
            cx.read(|cx| {
                let run = f.run.read(cx);
                let tab = run.tabs.active_item().unwrap();
                tab.exit(cx).is_some() && tab.stopping.is_none()
            })
        });
        assert!(cx.read(|cx| !f.run.read(cx).is_running(dev.id, cx)));
        assert!(f.screen(cx).contains("started-2"));
        assert!(!f.root.join("pids").exists());
    }

    #[gpui_kit::test]
    async fn closing_a_running_tab_stops_its_process(cx: &mut TestAppContext) {
        let f = setup(cx, true).await;
        f.run(cx, &configuration(LONG));
        let pids = wait_for_pids(&f.root.join("pids"));

        cx.update_window(f.handle, |_, window, cx| {
            f.run.update(cx, |run, cx| run.close(0, window, cx));
        })
        .unwrap();
        cx.run_until_parked();

        wait_until_gone(&pids);
        assert!(*f.emptied.borrow());
    }

    #[gpui_kit::test]
    async fn restricted_mode_refuses_to_run_and_stops_what_was_running(cx: &mut TestAppContext) {
        let f = setup(cx, false).await;
        assert!(!f.run(cx, &configuration("touch made")));
        assert_eq!(f.tab_count(cx), 0);
        assert!(f.notices.borrow()[0].contains("制限モード"));

        let set_trusted = |cx: &mut TestAppContext, trusted| {
            cx.update_window(f.handle, |_, window, cx| {
                f.run
                    .update(cx, |run, cx| run.set_trusted(trusted, window, cx));
            })
            .unwrap();
        };
        set_trusted(cx, true);
        f.run(cx, &configuration(LONG));
        let pids = wait_for_pids(&f.root.join("pids"));
        set_trusted(cx, false);
        wait_until_gone(&pids);

        // タブのボタンからも実行できない。
        f.click(cx, "rerun");
        assert_eq!(f.notices.borrow().len(), 2);
        assert!(!f.root.join("made").exists());
    }

    #[gpui_kit::test]
    async fn a_missing_directory_is_reported_without_the_environment(cx: &mut TestAppContext) {
        let f = setup(cx, true).await;
        let mut dev = configuration("true");
        dev.directory = "missing".into();
        dev.environment = vec![("TOKEN".into(), "hunter2".into())];

        assert!(!f.run(cx, &dev));

        assert_eq!(f.tab_count(cx), 0);
        let notices = f.notices.borrow();
        assert!(notices[0].contains("作業ディレクトリがありません"));
        assert!(!notices[0].contains("hunter2"));
    }
}

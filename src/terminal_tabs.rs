//! ターミナルのツールウィンドウ。シェルをタブに並べ、前面のタブを描く。
//!
//! タブの操作のキー（⌘T・⌘W・⌘⇧[・⌘⇧]）は、フォーカスがこの中にあるときだけ効く。
//! エディタにフォーカスがあれば、同じキーはエディタのタブに効く。

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, v_flex};
use gpui_kit::{
    App, Context, ElementId, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, actions, div, px,
};

use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use crate::path_location::PathLocation;
use crate::tabs::Tabs;
use crate::terminal::{Program, TerminalEvent, TerminalKind, TerminalView};

actions!(
    terminal_tabs,
    [
        /// ターミナルのタブを足す。
        NewTab,
        /// 前面のタブを閉じる（シェルを終える）。
        CloseTab,
        /// 右のタブを前面に出す。
        NextTab,
        /// 左のタブを前面に出す。
        PreviousTab
    ]
);

pub const CONTEXT: &str = "TerminalTabs";

/// タブの幅の上限。長い題は、これに収まるよう省略する。
const MAX_TAB_WIDTH: Pixels = px(200.);

pub enum TerminalTabsEvent {
    /// 最後のタブが閉じた。
    Emptied,
    /// 出力の中のパスを見せる。
    ShowPath(PathLocation),
}

impl EventEmitter<TerminalTabsEvent> for TerminalTabs {}
impl EventEmitter<Notice> for TerminalTabs {}

pub struct TerminalTabs {
    /// タブごとに起動するシェル。
    program: Program,
    /// シェルを起動するディレクトリ（プロジェクトのルート）。
    cwd: PathBuf,
    tabs: Tabs<OpenTerminal>,
    focus_handle: FocusHandle,
}

struct OpenTerminal {
    view: Entity<TerminalView>,
    _events: Subscription,
}

impl TerminalTabs {
    pub fn new(program: Program, cwd: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            program,
            cwd,
            tabs: Tabs::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// タブがなければ 1 つ開き、前面のターミナルにフォーカスを移す。
    pub fn focus_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 0 {
            self.new_tab(&self.cwd.clone(), window, cx);
        }
        if let Some(open) = self.tabs.active_item() {
            open.view.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    /// どれかのシェルが、コマンドを動かしているか。
    pub fn has_foreground_job(&self, cx: &App) -> bool {
        self.tabs
            .iter()
            .any(|open| open.view.read(cx).has_foreground_job())
    }

    /// フォーカスがこの中（ターミナルの中を含む）にあるか。
    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.contains_focused(window, cx)
    }

    /// `cwd` で起動したシェルを新しいタブに開き、フォーカスを移す。
    pub fn new_tab(&mut self, cwd: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let opened = TerminalView::open(
            TerminalKind::Shell,
            &self.program,
            cwd,
            &self.cwd,
            window,
            cx,
        );
        let view = match opened {
            Ok(view) => view,
            Err(error) => {
                cx.emit(Notice::error(tr_format!(
                    "シェルを起動できません: {error}",
                    "Couldn't start the shell: {error}",
                    "셸을 시작할 수 없습니다: {error}"
                )));
                return;
            }
        };
        let events = cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
            TerminalEvent::TitleChanged => cx.notify(),
            TerminalEvent::ShowPath(location) => {
                cx.emit(TerminalTabsEvent::ShowPath(location.clone()));
            }
            TerminalEvent::Exited => {
                if let Some(ix) = this.tabs.position(|open| &open.view == view) {
                    this.close(ix, window, cx);
                }
            }
        });
        self.tabs.insert(OpenTerminal {
            view: view.clone(),
            _events: events,
        });
        view.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// `ix` のタブを閉じる。シェルには SIGHUP が届く。
    fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.contains_focus(window, cx);
        if self.tabs.remove(ix).is_none() {
            return;
        }
        cx.notify();
        if self.tabs.len() == 0 {
            cx.emit(TerminalTabsEvent::Emptied);
        } else if had_focus {
            self.focus_terminal(window, cx);
        }
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate(ix);
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn new_tab_action(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tab(&self.cwd.clone(), window, cx);
    }

    /// 前面のタブを閉じる。タブがなければ、パネルを閉じるよう知らせる。
    pub fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.active() {
            Some(ix) => self.close(ix, window, cx),
            None => cx.emit(TerminalTabsEvent::Emptied),
        }
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle(1, window, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle(-1, window, cx);
    }

    fn cycle(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.activate_by(step);
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn render_tab(ix: usize, open: &OpenTerminal, cx: &mut Context<Self>) -> Tab {
        let close = Button::new(ElementId::NamedInteger("close-terminal".into(), ix as u64))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .tooltip(tr!("閉じる", "Close", "닫기"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close(ix, window, cx);
            }));
        let view = open.view.read(cx);
        let title = view.title();
        Tab::new()
            .label(view.short_title())
            .suffix(close)
            .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
    }
}

impl Focusable for TerminalTabs {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalTabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = v_flex()
            .id("terminal-tabs")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::new_tab_action))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.close_active(window, cx);
            }))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .size_full();
        let new_tab = Button::new("new-terminal")
            .ghost()
            .xsmall()
            .icon(IconName::Plus)
            .tooltip(tr!("新しいターミナル", "New terminal", "새 터미널"))
            .on_click(
                cx.listener(|this, _, window, cx| this.new_tab(&this.cwd.clone(), window, cx)),
            );
        let Some(active) = self.tabs.active_item() else {
            return content
                .items_center()
                .justify_center()
                .gap_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(tr!(
                    "ターミナルは開いていません",
                    "No terminals are open",
                    "열린 터미널이 없습니다"
                ))
                .child(new_tab);
        };
        let view = active.view.clone();
        content
            .child(
                TabBar::new("terminal-tab-bar")
                    .max_width(MAX_TAB_WIDTH)
                    .selected_index(self.tabs.active().unwrap_or_default())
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
                    .suffix(new_tab)
                    .children(
                        self.tabs
                            .iter()
                            .enumerate()
                            .map(|(ix, open)| Self::render_tab(ix, open, cx))
                            .collect::<Vec<_>>(),
                    ),
            )
            .child(div().flex_1().min_h_0().child(view))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::path::PathBuf;
    use std::rc::Rc;

    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        Action, AnyWindowHandle, AppContext as _, Bounds, ClipboardItem, Entity, InputEvent as _,
        Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
        TestAppContext, WindowBounds, WindowOptions, point, px, size,
    };

    use super::{TerminalTabs, TerminalTabsEvent};
    use crate::path_location::PathLocation::{self, InTree, Outside};
    use crate::terminal::{self, Program, TerminalView};

    const NEW_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-t"
    } else {
        "ctrl-shift-t"
    };
    const CLOSE_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-shift-w"
    };
    const PREVIOUS_KEY: &str = if cfg!(target_os = "macos") {
        "cmd-shift-["
    } else {
        "ctrl-pageup"
    };

    struct Fixture {
        _cwd: tempfile::TempDir,
        /// `_cwd` の、正規化したパス。
        root: PathBuf,
        handle: AnyWindowHandle,
        tabs: Entity<TerminalTabs>,
        emptied: Rc<Cell<bool>>,
        /// 見せるよう頼まれたパス。
        shown: Rc<RefCell<Vec<PathLocation>>>,
        _subscription: gpui_kit::Subscription,
    }

    /// 利用者の設定を読まない `/bin/sh` を、一時ディレクトリで起動するターミナルのタブ。
    async fn setup(cx: &mut TestAppContext) -> Fixture {
        // シェルの出力は PTY を読むスレッドから届く。
        cx.executor().allow_parking();
        cx.update(gpui_kit::init);
        cx.update(crate::keymap::init);
        let cwd = tempfile::tempdir().unwrap();
        let program = Program {
            path: "/bin/sh".into(),
            arg0: "sh".into(),
            args: Vec::new(),
            env: Vec::new(),
        };
        let root = cwd.path().canonicalize().unwrap();
        let project = root.clone();
        let (handle, tabs) = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(800.), px(400.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    move |_, cx| cx.new(|cx| TerminalTabs::new(program, project, cx)),
                )
            })
            .await
            .expect("open test window");
        let emptied = Rc::new(Cell::new(false));
        let shown = Rc::new(RefCell::new(Vec::new()));
        let subscription = cx.update(|cx| {
            let (emptied, shown) = (emptied.clone(), shown.clone());
            cx.subscribe(&tabs, move |_, event: &TerminalTabsEvent, _| match event {
                TerminalTabsEvent::Emptied => emptied.set(true),
                TerminalTabsEvent::ShowPath(location) => shown.borrow_mut().push(location.clone()),
            })
        });
        cx.update_window(handle, |_, window, cx| {
            tabs.update(cx, |tabs, cx| tabs.focus_terminal(window, cx));
        })
        .unwrap();
        render(cx, handle);
        Fixture {
            _cwd: cwd,
            root,
            handle,
            tabs,
            emptied,
            shown,
            _subscription: subscription,
        }
    }

    fn render(cx: &mut TestAppContext, handle: AnyWindowHandle) {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
        cx.update_window(handle, |_, window, cx| window.press(key, cx))
            .unwrap();
        render(cx, handle);
    }

    /// 打った文字は IME（入力の受け口）を通って届く。
    fn type_line(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
        cx.update_window(handle, |_, window, cx| window.input(text, cx))
            .unwrap();
        press(cx, handle, "enter");
    }

    /// シェルは別のスレッドで動くので、`done` になるまで待つ。
    #[track_caller]
    fn wait_until(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        mut done: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        crate::test_wait::wait_until(cx, |cx| {
            render(cx, handle);
            done(cx)
        });
    }

    fn tab_count(cx: &TestAppContext, tabs: &Entity<TerminalTabs>) -> usize {
        cx.read(|cx| tabs.read(cx).tabs.len())
    }

    fn active_screen(cx: &mut TestAppContext, tabs: &Entity<TerminalTabs>) -> String {
        let view = cx.read(|cx| {
            tabs.read(cx)
                .tabs
                .active_item()
                .map(|open| open.view.clone())
        });
        view.map_or_else(String::new, |view| {
            cx.update(|cx| view.update(cx, |view, _| view.screen_text()))
        })
    }

    #[gpui_kit::test]
    async fn typed_commands_run_in_the_shell(cx: &mut TestAppContext) {
        let f = setup(cx).await;
        assert_eq!(tab_count(cx, &f.tabs), 1);

        type_line(cx, f.handle, "echo hello-$((40 + 2))");

        wait_until(cx, f.handle, |cx| {
            active_screen(cx, &f.tabs).contains("hello-42")
        });
    }

    #[gpui_kit::test]
    async fn long_titles_are_shortened_and_kept_within_the_width(cx: &mut TestAppContext) {
        let f = setup(cx).await;
        let titles = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let view = f.tabs.read(cx).tabs.active_item().unwrap().view.read(cx);
                (view.short_title().to_string(), view.title().to_string())
            })
        };

        type_line(
            cx,
            f.handle,
            r"printf '\033]0;me@my-mac.local: ~/work/app\007'",
        );
        wait_until(cx, f.handle, |cx| titles(cx).0 == "app");
        assert_eq!(titles(cx).1, "me@my-mac.local: ~/work/app");
        let label = |cx: &mut TestAppContext, label: &str| {
            cx.update_window(f.handle, |_, window, _| {
                window.try_find_by_label(label).map(|tab| tab.bounds())
            })
            .unwrap()
        };
        assert!(label(cx, "app").is_some());

        let long = "x".repeat(200);
        type_line(cx, f.handle, &format!(r"printf '\033]0;{long}\007'"));
        wait_until(cx, f.handle, |cx| titles(cx).0 == long);
        let tab = label(cx, &long).expect("tab");
        assert!(tab.size.width <= super::MAX_TAB_WIDTH, "{tab:?}");
    }

    #[gpui_kit::test]
    async fn control_c_interrupts_the_running_command(cx: &mut TestAppContext) {
        let f = setup(cx).await;
        // 打った行も画面に出るので、出力は計算で作り、行そのものと区別する。始まりは、待つプロセス
        // 自身に知らせさせる（シェルが知らせると、まだ `sleep` を起動していないことがある）。
        type_line(
            cx,
            f.handle,
            "sh -c 'echo started-$((2 + 3)); exec sleep 300'",
        );
        wait_until(cx, f.handle, |cx| {
            active_screen(cx, &f.tabs).contains("started-5")
        });

        press(cx, f.handle, "ctrl-c");
        type_line(cx, f.handle, "echo after-$((1 + 1))");

        // 待つ上限は sleep より短いので、止まらなければ失敗する。
        wait_until(cx, f.handle, |cx| {
            active_screen(cx, &f.tabs).contains("after-2")
        });
    }

    #[gpui_kit::test]
    async fn tab_keys_add_switch_and_close_terminal_tabs(cx: &mut TestAppContext) {
        let f = setup(cx).await;
        type_line(cx, f.handle, "echo first-$((1))");
        wait_until(cx, f.handle, |cx| {
            active_screen(cx, &f.tabs).contains("first-1")
        });

        press(cx, f.handle, NEW_KEY);
        assert_eq!(tab_count(cx, &f.tabs), 2);
        assert_eq!(cx.read(|cx| f.tabs.read(cx).tabs.active()), Some(1));
        assert!(!active_screen(cx, &f.tabs).contains("first-1"));

        press(cx, f.handle, PREVIOUS_KEY);
        assert_eq!(cx.read(|cx| f.tabs.read(cx).tabs.active()), Some(0));
        assert!(active_screen(cx, &f.tabs).contains("first-1"));

        press(cx, f.handle, CLOSE_KEY);
        assert_eq!(tab_count(cx, &f.tabs), 1);
        assert!(!f.emptied.get());

        press(cx, f.handle, CLOSE_KEY);
        assert_eq!(tab_count(cx, &f.tabs), 0);
        assert!(f.emptied.get());
    }

    #[gpui_kit::test]
    async fn exiting_the_shell_closes_its_tab(cx: &mut TestAppContext) {
        let f = setup(cx).await;

        type_line(cx, f.handle, "exit");

        wait_until(cx, f.handle, |cx| tab_count(cx, &f.tabs) == 0);
        assert!(f.emptied.get());
    }

    /// リンクをたどるときに押すキー。
    fn secondary() -> Modifiers {
        if cfg!(target_os = "macos") {
            Modifiers::command()
        } else {
            Modifiers::control()
        }
    }

    fn with_view<R>(
        cx: &mut TestAppContext,
        f: &Fixture,
        read: impl FnOnce(&mut TerminalView) -> R,
    ) -> R {
        let view = cx.read(|cx| f.tabs.read(cx).tabs.active_item().unwrap().view.clone());
        cx.update(|cx| view.update(cx, |view, _| read(view)))
    }

    /// 画面に `text` が出るのを待って、その最初のセルの位置を返す。
    #[track_caller]
    fn wait_position(cx: &mut TestAppContext, f: &Fixture, text: &str) -> Point<Pixels> {
        wait_until(cx, f.handle, |cx| {
            with_view(cx, f, |view| view.position_of(text)).is_some()
        });
        with_view(cx, f, |view| view.position_of(text)).unwrap()
    }

    fn move_to(cx: &mut TestAppContext, f: &Fixture, at: Point<Pixels>, modifiers: Modifiers) {
        let event = MouseMoveEvent {
            position: at,
            pressed_button: None,
            modifiers,
        };
        cx.update_window(f.handle, |_, window, cx| {
            window.dispatch_event(event.to_platform_input(), cx);
        })
        .unwrap();
        render(cx, f.handle);
    }

    fn click(
        cx: &mut TestAppContext,
        f: &Fixture,
        button: MouseButton,
        at: Point<Pixels>,
        modifiers: Modifiers,
    ) {
        move_to(cx, f, at, modifiers);
        cx.update_window(f.handle, |_, window, cx| {
            let down = MouseDownEvent {
                button,
                position: at,
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            window.dispatch_event(down.to_platform_input(), cx);
            let up = MouseUpEvent {
                button,
                position: at,
                modifiers,
                click_count: 1,
            };
            window.dispatch_event(up.to_platform_input(), cx);
        })
        .unwrap();
        render(cx, f.handle);
        // macOS のほかでは、部品の描くメニューがテストのウィンドウにも出て、フォーカスを取る。
        if button == MouseButton::Right && !cfg!(target_os = "macos") {
            press(cx, f.handle, "escape");
        }
    }

    /// 右クリックのメニューで選んだことにする。
    fn choose(cx: &mut TestAppContext, f: &Fixture, action: &dyn Action) {
        cx.update_window(f.handle, |_, window, cx| {
            window.dispatch_action(action.boxed_clone(), cx);
        })
        .unwrap();
        render(cx, f.handle);
    }

    fn clipboard(cx: &TestAppContext) -> Option<String> {
        cx.read_from_clipboard().and_then(|item| item.text())
    }

    #[gpui_kit::test]
    async fn urls_open_only_with_the_modifier(cx: &mut TestAppContext) {
        let f = setup(cx).await;
        type_line(cx, f.handle, "echo https://a.example/$((40 + 2))");
        let at = wait_position(cx, &f, "https://a.example/42");

        click(cx, &f, MouseButton::Left, at, Modifiers::default());
        assert_eq!(cx.opened_url(), None);
        assert!(!with_view(cx, &f, |view| view.has_highlighted_link()));

        move_to(cx, &f, at, secondary());
        assert!(with_view(cx, &f, |view| view.has_highlighted_link()));
        move_to(cx, &f, at, Modifiers::default());
        assert!(!with_view(cx, &f, |view| view.has_highlighted_link()));

        click(cx, &f, MouseButton::Left, at, secondary());
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/42"));
    }

    #[gpui_kit::test]
    async fn existing_paths_are_shown_from_the_directory_of_the_shell(cx: &mut TestAppContext) {
        let f = setup(cx).await;
        fs::create_dir(f.root.join("sub")).unwrap();
        fs::write(f.root.join("sub/a.txt"), "").unwrap();
        type_line(
            cx,
            f.handle,
            "cd sub; echo $((1 + 1)): a.txt:3:1 none.txt /usr",
        );

        wait_position(cx, &f, "2: a.txt");
        let path = wait_position(cx, &f, "a.txt:3");
        let missing = wait_position(cx, &f, "none.txt");
        let outside = wait_position(cx, &f, "/usr");

        click(cx, &f, MouseButton::Left, missing, secondary());
        assert!(f.shown.borrow().is_empty());
        assert!(!with_view(cx, &f, |view| view.has_highlighted_link()));

        click(cx, &f, MouseButton::Left, path, secondary());
        let file = f.root.join("sub/a.txt");
        wait_until(cx, f.handle, |_| f.shown.borrow().len() == 1);
        assert_eq!(f.shown.borrow_mut().pop(), Some(InTree(file)));

        click(cx, &f, MouseButton::Left, outside, secondary());
        wait_until(cx, f.handle, |_| f.shown.borrow().len() == 1);
        assert_eq!(f.shown.borrow_mut().pop(), Some(Outside("/usr".into())));
    }

    #[gpui_kit::test]
    async fn the_menu_offers_what_is_under_the_pointer(cx: &mut TestAppContext) {
        let f = setup(cx).await;
        fs::write(f.root.join("a.txt"), "").unwrap();
        type_line(
            cx,
            f.handle,
            "echo $((1 + 1)); echo a.txt https://a.example/",
        );
        // 打った行でなく、出力の行。
        let two = wait_position(cx, &f, "2 ");
        let labels = |cx: &mut TestAppContext| with_view(cx, &f, |view| view.enabled_menu_labels());

        click(cx, &f, MouseButton::Right, two, Modifiers::default());
        assert_eq!(labels(cx), ["貼り付け", "すべて選択", "消去"]);

        let path = wait_position(cx, &f, "a.txt https");
        click(cx, &f, MouseButton::Right, path, Modifiers::default());
        wait_until(cx, f.handle, |cx| labels(cx).contains(&"パスをコピー"));
        assert_eq!(labels(cx)[0], "ファイルツリーで表示");
        choose(cx, &f, &terminal::CopyLink);
        let file = f.root.join("a.txt");
        assert_eq!(clipboard(cx), Some(file.display().to_string()));
        choose(cx, &f, &terminal::OpenLink);
        assert_eq!(f.shown.borrow_mut().pop(), Some(InTree(file)));

        let url = wait_position(cx, &f, "https://a.example/");
        click(cx, &f, MouseButton::Right, url, Modifiers::default());
        assert_eq!(labels(cx)[..2], ["リンクを開く", "リンクをコピー"]);
        choose(cx, &f, &terminal::CopyLink);
        assert_eq!(clipboard(cx).as_deref(), Some("https://a.example/"));
        assert_eq!(cx.opened_url(), None);
        choose(cx, &f, &terminal::OpenLink);
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/"));

        choose(cx, &f, &terminal::SelectAll);
        assert!(labels(cx).contains(&"コピー"));
        choose(cx, &f, &terminal::Copy);
        assert!(clipboard(cx).unwrap().contains("a.txt https://a.example/"));
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));

        choose(cx, &f, &terminal::Clear);
        assert!(!active_screen(cx, &f.tabs).contains("a.example"));
        type_line(cx, f.handle, "echo after-$((1 + 2))");
        wait_until(cx, f.handle, |cx| {
            active_screen(cx, &f.tabs).contains("after-3")
        });
    }

    #[gpui_kit::test]
    async fn programs_that_ask_for_the_mouse_get_clicks_unless_shift_is_held(
        cx: &mut TestAppContext,
    ) {
        let f = setup(cx).await;
        // 届いた報告（ESC [ < …）を、見える形で書く。
        type_line(
            cx,
            f.handle,
            r"stty -echo -icanon; printf '\033[?1000h\033[?1006hhttps://a.example/%s\n' $((1 + 1)); cat -v",
        );
        let at = wait_position(cx, &f, "https://a.example/2");

        click(cx, &f, MouseButton::Right, at, Modifiers::default());
        wait_until(cx, f.handle, |cx| {
            active_screen(cx, &f.tabs).contains("^[[<2;")
        });
        assert!(!with_view(cx, &f, |view| {
            view.enabled_menu_labels().contains(&"リンクを開く")
        }));

        let at = wait_position(cx, &f, "https://a.example/2");
        click(cx, &f, MouseButton::Right, at, Modifiers::shift());
        assert!(with_view(cx, &f, |view| {
            view.enabled_menu_labels().contains(&"リンクを開く")
        }));

        // Ctrl はプログラムにも届けられるので、Shift を合わせて押したときだけ開く。⌘ はいつも開く。
        click(cx, &f, MouseButton::Left, at, secondary());
        assert_eq!(cx.opened_url().is_some(), cfg!(target_os = "macos"));
        let modifiers = Modifiers {
            shift: true,
            ..secondary()
        };
        click(cx, &f, MouseButton::Left, at, modifiers);
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/2"));
    }
}

//! 問題のツールウィンドウ。言語サーバーが知らせた診断を、ファイルごとにまとめて並べる。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, Window, div, px, uniform_list,
};
use lsp_types::{DiagnosticSeverity, Position};

use crate::editor_tabs::EditorTabs;
use crate::lsp::{DiagnosticsChanged, Encoding, LanguageServers, Problem};

/// 1 行の高さ。
const ROW_HEIGHT: f32 = 24.;

/// 選んだ問題の位置へ移動する。
pub struct OpenProblem {
    pub path: PathBuf,
    pub position: Position,
    pub encoding: Encoding,
}

impl EventEmitter<OpenProblem> for Problems {}

/// 一覧に出す範囲。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    /// 前面のタブのファイル。
    OpenFile,
    /// サーバーが知らせてきた、プロジェクトの中のすべてのファイル。
    Project,
}

const SCOPES: [(Scope, &str); 2] = [
    (Scope::OpenFile, "開いているファイル"),
    (Scope::Project, "プロジェクト"),
];

/// 一覧の 1 行。
enum Row {
    File { path: Rc<Path>, count: usize },
    Problem { path: Rc<Path>, problem: Problem },
}

pub struct Problems {
    root: PathBuf,
    scope: Scope,
    /// 前面のタブのファイル。
    open_file: Option<PathBuf>,
    language_servers: Option<ObservedServers>,
    /// 出す行。変わったら捨てて、次に描くときに作り直す。閉じている間は描かないので、
    /// 診断がいくら届いても作らない。
    rows: Option<Vec<Row>>,
    scroll_handle: UniformListScrollHandle,
    _front_tab: Subscription,
}

struct ObservedServers {
    servers: Entity<LanguageServers>,
    _changes: Subscription,
}

impl Problems {
    pub fn new(root: PathBuf, tabs: &Entity<EditorTabs>, cx: &mut Context<Self>) -> Self {
        let front_tab = cx.observe(tabs, |this, tabs, cx| {
            let path = tabs.read(cx).active_path();
            if this.open_file.as_deref() != path {
                this.open_file = path.map(Path::to_path_buf);
                if this.scope == Scope::OpenFile {
                    this.show_from_top(cx);
                }
            }
        });
        Self {
            root,
            scope: Scope::OpenFile,
            open_file: tabs.read(cx).active_path().map(Path::to_path_buf),
            language_servers: None,
            rows: None,
            scroll_handle: UniformListScrollHandle::default(),
            _front_tab: front_tab,
        }
    }

    /// 診断を読む言語サーバー。信頼を取り消したら `None`。
    pub fn set_language_servers(
        &mut self,
        servers: Option<Entity<LanguageServers>>,
        cx: &mut Context<Self>,
    ) {
        self.language_servers = servers.map(|servers| ObservedServers {
            _changes: cx.subscribe(&servers, |this, _, DiagnosticsChanged(path), cx| {
                if this.scope == Scope::Project || this.open_file.as_ref() == Some(path) {
                    this.invalidate(cx);
                }
            }),
            servers,
        });
        self.invalidate(cx);
    }

    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.rows = None;
        cx.notify();
    }

    /// 別のものに入れ替えて、先頭から出す。
    fn show_from_top(&mut self, cx: &mut Context<Self>) {
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.invalidate(cx);
    }

    fn show_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.show_from_top(cx);
        }
    }

    fn build_rows(&self, cx: &App) -> Vec<Row> {
        let Some(language) = &self.language_servers else {
            return Vec::new();
        };
        let servers = language.servers.read(cx);
        let files = match (self.scope, &self.open_file) {
            (Scope::Project, _) => servers.problems(),
            (Scope::OpenFile, Some(path)) => vec![(path.as_path(), servers.problems_in(path))],
            (Scope::OpenFile, None) => Vec::new(),
        };
        let mut rows = Vec::new();
        for (path, problems) in files {
            if problems.is_empty() {
                continue;
            }
            let path: Rc<Path> = path.into();
            rows.push(Row::File {
                path: path.clone(),
                count: problems.len(),
            });
            rows.extend(problems.into_iter().map(|problem| Row::Problem {
                path: path.clone(),
                problem,
            }));
        }
        rows
    }

    fn render_scopes(&self, cx: &Context<Self>) -> impl IntoElement {
        TabBar::new("problem-scopes")
            .segmented()
            .xsmall()
            .selected_index(
                SCOPES
                    .iter()
                    .position(|(scope, _)| *scope == self.scope)
                    .unwrap_or(0),
            )
            .children(SCOPES.map(|(_, label)| Tab::new().label(label)))
            .on_click(cx.listener(|this, ix: &usize, _, cx| this.show_scope(SCOPES[*ix].0, cx)))
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let rows = self.rows.as_deref().unwrap_or_default();
        range
            .filter_map(|ix| Some((ix, rows.get(ix)?)))
            .map(|(ix, row)| match row {
                Row::File { path, count } => self.render_file(ix, path, *count, cx),
                Row::Problem { path, problem } => Self::render_problem(ix, path, problem, cx),
            })
            .collect()
    }

    fn render_file(&self, ix: usize, path: &Path, count: usize, cx: &App) -> AnyElement {
        let shown = path.strip_prefix(&self.root).unwrap_or(path);
        let name = shown
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let dir = shown
            .parent()
            .map_or_else(String::new, |dir| dir.display().to_string());
        let muted = cx.theme().muted_foreground;
        h_flex()
            .id(row_id(ix))
            .role(Role::ListItem)
            .test_support()
            .aria_label(format!("{}、{count} 件", shown.display()))
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_2()
            .gap_2()
            .text_sm()
            .child(div().flex_none().font_semibold().child(name))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(dir),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{count} 件")),
            )
            .into_any_element()
    }

    fn render_problem(
        ix: usize,
        path: &Rc<Path>,
        problem: &Problem,
        cx: &Context<Self>,
    ) -> AnyElement {
        let diagnostic = &problem.diagnostic;
        let (severity, icon) = severity(diagnostic.severity, cx);
        let line = format!("{} 行", diagnostic.range.start.line + 1);
        let message: SharedString = diagnostic.message.clone().into();
        // 行の高さを揃えるので、続きはツールチップで見せる。
        let first_line = message.lines().next().unwrap_or_default().to_owned();
        let (path, clicked) = (path.clone(), problem.clone());
        let muted = cx.theme().muted_foreground;
        ListItem::new(row_id(ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_6()
            .pr_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(format!("{severity}、{line}、{first_line}"))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(div().flex_none().child(icon))
                    .child(div().min_w_0().truncate().child(first_line))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .children(diagnostic.source.clone()),
                    )
                    .child(div().flex_none().text_xs().text_color(muted).child(line)),
            )
            .tooltip(move |window, cx| Tooltip::new(message.clone()).build(window, cx))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(OpenProblem {
                    path: path.to_path_buf(),
                    position: clicked.diagnostic.range.start,
                    encoding: clicked.encoding,
                });
            }))
            .into_any_element()
    }

    fn empty_message(&self) -> &'static str {
        if self.scope == Scope::OpenFile && self.open_file.is_none() {
            "開いているファイルはありません"
        } else {
            "言語サーバーが知らせた問題はありません"
        }
    }
}

/// 一覧の代わりに出す文。
pub fn message(text: &'static str, cx: &App) -> impl IntoElement {
    v_flex()
        .id("problems-message")
        .role(Role::Status)
        .test_support()
        .aria_label(text)
        .size_full()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn row_id(ix: usize) -> ElementId {
    ElementId::Name(format!("problem:{ix}").into())
}

/// 重要度の名前（アイコンと色だけに頼らないよう、読み上げに使う）とアイコン。書いていなければ、
/// エディタの下線と同じく情報として扱う。
fn severity(severity: Option<DiagnosticSeverity>, cx: &App) -> (&'static str, Icon) {
    let theme = cx.theme();
    let (name, icon, color) = match severity {
        Some(DiagnosticSeverity::ERROR) => ("エラー", IconName::CircleX, theme.danger),
        Some(DiagnosticSeverity::WARNING) => ("警告", IconName::TriangleAlert, theme.warning),
        Some(DiagnosticSeverity::HINT) => ("ヒント", IconName::Info, theme.muted_foreground),
        _ => ("情報", IconName::Info, theme.info),
    };
    (name, Icon::new(icon).small().text_color(color))
}

impl Render for Problems {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rows.is_none() {
            self.rows = Some(self.build_rows(cx));
        }
        let count = self.rows.as_ref().map_or(0, Vec::len);
        let list = if count == 0 {
            message(self.empty_message(), cx).into_any_element()
        } else {
            div()
                .id("problems-list")
                .role(Role::List)
                .aria_label("問題")
                .size_full()
                .child(
                    uniform_list(
                        "problem-rows",
                        count,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            this.render_rows(range, cx)
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.scroll_handle),
                )
                .vertical_scrollbar(&self.scroll_handle)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .pb_1()
                    .child(self.render_scopes(cx)),
            )
            .child(div().flex_1().min_h_0().child(list))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use gpui_kit::component::v_flex;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement as _,
        Render, Styled as _, TestAppContext, Window, WindowBounds, WindowOptions, div, point, px,
        size,
    };
    use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};

    use super::{OpenProblem, Problems, Scope};
    use crate::editor_tabs::EditorTabs;
    use crate::lsp::LanguageServers;

    /// タブと、開いている間だけ一覧を描く、ウィンドウの役。
    struct Panel {
        tabs: Entity<EditorTabs>,
        problems: Entity<Problems>,
        open: bool,
    }

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .size_full()
                .child(div().h(px(200.)).child(self.tabs.clone()))
                .child(
                    div()
                        .h(px(300.))
                        .children(self.open.then(|| self.problems.clone())),
                )
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        root: PathBuf,
        window: AnyWindowHandle,
        panel: Entity<Panel>,
        problems: Entity<Problems>,
        tabs: Entity<EditorTabs>,
        servers: Entity<LanguageServers>,
    }

    impl Setup {
        async fn new(cx: &mut TestAppContext) -> Self {
            cx.update(gpui_kit::init);
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let tabs = cx.update(|cx| cx.new(EditorTabs::new));
            let servers = cx.update(|cx| cx.new(|_| LanguageServers::new(root.clone(), None)));
            let problems = cx.update(|cx| {
                cx.new(|cx| {
                    let mut problems = Problems::new(root.clone(), &tabs, cx);
                    problems.set_language_servers(Some(servers.clone()), cx);
                    problems
                })
            });
            let (window, panel) = cx
                .update(|cx| {
                    let (tabs, problems) = (tabs.clone(), problems.clone());
                    gpui_kit::open_window(
                        WindowOptions {
                            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                point(px(0.), px(0.)),
                                size(px(800.), px(500.)),
                            ))),
                            ..Default::default()
                        },
                        cx,
                        |_, cx| {
                            cx.new(|_| Panel {
                                tabs,
                                problems,
                                open: true,
                            })
                        },
                    )
                })
                .await
                .expect("open test window");
            Self {
                _dir: dir,
                root,
                window,
                panel,
                problems,
                tabs,
                servers,
            }
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "one\ntwo\nthree\n").unwrap();
            path
        }

        fn receive(&self, cx: &mut TestAppContext, path: &Path, diagnostics: Vec<Diagnostic>) {
            cx.update(|cx| {
                self.servers.update(cx, |servers, cx| {
                    servers.receive_for_test(path, diagnostics, cx);
                });
            });
            cx.run_until_parked();
        }

        fn show(&self, cx: &mut TestAppContext, scope: Scope) {
            cx.update(|cx| {
                self.problems
                    .update(cx, |problems, cx| problems.show_scope(scope, cx));
            });
            cx.run_until_parked();
        }

        fn open_tab(&self, cx: &mut TestAppContext, path: &Path) {
            cx.update_window(self.window, |_, window, cx| {
                self.tabs
                    .update(cx, |tabs, cx| tabs.open(path.to_path_buf(), window, cx));
            })
            .unwrap();
            crate::test_wait::wait_until(cx, |cx| {
                cx.read(|cx| self.tabs.read(cx).active_path() == Some(path))
            });
        }

        /// 描かれている行のラベル。
        fn labels(&self, cx: &mut TestAppContext) -> Vec<String> {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                (0..)
                    .map_while(|ix| window.try_find(super::row_id(ix)))
                    .filter_map(|element| element.label().map(str::to_owned))
                    .collect()
            })
            .unwrap()
        }

        /// 一覧の代わりに出ている文。
        fn message(&self, cx: &mut TestAppContext) -> Option<String> {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window
                    .try_find("problems-message")
                    .and_then(|element| element.label().map(str::to_owned))
            })
            .unwrap()
        }

        /// 行を作ってあるか。描くときにだけ作る。
        fn is_built(&self, cx: &mut TestAppContext) -> bool {
            cx.read(|cx| self.problems.read(cx).rows.is_some())
        }
    }

    fn diagnostic(line: u32, severity: DiagnosticSeverity, message: &str) -> Diagnostic {
        Diagnostic {
            range: Range::new(Position::new(line, 1), Position::new(line, 2)),
            severity: Some(severity),
            message: message.to_owned(),
            ..Default::default()
        }
    }

    #[gpui_kit::test]
    async fn the_project_lists_problems_grouped_by_file(cx: &mut TestAppContext) {
        let setup = Setup::new(cx).await;
        let (a, b) = (setup.file("src/a.rs"), setup.file("b.rs"));
        setup.receive(
            cx,
            &a,
            vec![
                diagnostic(2, DiagnosticSeverity::WARNING, "unused\ndetails"),
                diagnostic(0, DiagnosticSeverity::ERROR, "mismatched"),
            ],
        );
        setup.receive(
            cx,
            &b,
            vec![diagnostic(1, DiagnosticSeverity::HINT, "hint")],
        );

        setup.show(cx, Scope::Project);

        assert_eq!(
            setup.labels(cx),
            [
                "b.rs、1 件",
                "ヒント、2 行、hint",
                "src/a.rs、2 件",
                "エラー、1 行、mismatched",
                "警告、3 行、unused",
            ]
        );
    }

    #[gpui_kit::test]
    async fn the_open_file_scope_follows_the_front_tab(cx: &mut TestAppContext) {
        let setup = Setup::new(cx).await;
        let (a, b) = (setup.file("a.rs"), setup.file("b.rs"));
        setup.receive(cx, &a, vec![diagnostic(0, DiagnosticSeverity::ERROR, "a")]);
        assert_eq!(
            setup.message(cx).as_deref(),
            Some("開いているファイルはありません")
        );

        setup.open_tab(cx, &a);
        assert_eq!(setup.labels(cx), ["a.rs、1 件", "エラー、1 行、a"]);

        setup.open_tab(cx, &b);
        assert_eq!(setup.labels(cx), Vec::<String>::new());
        assert_eq!(
            setup.message(cx).as_deref(),
            Some("言語サーバーが知らせた問題はありません")
        );
    }

    #[gpui_kit::test]
    async fn clicking_a_problem_asks_to_open_its_position(cx: &mut TestAppContext) {
        let setup = Setup::new(cx).await;
        let a = setup.file("a.rs");
        setup.receive(cx, &a, vec![diagnostic(2, DiagnosticSeverity::ERROR, "a")]);
        setup.show(cx, Scope::Project);
        let opened = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&setup.problems, move |_, event: &OpenProblem, _| {
                opened
                    .borrow_mut()
                    .push((event.path.clone(), event.position));
            })
            .detach();
        });

        cx.update_window(setup.window, |_, window, cx| {
            window.render_frame(cx);
            // 見出しでは移動しない。
            window.click(super::row_id(0), cx);
            window.click(super::row_id(1), cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(*opened.borrow(), [(a, Position::new(2, 1))]);
    }

    #[gpui_kit::test]
    async fn only_the_visible_rows_are_drawn(cx: &mut TestAppContext) {
        let setup = Setup::new(cx).await;
        let a = setup.file("a.rs");
        let many = (0..5_000)
            .map(|line| diagnostic(line, DiagnosticSeverity::ERROR, "a"))
            .collect();
        setup.receive(cx, &a, many);
        setup.show(cx, Scope::Project);

        let drawn = setup.labels(cx).len();
        assert!((5..50).contains(&drawn), "{drawn}");
    }

    #[gpui_kit::test]
    async fn rows_are_rebuilt_only_while_the_panel_is_open_and_its_scope_changed(
        cx: &mut TestAppContext,
    ) {
        let setup = Setup::new(cx).await;
        let (a, b) = (setup.file("a.rs"), setup.file("b.rs"));
        let error = |message| vec![diagnostic(0, DiagnosticSeverity::ERROR, message)];
        let notified = Rc::new(RefCell::new(0));
        cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&setup.problems, move |_, _| *notified.borrow_mut() += 1)
                .detach();
        });
        setup.open_tab(cx, &a);

        // 前面でないファイルの診断では、描き直しを頼まない。
        *notified.borrow_mut() = 0;
        setup.receive(cx, &b, error("b"));
        assert_eq!(*notified.borrow(), 0);
        // 同じ診断が届き直したときも頼まない。
        setup.receive(cx, &a, error("a"));
        setup.receive(cx, &a, error("a"));
        assert_eq!(*notified.borrow(), 1);

        cx.update(|cx| {
            setup.panel.update(cx, |panel, cx| {
                panel.open = false;
                cx.notify();
            });
        });
        cx.run_until_parked();
        setup.receive(cx, &a, error("changed"));
        cx.update_window(setup.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        assert!(!setup.is_built(cx), "閉じている間は作らない");

        cx.update(|cx| {
            setup.panel.update(cx, |panel, cx| {
                panel.open = true;
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert_eq!(setup.labels(cx), ["a.rs、1 件", "エラー、1 行、changed"]);
    }

    #[gpui_kit::test]
    async fn without_language_servers_nothing_is_left(cx: &mut TestAppContext) {
        let setup = Setup::new(cx).await;
        let a = setup.file("a.rs");
        setup.receive(cx, &a, vec![diagnostic(0, DiagnosticSeverity::ERROR, "a")]);
        setup.show(cx, Scope::Project);
        assert_eq!(setup.labels(cx).len(), 2);

        cx.update(|cx| {
            setup
                .problems
                .update(cx, |problems, cx| problems.set_language_servers(None, cx));
        });

        assert_eq!(setup.labels(cx), Vec::<String>::new());
    }
}

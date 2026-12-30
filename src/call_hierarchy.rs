//! 呼び出し階層のツールウィンドウ。カーソルの位置の関数から、呼び出している所か、中で呼び出して
//! いるものを、開いた分だけ尋ねながら木でたどる。
//!
//! 使用箇所（[`crate::usages`]）と同じく、尋ねたときの写しを出し、その後の編集には合わせない。

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _,
    UniformListScrollHandle, Window, actions, div, px, uniform_list,
};
use lsp_types::Position;

use crate::editor_tabs::Tenure;
use crate::grouped_rows::{self, ROW_HEIGHT};
use crate::keymap;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{Call, CallDirection, Callable, LanguageServers};
use crate::usages::OpenUsage;

actions!(
    call_hierarchy,
    [
        /// カーソルの位置の関数の呼び出し階層を出す。プロジェクトのウィンドウが受ける。
        ShowCallHierarchy
    ]
);

/// 1 段の字下げ。
const INDENT: Pixels = px(16.);

fn hint(cx: &App) -> SharedString {
    match keymap::label("callHierarchy", cx) {
        Some(key) => tr_format!(
            "エディタで関数の名前にカーソルを置いて {key} を押すと、呼び出している所をたどれます",
            "Place the caret on a function name in the editor and press {key} to explore its \
             callers",
            "편집기에서 함수 이름에 커서를 두고 {key} 키를 누르면 호출하는 곳을 따라갈 수 있습니다"
        )
        .into(),
        None => tr!(
            "エディタで関数の名前にカーソルを置いて「呼び出し階層」を選ぶと、\
             呼び出している所をたどれます",
            "Place the caret on a function name in the editor and choose “Call hierarchy” to \
             explore its callers",
            "편집기에서 함수 이름에 커서를 두고 ‘호출 계층 구조’를 선택하면 호출하는 곳을 따라갈 수 \
             있습니다"
        )
        .into(),
    }
}

/// 一覧の代わりに出すこと。文は、言語が変わっても残らないよう、描くときに作る。
enum Message {
    /// 使い方。
    Hint,
    Searching,
    /// カーソルの位置に関数がない。
    NotCallable,
    Failed(String),
}

impl Message {
    fn text(&self, cx: &App) -> SharedString {
        match self {
            Self::Hint => hint(cx),
            Self::Searching => tr!(
                "カーソルの位置の関数を調べています…",
                "Looking up the function at the caret…",
                "커서 위치의 함수를 찾는 중…"
            )
            .into(),
            Self::NotCallable => tr!(
                "カーソルの位置に、呼び出しをたどれる関数がありません",
                "There is no function at the caret to show calls for",
                "커서 위치에 호출을 따라갈 수 있는 함수가 없습니다"
            )
            .into(),
            Self::Failed(reason) => tr_format!(
                "呼び出し階層を調べられません：{reason}",
                "Couldn't show the call hierarchy: {reason}",
                "호출 계층 구조를 표시할 수 없습니다: {reason}"
            )
            .into(),
        }
    }
}

/// 関数の下にあるもの。
enum Children {
    /// まだ開いていない。
    Unasked,
    /// 尋ねている。落とすと取りやめる。
    Asking {
        _task: Task<()>,
    },
    Found(Vec<usize>),
    Failed(SharedString),
}

/// 木の中の 1 つの関数。
struct Node {
    callable: Callable,
    /// 選んだときに移動する位置と、そのファイルの中で呼び出している数（根では 0）。
    target: Position,
    sites: usize,
    parent: Option<usize>,
    depth: usize,
    /// 祖先と同じ関数か。どこまでも続くので、下は開かない。
    is_recursive: bool,
    is_open: bool,
    children: Children,
}

/// 一覧の 1 行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Node(usize),
    /// 開いた関数の下に、呼び出しの代わりに出す文。
    Note(usize),
}

/// 呼び出しの木。関数は足すだけで、番号は変わらない。
struct Tree {
    nodes: Vec<Node>,
    roots: Vec<usize>,
    /// 見えている行。
    rows: Vec<Row>,
}

impl Tree {
    fn new(roots: Vec<Callable>) -> Self {
        let nodes: Vec<Node> = roots
            .into_iter()
            .map(|callable| Node {
                target: callable.position(),
                callable,
                sites: 0,
                parent: None,
                depth: 0,
                is_recursive: false,
                is_open: false,
                children: Children::Unasked,
            })
            .collect();
        let mut tree = Self {
            roots: (0..nodes.len()).collect(),
            nodes,
            rows: Vec::new(),
        };
        tree.lay_out();
        tree
    }

    /// `parent` の答えを足す。
    fn add(&mut self, parent: usize, calls: Vec<Call>, direction: CallDirection) {
        let depth = self.nodes[parent].depth + 1;
        let mut children = Vec::with_capacity(calls.len());
        for Call { callable, sites } in calls {
            // 呼び出している所は呼び出す側のファイルにあり、呼び出される側では、その宣言へ移る。
            let site = sites.first().copied();
            let target = site
                .filter(|_| direction == CallDirection::Incoming)
                .unwrap_or_else(|| callable.position());
            children.push(self.nodes.len());
            self.nodes.push(Node {
                is_recursive: self.is_ancestor(parent, &callable),
                callable,
                target,
                sites: sites.len(),
                parent: Some(parent),
                depth,
                is_open: false,
                children: Children::Unasked,
            });
        }
        self.nodes[parent].children = Children::Found(children);
        self.lay_out();
    }

    /// `node` か、その祖先が、`callable` と同じ関数か。
    fn is_ancestor(&self, node: usize, callable: &Callable) -> bool {
        std::iter::successors(Some(node), |ix| self.nodes[*ix].parent)
            .any(|ix| self.nodes[ix].callable.is_same(callable))
    }

    /// 見えている行を並べ直す。深い木でもスタックを使い切らないよう、再帰しない。
    fn lay_out(&mut self) {
        let mut rows = Vec::new();
        let mut waiting: Vec<usize> = self.roots.iter().rev().copied().collect();
        while let Some(ix) = waiting.pop() {
            rows.push(Row::Node(ix));
            let node = &self.nodes[ix];
            if !node.is_open {
                continue;
            }
            match &node.children {
                Children::Found(children) if !children.is_empty() => {
                    waiting.extend(children.iter().rev());
                }
                _ => rows.push(Row::Note(ix)),
            }
        }
        self.rows = rows;
    }
}

enum State {
    /// 一覧の代わりに文を出す。
    Message(Message),
    Found(Tree),
}

pub struct CallHierarchy {
    root: PathBuf,
    direction: CallDirection,
    state: State,
    /// 答えたサーバー。続きを尋ねる。
    servers: Option<Entity<LanguageServers>>,
    /// カーソルの位置の関数を尋ねている最中のもの。次を尋ねると捨てる。
    search: Option<Task<()>>,
    scroll_handle: UniformListScrollHandle,
}

impl EventEmitter<OpenUsage> for CallHierarchy {}

impl CallHierarchy {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            direction: CallDirection::Incoming,
            state: State::Message(Message::Hint),
            servers: None,
            search: None,
            scroll_handle: UniformListScrollHandle::default(),
        }
    }

    /// `editor` のカーソルの位置の関数を調べて、木の根にする。
    pub fn search(
        &mut self,
        servers: &Entity<LanguageServers>,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        self.servers = Some(servers.clone());
        self.show(State::Message(Message::Searching), cx);
        let editor = editor.clone();
        let answer = servers.update(cx, |servers, cx| servers.callables_at_cursor(editor, cx));
        self.search = Some(cx.spawn(async move |this, cx| {
            let found = answer.await;
            this.update(cx, |this, cx| match found {
                Ok(roots) if roots.is_empty() => {
                    this.show(State::Message(Message::NotCallable), cx);
                }
                Ok(roots) => this.show_roots(roots, cx),
                Err(error) => {
                    this.show(State::Message(Message::Failed(format!("{error:#}"))), cx);
                }
            })
            .ok();
        }));
    }

    /// 一覧を捨て、尋ねている最中なら取りやめる。
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        self.servers = None;
        self.show(State::Message(Message::Hint), cx);
    }

    fn show(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }

    /// `roots` を根にして、すぐ下まで開く。
    fn show_roots(&mut self, roots: Vec<Callable>, cx: &mut Context<Self>) {
        let count = roots.len();
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        self.show(State::Found(Tree::new(roots)), cx);
        for ix in 0..count {
            self.toggle(ix, cx);
        }
    }

    /// 同じ関数から、`direction` の向きにたどり直す。
    fn turn(&mut self, direction: CallDirection, cx: &mut Context<Self>) {
        if self.direction == direction {
            return;
        }
        self.direction = direction;
        cx.notify();
        if let State::Found(tree) = &self.state {
            let roots = tree
                .roots
                .iter()
                .map(|ix| tree.nodes[*ix].callable.clone())
                .collect();
            self.show_roots(roots, cx);
        }
    }

    /// 関数を開くか閉じる。まだ尋ねていないか、失敗していれば、開くときに尋ねる。
    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let direction = self.direction;
        let (State::Found(tree), Some(servers)) = (&mut self.state, &self.servers) else {
            return;
        };
        let Some(node) = tree.nodes.get_mut(ix).filter(|node| !node.is_recursive) else {
            return;
        };
        node.is_open = !node.is_open;
        if node.is_open && matches!(node.children, Children::Unasked | Children::Failed(_)) {
            let callable = node.callable.clone();
            let calls = servers.update(cx, |_, cx| {
                LanguageServers::calls_of(callable, direction, cx)
            });
            // 木を作り直すと落とすので、答えは必ずこの木のもの。
            let task = cx.spawn(async move |this, cx| {
                let calls = calls.await;
                this.update(cx, |this, cx| {
                    if let State::Found(tree) = &mut this.state {
                        match calls {
                            Ok(calls) => tree.add(ix, calls, direction),
                            Err(error) => {
                                tree.nodes[ix].children =
                                    Children::Failed(format!("{error:#}").into());
                            }
                        }
                        cx.notify();
                    }
                })
                .ok();
            });
            node.children = Children::Asking { _task: task };
        }
        tree.lay_out();
        cx.notify();
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let State::Found(tree) = &self.state else {
            return Vec::new();
        };
        tree.rows
            .get(range)
            .unwrap_or_default()
            .iter()
            .map(|row| match row {
                Row::Node(ix) => self.render_node(*ix, &tree.nodes[*ix], cx),
                Row::Note(ix) => self.render_note(*ix, &tree.nodes[*ix], cx),
            })
            .collect()
    }

    /// 関数を開くか閉じるボタン。
    fn render_toggle(
        ix: usize,
        is_open: bool,
        name: &SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (icon, label) = if is_open {
            (
                IconName::ChevronDown,
                tr_format!("{name} を閉じる", "Collapse {name}", "{name} 접기"),
            )
        } else {
            (
                IconName::ChevronRight,
                tr_format!("{name} を開く", "Expand {name}", "{name} 펼치기"),
            )
        };
        Button::new(ElementId::Name(format!("call-toggle:{ix}").into()))
            .ghost()
            .xsmall()
            .icon(icon)
            .accessibility_label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle(ix, cx);
            }))
    }

    fn render_node(&self, ix: usize, node: &Node, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let callable = &node.callable;
        let shown = callable
            .path
            .strip_prefix(&self.root)
            .unwrap_or(&callable.path);
        let number = u64::from(node.target.line) + 1;
        let location: SharedString = one_line(&format!("{}:{number}", shown.display())).into();
        let name: SharedString = one_line(callable.name()).into();
        let detail: Option<SharedString> = callable
            .detail()
            .map(|detail| one_line(detail).into())
            .filter(|detail: &SharedString| !detail.is_empty());
        let remark: Option<SharedString> = if node.is_recursive {
            Some(tr!("再帰", "recursive", "재귀").into())
        } else {
            let count = node.sites;
            let calls = plural(count, "call", "calls");
            (count > 1).then(|| tr_format!("{count} か所", "{count} {calls}", "{count}곳").into())
        };
        let label = [
            Some(&name),
            detail.as_ref(),
            remark.as_ref(),
            Some(&location),
        ]
        .into_iter()
        .flatten()
        .map(SharedString::as_str)
        .collect::<Vec<_>>()
        .join(tr!("、", ", ", ", "));
        let toggle = (!node.is_recursive).then(|| Self::render_toggle(ix, node.is_open, &name, cx));
        let (path, position, encoding) = (callable.path.clone(), node.target, callable.encoding);
        ListItem::new(ElementId::Name(format!("call:{ix}").into()))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_2()
            .pr_2()
            .rounded_none()
            .text_sm()
            .role(Role::TreeItem)
            .accessibility_label(label)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .pl(indent(node.depth))
                    .child(div().flex_none().size_5().children(toggle))
                    .child(
                        div()
                            .flex_none()
                            .max_w_1_2()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .child(name),
                    )
                    .children(remark.map(|remark| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.info)
                            .child(remark)
                    }))
                    .children(detail.map(|detail| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(detail)
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(location),
                    ),
            )
            .on_click(cx.listener(move |_, event, _, cx| {
                cx.emit(OpenUsage {
                    tenure: Tenure::of_click(event),
                    path: path.to_path_buf(),
                    position,
                    encoding,
                });
            }))
            .into_any_element()
    }

    /// 開いた関数の下に、呼び出しの代わりに出す文。
    fn render_note(&self, ix: usize, node: &Node, cx: &Context<Self>) -> AnyElement {
        let text: SharedString = match (&node.children, self.direction) {
            (Children::Failed(reason), _) => tr_format!(
                "調べられません：{reason}",
                "Couldn't look up the calls: {reason}",
                "확인할 수 없습니다: {reason}"
            )
            .into(),
            (Children::Found(_), CallDirection::Incoming) => tr!(
                "呼び出している所はありません",
                "No callers",
                "호출하는 곳이 없습니다"
            )
            .into(),
            (Children::Found(_), CallDirection::Outgoing) => tr!(
                "呼び出しているものはありません",
                "No calls",
                "호출하는 함수가 없습니다"
            )
            .into(),
            (Children::Unasked | Children::Asking { .. }, _) => {
                tr!("調べています…", "Looking up…", "확인하는 중…").into()
            }
        };
        h_flex()
            .id(ElementId::Name(format!("call-note:{ix}").into()))
            .role(Role::Status)
            .test_support()
            .aria_label(text.clone())
            .h(px(ROW_HEIGHT))
            .w_full()
            .pl(px(36.) + indent(node.depth + 1))
            .pr_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().min_w_0().truncate().child(text))
            .into_any_element()
    }

    fn render_directions(&self, cx: &Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, label: &'static str, direction| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .selected(self.direction == direction)
                .on_click(cx.listener(move |this, _, _, cx| this.turn(direction, cx)))
        };
        h_flex()
            .flex_none()
            .px_2()
            .pb_1()
            .gap_1()
            .child(button(
                "calls-incoming",
                tr!("呼び出し元", "Callers", "호출하는 곳"),
                CallDirection::Incoming,
            ))
            .child(button(
                "calls-outgoing",
                tr!("呼び出し先", "Callees", "호출 대상"),
                CallDirection::Outgoing,
            ))
    }
}

/// `depth` 段の字下げ。深くたどっても、名前が見えなくならないところで止める。
fn indent(depth: usize) -> Pixels {
    const DEEPEST: usize = 20;
    #[expect(clippy::cast_precision_loss, reason = "上限までの小さな数")]
    let steps = depth.min(DEEPEST) as f32;
    INDENT * steps
}

/// 改行などを含む名前も、1 行に出す。
fn one_line(text: &str) -> String {
    text.replace(char::is_control, " ").trim().to_owned()
}

/// 一覧の代わりに出す文。
pub fn message(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    grouped_rows::message("calls-message", text, cx)
}

impl Render for CallHierarchy {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = match &self.state {
            State::Message(shown) => return message(shown.text(cx), cx),
            State::Found(tree) => tree.rows.len(),
        };
        v_flex()
            .size_full()
            .child(self.render_directions(cx))
            .child(
                div()
                    .id("calls-list")
                    .role(Role::Tree)
                    .aria_label(tr!("呼び出し階層", "Call hierarchy", "호출 계층 구조"))
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "call-rows",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                this.render_rows(range, cx)
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll_handle),
                    )
                    .vertical_scrollbar(&self.scroll_handle),
            )
            .into_any_element()
    }
}

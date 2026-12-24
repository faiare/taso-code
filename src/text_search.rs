//! 検索のツールウィンドウ。プロジェクトのファイルの中身を探し、ファイルごとにまとめて並べる。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::channel::oneshot;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task,
    TestSupportExt as _, UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::editor_tabs::EditorTabs;
use crate::exclusions::Exclusions;
use crate::git::{self, GrepCancel, GrepError, GrepFile, GrepLine, GrepQuery, GrepResult};

/// 1 行の高さ。
const ROW_HEIGHT: f32 = 24.;

/// 打つのが止まってから、探し始めるまでの時間。
const SEARCH_DELAY: Duration = Duration::from_millis(250);

/// 出す行の数の上限。超えたら、探すのをやめる。
const MAX_LINES: usize = 5_000;

/// 選んだ行の、最初に一致した所へ移動する。
pub struct OpenMatch {
    pub path: PathBuf,
    /// 0 から数えた行。
    pub line: u32,
    /// 行の先頭からのバイト数。
    pub column: u32,
}

impl EventEmitter<OpenMatch> for TextSearch {}

/// 探し方の切り替え。
#[derive(Clone, Copy)]
enum Toggle {
    CaseSensitive,
    WholeWord,
    Regex,
}

impl Toggle {
    const ALL: [Self; 3] = [Self::CaseSensitive, Self::WholeWord, Self::Regex];

    /// ID・ボタンに出す記号・説明。
    fn describe(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::CaseSensitive => ("search-case", "Cc", "大文字と小文字を区別"),
            Self::WholeWord => ("search-word", "W", "単語単位"),
            Self::Regex => ("search-regex", ".*", "正規表現"),
        }
    }

    fn of(self, query: &mut GrepQuery) -> &mut bool {
        match self {
            Self::CaseSensitive => &mut query.case_sensitive,
            Self::WholeWord => &mut query.whole_word,
            Self::Regex => &mut query.regex,
        }
    }
}

/// 一覧の 1 行。値は `GrepResult` の中の番号。
#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Line { file: usize, line: usize },
}

/// 最後に終わった検索の結果。
enum Outcome {
    Found { result: GrepResult, rows: Vec<Row> },
    Failed(SharedString),
}

/// 進んでいる検索。落とすと、`git` も止める。
struct Running {
    cancel: GrepCancel,
    _task: Task<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub struct TextSearch {
    focus_handle: FocusHandle,
    root: PathBuf,
    input: Entity<InputState>,
    /// 入力欄の文と、探し方。
    query: GrepQuery,
    editor: Entity<EditorTabs>,
    exclusions: Entity<Exclusions>,
    /// 信頼したプロジェクトか。制限モードでは `git` を呼ばない。
    trusted: bool,
    running: Option<Running>,
    outcome: Option<Outcome>,
    scroll_handle: UniformListScrollHandle,
    _input_events: Subscription,
}

impl TextSearch {
    pub fn new(
        root: PathBuf,
        trusted: bool,
        editor: Entity<EditorTabs>,
        exclusions: Entity<Exclusions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("ファイルの中身を検索"));
        let input_events = cx.subscribe_in(&input, window, Self::input_event);
        Self {
            focus_handle: cx.focus_handle(),
            root,
            input,
            query: GrepQuery::default(),
            editor,
            exclusions,
            trusted,
            running: None,
            outcome: None,
            scroll_handle: UniformListScrollHandle::default(),
            _input_events: input_events,
        }
    }

    /// 信頼を取り消したら、探すのをやめて結果も捨てる。
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        if !trusted {
            self.running = None;
            self.outcome = None;
        }
        cx.notify();
    }

    /// 入力欄にフォーカスを移して、探し直す。`text` があれば、それを入れて探す。
    pub fn open(&mut self, text: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = text {
            self.query.text = if self.query.regex {
                escape(text)
            } else {
                text.to_owned()
            };
            let text = self.query.text.clone();
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.search_after(Duration::ZERO, window, cx);
    }

    fn input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.query.text = input.read(cx).value().to_string();
                self.search_after(SEARCH_DELAY, window, cx);
            }
            InputEvent::PressEnter { .. } => self.search_after(Duration::ZERO, window, cx),
            InputEvent::Focus | InputEvent::Blur => {}
        }
    }

    fn toggle(&mut self, toggle: Toggle, window: &mut Window, cx: &mut Context<Self>) {
        let on = toggle.of(&mut self.query);
        *on = !*on;
        self.search_after(Duration::ZERO, window, cx);
    }

    /// `delay` の後に探す。前の検索は、待っている途中でも探している途中でもやめる。結果が出るまでは、
    /// 前の結果を出しておく。
    fn search_after(&mut self, delay: Duration, window: &mut Window, cx: &mut Context<Self>) {
        self.running = None;
        cx.notify();
        if !self.trusted {
            return;
        }
        if self.query.text.is_empty() {
            self.outcome = None;
            return;
        }
        let cancel = GrepCancel::default();
        let (root, query) = (self.root.clone(), self.query.clone());
        let task = cx.spawn_in(window, {
            let cancel = cancel.clone();
            async move |this, cx| {
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                let Ok((saved, excluded)) = this.update_in(cx, |this, window, cx| {
                    let excluded = this
                        .exclusions
                        .update(cx, |exclusions, cx| exclusions.settled(cx));
                    (this.save_open_files(window, cx), excluded)
                }) else {
                    return;
                };
                // 保存できなかったものは、ディスクの内容で探す。
                saved.await.ok();
                let excluded = excluded.await;
                let result = cx
                    .background_spawn(async move {
                        git::grep(&root, &query, &excluded, MAX_LINES, &cancel)
                    })
                    .await;
                this.update(cx, |this, cx| this.finish(result, cx)).ok();
            }
        });
        self.running = Some(Running {
            cancel,
            _task: task,
        });
    }

    /// 開いているファイルの、待っている自動保存を済ませる。検索をやめても、始めた保存は終わらせる。
    fn save_open_files(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<()> {
        let saves = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        let (sender, receiver) = oneshot::channel();
        cx.background_spawn(async move {
            saves.await;
            sender.send(()).ok();
        })
        .detach();
        receiver
    }

    fn finish(&mut self, result: Result<GrepResult, GrepError>, cx: &mut Context<Self>) {
        self.running = None;
        self.outcome = match result {
            Ok(result) => Some(Outcome::Found {
                rows: rows(&result),
                result,
            }),
            Err(GrepError::InvalidPattern(reason)) => Some(Outcome::Failed(
                format!("正規表現が正しくありません: {}", explain(&reason)).into(),
            )),
            Err(GrepError::Failed(error)) => {
                Some(Outcome::Failed(format!("検索できません: {error}").into()))
            }
            Err(GrepError::Cancelled) => None,
        };
        self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// 見つかった数か、探している途中であること。
    fn status(&self) -> Option<SharedString> {
        if self.running.is_some() {
            return Some("検索しています…".into());
        }
        let Some(Outcome::Found { result, .. }) = &self.outcome else {
            return None;
        };
        let files = result.files.len();
        if files == 0 {
            return None;
        }
        let lines: usize = result.files.iter().map(|file| file.lines.len()).sum();
        Some(if result.truncated {
            format!("上限の {lines} 行まで（{files} ファイル）").into()
        } else {
            format!("{lines} 行（{files} ファイル）").into()
        })
    }

    /// 一覧の代わりに出す文。
    fn message(&self) -> Option<SharedString> {
        match &self.outcome {
            Some(Outcome::Failed(error)) => Some(error.clone()),
            Some(Outcome::Found { rows, .. }) if rows.is_empty() => Some("見つかりません".into()),
            Some(Outcome::Found { .. }) => None,
            None if self.running.is_some() => Some("検索しています…".into()),
            None => Some("プロジェクトのファイルの中から探す文を入れてください".into()),
        }
    }

    fn render_toolbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut query = self.query.clone();
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .pb_1()
            .child(
                div().w(px(420.)).min_w_0().child(
                    Input::new(&self.input)
                        .small()
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .cleanable(true),
                ),
            )
            .children(Toggle::ALL.map(|toggle| {
                let (id, label, description) = toggle.describe();
                let on = *toggle.of(&mut query);
                Button::new(id)
                    .ghost()
                    .small()
                    .label(label)
                    .accessibility_label(description)
                    .tooltip(description)
                    .selected(on)
                    .toggled(on)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle(toggle, window, cx)),
                    )
            }))
            .children(self.status().map(|status| {
                div()
                    .id("text-search-status")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(status.clone())
                    .px_2()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(status)
            }))
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(Outcome::Found { result, rows }) = &self.outcome else {
            return Vec::new();
        };
        range
            .filter_map(|ix| Some((ix, *rows.get(ix)?)))
            .map(|(ix, row)| match row {
                Row::File(file) => self.render_file(ix, &result.files[file], cx),
                Row::Line { file, line } => {
                    let file = &result.files[file];
                    Self::render_line(ix, &file.path, &file.lines[line], cx)
                }
            })
            .collect()
    }

    fn render_file(&self, ix: usize, file: &GrepFile, cx: &App) -> AnyElement {
        let shown = file.path.strip_prefix(&self.root).unwrap_or(&file.path);
        let name = one_line(&crate::file_ops::display_name(shown));
        let dir = shown
            .parent()
            .map_or_else(String::new, |dir| one_line(&dir.display().to_string()));
        let count = file.lines.len();
        let muted = cx.theme().muted_foreground;
        h_flex()
            .id(row_id(ix))
            .role(Role::ListItem)
            .test_support()
            .aria_label(format!("{}、{count} 行", shown.display()))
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
                    .child(format!("{count} 行")),
            )
            .into_any_element()
    }

    fn render_line(ix: usize, path: &Path, line: &GrepLine, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        // 色だけに頼らないよう、太字にもする。
        let mark = HighlightStyle {
            background_color: Some(theme.warning.opacity(0.3)),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let text = StyledText::new(line.text.clone())
            .with_highlights(line.matches.iter().map(|range| (range.clone(), mark)));
        let path = path.to_path_buf();
        let (number, column) = (line.line, line.column);
        ListItem::new(row_id(ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_2()
            .pr_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(format!("{} 行、{}", number + 1, line.text))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(
                        h_flex()
                            .flex_none()
                            .w(px(56.))
                            .justify_end()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child((number + 1).to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme.mono_font_family.clone())
                            .child(text),
                    ),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(OpenMatch {
                    path: path.clone(),
                    line: number,
                    column,
                });
            }))
            .into_any_element()
    }
}

/// 画面の中央に出す文。
pub fn message(text: impl Into<SharedString>, cx: &App) -> impl IntoElement {
    let text = text.into();
    v_flex()
        .id("text-search-message")
        .role(Role::Status)
        .test_support()
        .aria_label(text.clone())
        .size_full()
        .items_center()
        .justify_center()
        .px_4()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

fn row_id(ix: usize) -> ElementId {
    ElementId::Name(format!("match:{ix}").into())
}

/// 改行などを含む名前も、1 行に出す。
fn one_line(name: &str) -> String {
    name.replace(char::is_control, " ")
}

/// ファイルの見出しと、その行を順に並べる。
fn rows(result: &GrepResult) -> Vec<Row> {
    let mut rows = Vec::new();
    for (file, found) in result.files.iter().enumerate() {
        rows.push(Row::File(file));
        rows.extend((0..found.lines.len()).map(|line| Row::Line { file, line }));
    }
    rows
}

/// `text` そのものに一致する正規表現。
fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        if r"\^$.|?*+()[]{}".contains(ch) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// 正規表現の間違いの理由のうち、よくあるものを日本語にする。ほかは、そのまま出す。
fn explain(reason: &str) -> &str {
    match reason {
        "missing closing parenthesis" => "( に対応する ) がありません",
        "unmatched closing parenthesis" => ") に対応する ( がありません",
        "missing terminating ] for character class" => "[ に対応する ] がありません",
        "quantifier does not follow a repeatable item" => "* や + の前に、繰り返すものがありません",
        "range out of order in character class" => "[ ] の中の範囲の順が逆です",
        "\\ at end of pattern" => "末尾の \\ の後に文字がありません",
        _ => reason,
    }
}

impl Focusable for TextSearch {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = match &self.outcome {
            Some(Outcome::Found { rows, .. }) => rows.len(),
            _ => 0,
        };
        let list = if let Some(text) = self.message() {
            message(text, cx).into_any_element()
        } else {
            div()
                .id("text-search-list")
                .role(Role::List)
                .aria_label("検索の結果")
                .size_full()
                .child(
                    uniform_list(
                        "text-search-rows",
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
            .track_focus(&self.focus_handle)
            .size_full()
            .child(self.render_toolbar(cx))
            .child(div().flex_1().min_h_0().child(list))
    }
}

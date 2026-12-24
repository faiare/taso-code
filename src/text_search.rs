//! 検索のツールウィンドウ。プロジェクトのファイルの中身を探し、ファイルごとにまとめて並べる。
//! 見つかった所の置換も、ここで決める。書き換えは `Workbench` が行う。

mod captures;
mod plan;
mod replacement;
#[cfg(test)]
mod tests;

use std::fmt::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::channel::oneshot;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, StrikethroughStyle, Styled as _, StyledText, Subscription,
    Task, TestSupportExt as _, UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::editor_tabs::EditorTabs;
use crate::exclusions::Exclusions;
use crate::git::{self, GrepCancel, GrepError, GrepLine, GrepQuery, GrepResult, PathFilter};
use crate::grouped_rows::{self, ROW_HEIGHT, file_row};
use crate::notifications::Notice;

pub use plan::{Replacement, Target};
use replacement::{Preview, Replacer};

/// 打つのが止まってから、探し始めるまでの時間。
const SEARCH_DELAY: Duration = Duration::from_millis(250);

/// 出す行の数の上限。超えたら、探すのをやめる。
const MAX_LINES: usize = 5_000;

/// 知らせの中に出す、絞り込みの規則の長さの上限（文字）。
const MAX_SHOWN_FILTER: usize = 40;

/// 確認の中に出す、置換後の文の長さの上限（文字）。
const MAX_SHOWN_REPLACEMENT: usize = 60;

/// 選んだ行の、最初に一致した所へ移動する。
pub struct OpenMatch {
    pub path: PathBuf,
    /// 0 から数えた行。
    pub line: u32,
    /// 行の先頭からのバイト数。
    pub column: u32,
}

impl EventEmitter<OpenMatch> for TextSearch {}

/// 利用者の決めた置換を行う。
impl EventEmitter<Replacement> for TextSearch {}

impl EventEmitter<Notice> for TextSearch {}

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
    Found {
        result: Arc<GrepResult>,
        /// この結果を出した検索。
        query: GrepQuery,
        rows: Vec<Row>,
        scope: Scope,
    },
    Failed(SharedString),
}

/// 結果が、どこを探したものか。
struct Scope {
    /// 絞り込みの規則（見せる形）。絞っていなければ `None`。
    filter: Option<String>,
    /// 規則が指しているが、除外しているので探さなかったディレクトリ。
    excluded: Option<String>,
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
    filter_input: Entity<InputState>,
    /// 入力欄の文と、探し方。`paths` は、探すときに `filter` から決める。
    query: GrepQuery,
    /// 絞り込みの欄の文。
    filter: String,
    editor: Entity<EditorTabs>,
    exclusions: Entity<Exclusions>,
    /// 信頼したプロジェクトか。制限モードでは `git` を呼ばない。
    trusted: bool,
    running: Option<Running>,
    outcome: Option<Outcome>,
    scroll_handle: UniformListScrollHandle,
    /// 置換後の文の欄を出しているか。
    replacing: bool,
    replacement_input: Entity<InputState>,
    /// 出している結果の置き換え方。使えなければ、その理由。置換の欄を出していないか、結果が
    /// なければ `None`。
    replacer: Option<Result<Arc<Replacer>, SharedString>>,
    _input_events: [Subscription; 3],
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
        let filter_input = cx
            .new(|cx| InputState::new(window, cx).placeholder("対象を絞り込む（*.rs, src/ など）"));
        let replacement_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("置換後の文（空なら削除）"));
        let input_events = [&input, &filter_input, &replacement_input]
            .map(|input| cx.subscribe_in(input, window, Self::input_event));
        Self {
            focus_handle: cx.focus_handle(),
            root,
            input,
            filter_input,
            query: GrepQuery::default(),
            filter: String::new(),
            editor,
            exclusions,
            trusted,
            running: None,
            outcome: None,
            scroll_handle: UniformListScrollHandle::default(),
            replacing: false,
            replacement_input,
            replacer: None,
            _input_events: input_events,
        }
    }

    /// 信頼を取り消したら、探すのをやめて結果も捨てる。
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        if !trusted {
            self.running = None;
            self.set_outcome(None, cx);
        }
        cx.notify();
    }

    /// 置換後の文の欄を出すか隠す。
    pub fn set_replacing(&mut self, replacing: bool, cx: &mut Context<Self>) {
        self.replacing = replacing;
        self.update_replacer(cx);
        cx.notify();
    }

    fn set_outcome(&mut self, outcome: Option<Outcome>, cx: &mut Context<Self>) {
        self.outcome = outcome;
        self.update_replacer(cx);
    }

    fn update_replacer(&mut self, cx: &mut Context<Self>) {
        self.replacer = match &self.outcome {
            Some(Outcome::Found { query, .. }) if self.replacing => Some(
                Replacer::new(query, &self.replacement_input.read(cx).value())
                    .map(Arc::new)
                    .map_err(SharedString::from),
            ),
            _ => None,
        };
    }

    /// 置換の後に、一覧の位置を変えずに探し直す。
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search(Duration::ZERO, false, window, cx);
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

    /// `dir` の中だけに絞り込んで、[`Self::open`] と同じようにする。
    pub fn open_in(&mut self, dir: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dir.strip_prefix(&self.root).unwrap_or(dir);
        self.filter = PathFilter::text_for_dir(dir);
        let filter = self.filter.clone();
        self.filter_input
            .update(cx, |input, cx| input.set_value(filter, window, cx));
        self.open(None, window, cx);
    }

    fn input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change if *input == self.replacement_input => {
                self.update_replacer(cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } if *input == self.replacement_input => {}
            InputEvent::Change => {
                let text = input.read(cx).value().to_string();
                if *input == self.filter_input {
                    self.filter = text;
                } else {
                    self.query.text = text;
                }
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

    fn search_after(&mut self, delay: Duration, window: &mut Window, cx: &mut Context<Self>) {
        self.search(delay, true, window, cx);
    }

    /// `delay` の後に探す。前の検索は、待っている途中でも探している途中でもやめる。結果が出るまでは、
    /// 前の結果を出しておく。`to_top` なら、結果が出たら一覧の先頭を見せる。
    fn search(
        &mut self,
        delay: Duration,
        to_top: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.running = None;
        cx.notify();
        if !self.trusted {
            return;
        }
        if self.query.text.is_empty() {
            self.set_outcome(None, cx);
            return;
        }
        let cancel = GrepCancel::default();
        let (root, mut query) = (self.root.clone(), self.query.clone());
        let task = cx.spawn_in(window, {
            let cancel = cancel.clone();
            async move |this, cx| {
                if !delay.is_zero() {
                    cx.background_executor().timer(delay).await;
                }
                let Ok(Some((paths, saved, excluded))) = this.update_in(cx, |this, window, cx| {
                    let paths = match PathFilter::parse(&this.filter) {
                        Ok(paths) => paths,
                        Err(reason) => {
                            let error = format!("絞り込みの書き方が正しくありません: {reason}");
                            this.finish(Outcome::Failed(error.into()), true, cx);
                            return None;
                        }
                    };
                    let excluded = this
                        .exclusions
                        .update(cx, |exclusions, cx| exclusions.settled(cx));
                    Some((paths, this.save_open_files(window, cx), excluded))
                }) else {
                    return;
                };
                // 保存できなかったものは、ディスクの内容で探す。
                saved.await.ok();
                let excluded = excluded.await;
                query.paths = paths;
                let excluded_target = query.paths.excluded_target(&root, &excluded);
                let filtered = !query.paths.is_empty();
                let result = cx
                    .background_spawn({
                        let query = query.clone();
                        async move { git::grep(&root, &query, &excluded, MAX_LINES, &cancel) }
                    })
                    .await;
                this.update(cx, |this, cx| {
                    let scope = Scope {
                        filter: filtered.then(|| shown_filter(&this.filter)),
                        excluded: excluded_target,
                    };
                    this.finish(outcome(result, query, scope), to_top, cx);
                })
                .ok();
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

    fn finish(&mut self, outcome: Outcome, to_top: bool, cx: &mut Context<Self>) {
        self.running = None;
        self.set_outcome(Some(outcome), cx);
        if to_top {
            self.scroll_handle.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// いま置き換えられるなら、`target` の置換。探している間は、結果が欄の文と合わないので `None`。
    fn replacement(&self, target: Target) -> Option<Replacement> {
        let (Some(Ok(replacer)), Some(Outcome::Found { result, rows, .. }), None) =
            (&self.replacer, &self.outcome, &self.running)
        else {
            return None;
        };
        (self.trusted && !rows.is_empty()).then(|| Replacement {
            result: result.clone(),
            replacer: replacer.clone(),
            target,
        })
    }

    /// `target` を置き換える。すべてのときは、確かめてから行う。
    fn replace(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let Some(replacement) = self.replacement(target) else {
            return;
        };
        let result = &replacement.result;
        let is_partial = match target {
            Target::All => result.truncated,
            // 最後のファイルは、途中までしか見つけていないことがある。
            Target::File(file) => result.truncated && file + 1 == result.files.len(),
            Target::Line { .. } => false,
        };
        if is_partial {
            cx.emit(
                Notice::warning(format!(
                    "結果が上限（{MAX_LINES} 行）を超えていて、見つけていない所が残ります。\
                     対象を絞り込んでから置き換えてください。"
                ))
                .title("まとめて置き換えられません"),
            );
            return;
        }
        if target != Target::All {
            cx.emit(replacement);
            return;
        }
        let totals = replacement.totals();
        if totals.places == 0 {
            cx.emit(Notice::info("置き換えられる所がありません。"));
            return;
        }
        let new = self.replacement_input.read(cx).value();
        let action = if new.is_empty() {
            "削除します".to_owned()
        } else {
            format!("「{}」に置き換えます", shorten(&new, MAX_SHOWN_REPLACEMENT))
        };
        let mut description = format!(
            "{} か所（{} ファイル）を{action}。",
            totals.places, totals.files
        );
        if totals.refused > 0 {
            let _ = write!(
                description,
                "ほかの {} か所は、置き換えられないので残します。",
                totals.refused
            );
        }
        let description = SharedString::from(description);
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, replacement) = (this.clone(), replacement.clone());
            alert
                .title("すべて置き換えますか？")
                .description(description.clone())
                .confirm()
                .ok_text("すべて置換")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("キャンセル")
                .on_ok(move |_, _, cx| {
                    this.update(cx, |_, cx| cx.emit(replacement.clone())).ok();
                    true
                })
        });
    }

    /// 見つかった数か、探している途中であること。
    fn status(&self) -> Option<SharedString> {
        if self.running.is_some() {
            return Some("検索しています…".into());
        }
        let Some(Outcome::Found { result, scope, .. }) = &self.outcome else {
            return None;
        };
        let files = result.files.len();
        if files == 0 {
            return None;
        }
        let lines: usize = result.files.iter().map(|file| file.lines.len()).sum();
        let mut status = if result.truncated {
            format!("上限の {lines} 行まで（{files} ファイル）")
        } else {
            format!("{lines} 行（{files} ファイル）")
        };
        if let Some(filter) = &scope.filter {
            status.push_str("、絞り込み: ");
            status.push_str(filter);
        }
        Some(status.into())
    }

    /// 一覧の代わりに出す文。
    fn message(&self) -> Option<SharedString> {
        match &self.outcome {
            Some(Outcome::Failed(error)) => Some(error.clone()),
            Some(Outcome::Found { rows, scope, .. }) if rows.is_empty() => {
                Some(scope.not_found().into())
            }
            Some(Outcome::Found { .. }) => None,
            None if self.running.is_some() => Some("検索しています…".into()),
            None => Some("プロジェクトのファイルの中から探す文を入れてください".into()),
        }
    }

    fn render_filter(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("text-search-filter")
            .test_support()
            .w(px(260.))
            .min_w_0()
            .tooltip(|window, cx| {
                Tooltip::new(
                    "カンマで区切り、! で除く。例: *.rs, !*.test.ts, src/, src/**/*.ts\n\
                     名前の中の * や , などは、前に \\ を付ける",
                )
                .build(window, cx)
            })
            .child(
                Input::new(&self.filter_input)
                    .small()
                    .aria_label("検索の対象の絞り込み")
                    .prefix(
                        Icon::new(IconName::ListFilter)
                            .small()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .cleanable(true),
            )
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
            .child(
                Button::new("search-replace")
                    .ghost()
                    .small()
                    .icon(IconName::Replace)
                    .accessibility_label("置換")
                    .tooltip("置換の欄を表示")
                    .selected(self.replacing)
                    .toggled(self.replacing)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_replacing(!this.replacing, cx);
                    })),
            )
            .child(self.render_filter(cx))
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

    /// 置換後の文の欄と、すべてを置き換えるボタン。
    fn render_replacement(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let error = match &self.replacer {
            Some(Err(error)) => Some(error.clone()),
            _ => None,
        };
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .pb_1()
            .child(
                div()
                    .id("text-search-replacement")
                    .test_support()
                    .w(px(420.))
                    .min_w_0()
                    .child(
                        Input::new(&self.replacement_input)
                            .small()
                            .aria_label("置換後の文")
                            .prefix(
                                Icon::new(IconName::Replace)
                                    .small()
                                    .text_color(theme.muted_foreground),
                            )
                            .cleanable(true),
                    ),
            )
            .child(
                Button::new("replace-all")
                    .small()
                    .label("すべて置換…")
                    .disabled(self.replacement(Target::All).is_none())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.replace(Target::All, window, cx);
                    })),
            )
            .children(error.map(|error| {
                div()
                    .id("text-search-replacement-error")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(error.clone())
                    .px_2()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error)
            }))
    }

    /// 置換の欄を出している間、`row` の右に `target` を置き換えるボタンを足す。
    fn with_replace_button(
        &self,
        ix: usize,
        row: AnyElement,
        target: Target,
        description: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        if !self.replacing {
            return row;
        }
        h_flex()
            .w_full()
            .h(px(ROW_HEIGHT))
            .child(div().flex_1().min_w_0().child(row))
            .child(
                div().flex_none().pl_1().pr_4().child(
                    Button::new(ElementId::Name(format!("replace:{ix}").into()))
                        .ghost()
                        .xsmall()
                        .label("置換")
                        .accessibility_label(description)
                        .tooltip(description)
                        .disabled(self.replacement(target).is_none())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.replace(target, window, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(Outcome::Found { result, rows, .. }) = &self.outcome else {
            return Vec::new();
        };
        range
            .filter_map(|ix| Some((ix, *rows.get(ix)?)))
            .map(|(ix, row)| match row {
                Row::File(file) => {
                    let found = &result.files[file];
                    let row = file_row(row_id(ix), &self.root, &found.path, found.lines.len(), cx);
                    let target = Target::File(file);
                    self.with_replace_button(ix, row, target, "このファイルの一致を置換", cx)
                }
                Row::Line { file, line } => {
                    let found = &result.files[file];
                    let row = self.render_line(ix, &found.path, &found.lines[line], cx);
                    let target = Target::Line { file, line };
                    self.with_replace_button(ix, row, target, "この行の一致を置換", cx)
                }
            })
            .collect()
    }

    fn render_line(
        &self,
        ix: usize,
        path: &Path,
        line: &GrepLine,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        // 色だけに頼らないよう、太字にもする。
        let mark = HighlightStyle {
            background_color: Some(theme.warning.opacity(0.3)),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let number = line.line;
        let mut label = format!("{} 行、{}", number + 1, line.text);
        let mut refused = None;
        let text = if let Some(Ok(replacer)) = &self.replacer {
            let preview = Preview::new(line, &replacer.changes(line));
            if preview.after != line.text {
                let _ = write!(label, " → {}", preview.after);
            }
            if let Some(reason) = preview.refused {
                refused = Some(format!("置き換えません: {reason}"));
                let _ = write!(label, "、置き換えません: {reason}");
            }
            let removed = HighlightStyle {
                background_color: Some(theme.danger.opacity(0.2)),
                strikethrough: Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                }),
                ..HighlightStyle::default()
            };
            let added = HighlightStyle {
                background_color: Some(theme.success.opacity(0.25)),
                ..mark
            };
            let mut styles: Vec<_> = [
                (preview.removed, removed),
                (preview.added, added),
                (preview.kept, mark),
            ]
            .into_iter()
            .flat_map(|(ranges, style)| ranges.into_iter().map(move |range| (range, style)))
            .collect();
            styles.sort_by_key(|(range, _)| range.start);
            StyledText::new(preview.text).with_highlights(styles)
        } else {
            StyledText::new(line.text.clone())
                .with_highlights(line.matches.iter().map(|range| (range.clone(), mark)))
        };
        let path = path.to_path_buf();
        let column = line.column;
        ListItem::new(row_id(ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_2()
            .pr_2()
            .rounded_none()
            .text_sm()
            .role(Role::ListItem)
            .accessibility_label(label)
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
                    )
                    .children(refused.map(|reason| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.warning)
                            .child(reason)
                    })),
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

/// 一覧の代わりに出す文。
pub fn message(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    grouped_rows::message("text-search-message", text, cx)
}

impl Scope {
    /// 何も見つからなかったときの文。
    fn not_found(&self) -> String {
        match (&self.excluded, &self.filter) {
            (Some(dir), _) => format!(
                "見つかりません。「{dir}」は除外しているディレクトリなので、中を探していません\
                 （ツリーの右クリックの「除外を解除」で探せます）"
            ),
            (None, Some(filter)) => format!("見つかりません（絞り込み: {filter}）"),
            (None, None) => "見つかりません".to_owned(),
        }
    }
}

fn outcome(result: Result<GrepResult, GrepError>, query: GrepQuery, scope: Scope) -> Outcome {
    Outcome::Failed(match result {
        Ok(result) => {
            return Outcome::Found {
                rows: rows(&result),
                result: Arc::new(result),
                query,
                scope,
            };
        }
        Err(GrepError::InvalidPattern(reason)) => {
            format!("正規表現が正しくありません: {}", explain(&reason)).into()
        }
        Err(GrepError::Failed(error)) => format!("検索できません: {error}").into(),
        Err(GrepError::Cancelled) => "検索を取りやめました".into(),
    })
}

/// 絞り込みの規則を、知らせの中に出す長さにする。
fn shown_filter(filter: &str) -> String {
    shorten(filter.trim(), MAX_SHOWN_FILTER)
}

/// `text` の先頭の `max` 文字。続きがあれば「…」を付ける。
fn shorten(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

fn row_id(ix: usize) -> ElementId {
    ElementId::Name(format!("match:{ix}").into())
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
            message(text, cx)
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
            .children(self.replacing.then(|| self.render_replacement(cx)))
            .child(div().flex_1().min_h_0().child(list))
    }
}

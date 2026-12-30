//! 検索のツールウィンドウ。プロジェクトのファイルの中身を探し、ファイルごとにまとめて並べる。
//! 見つかった所の置換も、ここで決める。書き換えは `Workbench` が行う。

mod captures;
mod plan;
mod replacement;
#[cfg(test)]
mod tests;

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::channel::oneshot;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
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
    Task, TestSupportExt as _, UniformListScrollHandle, Window, div, prelude::FluentBuilder as _,
    px, uniform_list,
};

use crate::editor_tabs::{EditorTabs, Tenure};
use crate::exclusions::Exclusions;
use crate::git::{self, GrepCancel, GrepError, GrepLine, GrepQuery, GrepResult, PathFilter};
use crate::grouped_rows::{self, ROW_HEIGHT, file_row};
use crate::localization::{self, plural, tr, tr_format};
use crate::notifications::Notice;
use crate::selected_row;

use plan::Totals;
pub use plan::{Replacement, Target};
use replacement::{InvalidTemplate, Preview, Replacer};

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
    /// ダブルクリックか Enter で選んだら、タブを残す。
    pub tenure: Tenure,
}

impl EventEmitter<OpenMatch> for TextSearch {}

/// 空の入力欄で Esc を押したので、パネルを閉じる。
pub struct Dismiss;

impl EventEmitter<Dismiss> for TextSearch {}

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
            Self::CaseSensitive => (
                "search-case",
                "Cc",
                tr!("大文字と小文字を区別", "Match case", "대/소문자 구분"),
            ),
            Self::WholeWord => (
                "search-word",
                "W",
                tr!("単語単位", "Whole words", "단어 단위"),
            ),
            Self::Regex => ("search-regex", ".*", tr!("正規表現", "Regex", "정규식")),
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
    Failed(Failure),
}

/// 検索できなかった理由。
pub enum Failure {
    /// 絞り込みの書き方が正しくない。
    Filter(String),
    Search(GrepError),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Filter(reason) => f.write_str(&tr_format!(
                "絞り込みの書き方が正しくありません: {reason}",
                "Invalid filter: {reason}",
                "필터 형식이 올바르지 않습니다: {reason}"
            )),
            Self::Search(GrepError::InvalidPattern(reason)) => {
                let reason = explain(reason);
                f.write_str(&tr_format!(
                    "正規表現が正しくありません: {reason}",
                    "Invalid regex: {reason}",
                    "정규식이 올바르지 않습니다: {reason}"
                ))
            }
            Self::Search(GrepError::Failed(error)) => f.write_str(&tr_format!(
                "検索できません: {error}",
                "Couldn't search: {error}",
                "검색할 수 없습니다: {error}"
            )),
            Self::Search(GrepError::Cancelled) => f.write_str(tr!(
                "検索を取りやめました",
                "The search was cancelled",
                "검색을 취소했습니다"
            )),
        }
    }
}

/// 結果が、どこを探したものか。
struct Scope {
    /// 絞り込みの規則（見せる形）。絞っていなければ `None`。
    filter: Option<String>,
    /// 規則が指しているが、除外しているので探さなかったディレクトリ。
    excluded: Option<String>,
}

/// 進んでいる検索。落とすと、`git` も止める。
pub struct Running {
    cancel: GrepCancel,
    _task: Task<()>,
}

impl Running {
    pub fn new(cancel: GrepCancel, task: Task<()>) -> Self {
        Self {
            cancel,
            _task: task,
        }
    }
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
    /// 上下のキーで選んでいる、一致した行（`rows` の番号）。
    selected: Option<usize>,
    scroll_handle: UniformListScrollHandle,
    /// 置換後の文の欄を出しているか。
    replacing: bool,
    replacement_input: Entity<InputState>,
    /// 出している結果の置き換え方。使えなければ、その理由。置換の欄を出していないか、結果が
    /// なければ `None`。
    replacer: Option<Result<Arc<Replacer>, InvalidTemplate>>,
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
        let new_input =
            |placeholder: fn() -> &'static str, window: &mut Window, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut input = InputState::new(window, cx);
                    localization::set_placeholder(&mut input, placeholder, window, cx);
                    input
                })
            };
        let input = new_input(
            || tr!("ファイルの中身を検索", "Search in files", "파일 내용 검색"),
            window,
            cx,
        );
        let filter_input = new_input(
            || {
                tr!(
                    "対象を絞り込む（*.rs, src/ など）",
                    "Filter files (e.g. *.rs, src/)",
                    "파일 필터(예: *.rs, src/)"
                )
            },
            window,
            cx,
        );
        let replacement_input = new_input(
            || {
                tr!(
                    "置換後の文（空なら削除）",
                    "Replace with (empty to delete)",
                    "바꿀 내용(비우면 삭제)"
                )
            },
            window,
            cx,
        );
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
            selected: None,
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
        self.selected = None;
        self.update_replacer(cx);
    }

    /// 結果の行。結果がなければ空。
    fn rows(&self) -> &[Row] {
        match &self.outcome {
            Some(Outcome::Found { rows, .. }) => rows,
            _ => &[],
        }
    }

    fn update_replacer(&mut self, cx: &mut Context<Self>) {
        self.replacer = match &self.outcome {
            Some(Outcome::Found { query, .. }) if self.replacing => {
                Some(Replacer::new(query, &self.replacement_input.read(cx).value()).map(Arc::new))
            }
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
        // 押したボタンから戻して、続けて打つか、候補を選べるようにする。
        self.input.update(cx, |input, cx| input.focus(window, cx));
        self.search_after(Duration::ZERO, window, cx);
    }

    /// キーを受ける、フォーカスのある欄。変換中は、キーを変換に使うので `None`。
    fn field_for_keys(&self, window: &Window, cx: &App) -> Option<Entity<InputState>> {
        [&self.input, &self.filter_input, &self.replacement_input]
            .into_iter()
            .find(|field| field.focus_handle(cx).is_focused(window))
            .filter(|field| !field.read(cx).is_composing())
            .cloned()
    }

    /// フォーカスのある欄の文を消す。空なら、パネルを閉じるよう頼む。
    fn escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.field_for_keys(window, cx) else {
            return;
        };
        cx.stop_propagation();
        if field.read(cx).value().is_empty() {
            cx.emit(Dismiss);
        } else {
            field.update(cx, |field, cx| field.replace_all("", window, cx));
        }
    }

    /// 選んでいる行を開く。結果が欄の文と合っていないか、選べる行がなければ、待たずに探す。
    fn enter(&mut self, action: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if action.secondary || action.shift || self.field_for_keys(window, cx).is_none() {
            return;
        }
        cx.stop_propagation();
        match self.selected {
            Some(ix) if self.running.is_none() => self.open_row(ix, Tenure::Kept, cx),
            _ => self.search_after(Duration::ZERO, window, cx),
        }
    }

    fn select_previous(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.field_for_keys(window, cx).is_none() {
            return;
        }
        cx.stop_propagation();
        let rows = self.rows();
        let Some(ix) = self.selected.and_then(|ix| previous_line(rows, ix)) else {
            return;
        };
        // ファイルの最初の行なら、見出しも見せる。
        let shown = if matches!(rows[ix - 1], Row::File(_)) {
            ix - 1
        } else {
            ix
        };
        self.select(ix, shown, cx);
    }

    fn select_next(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.field_for_keys(window, cx).is_none() {
            return;
        }
        cx.stop_propagation();
        let from = self.selected.map_or(0, |ix| ix + 1);
        if let Some(ix) = next_line(self.rows(), from) {
            self.select(ix, ix, cx);
        }
    }

    /// `ix` の行を選び、`shown` の行が見えるまで一覧を送る。
    fn select(&mut self, ix: usize, shown: usize, cx: &mut Context<Self>) {
        self.selected = Some(ix);
        self.scroll_handle
            .scroll_to_item(shown, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// `ix` の行の、最初に一致した所を開くよう頼む。
    fn open_row(&mut self, ix: usize, tenure: Tenure, cx: &mut Context<Self>) {
        let Some(Outcome::Found { result, rows, .. }) = &self.outcome else {
            return;
        };
        let Some(Row::Line { file, line }) = rows.get(ix) else {
            return;
        };
        let found = &result.files[*file];
        let line = &found.lines[*line];
        cx.emit(OpenMatch {
            path: found.path.clone(),
            line: line.line,
            column: line.column,
            tenure,
        });
        self.selected = Some(ix);
        cx.notify();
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
                            this.finish(Outcome::Failed(Failure::Filter(reason)), true, cx);
                            return None;
                        }
                    };
                    let excluded = this
                        .exclusions
                        .update(cx, |exclusions, cx| exclusions.settled(cx));
                    Some((paths, save_open_files(&this.editor, window, cx), excluded))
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
        self.running = Some(Running::new(cancel, task));
    }

    fn finish(&mut self, outcome: Outcome, to_top: bool, cx: &mut Context<Self>) {
        self.running = None;
        let selected = self.selected.filter(|_| !to_top).unwrap_or(0);
        self.set_outcome(Some(outcome), cx);
        // 置換で行がなくなっても、近くを選び続ける。
        let rows = self.rows();
        self.selected = next_line(rows, selected).or_else(|| previous_line(rows, rows.len()));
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
                Notice::warning(tr_format!(
                    "結果が上限（{MAX_LINES} 行）を超えていて、見つけていない所が残ります。\
                     対象を絞り込んでから置き換えてください。",
                    "The results exceed the limit of {MAX_LINES} lines, so some matches would be \
                     missed. Narrow the search before replacing.",
                    "결과가 상한({MAX_LINES}줄)을 넘어 찾지 못한 곳이 남습니다. \
                     대상을 좁힌 뒤 바꾸세요."
                ))
                .title(tr!(
                    "まとめて置き換えられません",
                    "Couldn't replace all at once",
                    "한꺼번에 바꿀 수 없습니다"
                )),
            );
            return;
        }
        if target != Target::All {
            cx.emit(replacement);
            return;
        }
        let totals = replacement.totals();
        if totals.places == 0 {
            cx.emit(Notice::info(tr!(
                "置き換えられる所がありません。",
                "There is nothing that can be replaced.",
                "바꿀 수 있는 곳이 없습니다."
            )));
            return;
        }
        let new = shorten(
            &self.replacement_input.read(cx).value(),
            MAX_SHOWN_REPLACEMENT,
        );
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, replacement) = (this.clone(), replacement.clone());
            alert
                .title(tr!(
                    "すべて置き換えますか？",
                    "Replace all?",
                    "모두 바꾸시겠습니까?"
                ))
                .description(describe_replacement(&totals, &new))
                .confirm()
                .ok_text(tr!("すべて置換", "Replace all", "모두 바꾸기"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(tr!("キャンセル", "Cancel", "취소"))
                .on_ok(move |_, _, cx| {
                    this.update(cx, |_, cx| cx.emit(replacement.clone())).ok();
                    true
                })
        });
    }

    /// 見つかった数か、探している途中であること。
    fn status(&self) -> Option<SharedString> {
        if self.running.is_some() {
            return Some(searching().into());
        }
        let Some(Outcome::Found { result, scope, .. }) = &self.outcome else {
            return None;
        };
        let files = result.files.len();
        if files == 0 {
            return None;
        }
        let lines: usize = result.files.iter().map(|file| file.lines.len()).sum();
        let lines_noun = plural(lines, "line", "lines");
        let files_noun = plural(files, "file", "files");
        let found = if result.truncated {
            tr_format!(
                "上限の {lines} 行まで（{files} ファイル）",
                "First {lines} {lines_noun} in {files} {files_noun} (limit reached)",
                "상한인 {lines}줄까지(파일 {files}개)"
            )
        } else {
            tr_format!(
                "{lines} 行（{files} ファイル）",
                "{lines} {lines_noun} in {files} {files_noun}",
                "{lines}줄(파일 {files}개)"
            )
        };
        let status = match &scope.filter {
            Some(filter) => tr_format!(
                "{found}、絞り込み: {filter}",
                "{found}, filter: {filter}",
                "{found}, 필터: {filter}"
            ),
            None => found,
        };
        Some(status.into())
    }

    /// 一覧の代わりに出す文。
    fn message(&self) -> Option<SharedString> {
        match &self.outcome {
            Some(Outcome::Failed(failure)) => Some(failure.to_string().into()),
            Some(Outcome::Found { rows, scope, .. }) if rows.is_empty() => {
                Some(scope.not_found().into())
            }
            Some(Outcome::Found { .. }) => None,
            None if self.running.is_some() => Some(searching().into()),
            None => Some(
                tr!(
                    "プロジェクトのファイルの中から探す文を入れてください",
                    "Enter text to find in the project's files",
                    "프로젝트 파일에서 찾을 텍스트를 입력하세요"
                )
                .into(),
            ),
        }
    }

    fn render_filter(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("text-search-filter")
            .test_support()
            .w(px(260.))
            .min_w_0()
            .tooltip(|window, cx| {
                Tooltip::new(tr!(
                    "カンマで区切り、! で除く。例: *.rs, !*.test.ts, src/, src/**/*.ts\n\
                     名前の中の * や , などは、前に \\ を付ける",
                    "Separate with commas; ! excludes. Example: *.rs, !*.test.ts, src/, src/**/*.ts\n\
                     Put \\ before characters such as * and , that are part of a name",
                    "쉼표로 구분하고 !로 제외합니다. 예: *.rs, !*.test.ts, src/, src/**/*.ts\n\
                     이름에 포함된 *나 , 등의 앞에는 \\를 붙입니다"
                ))
                .build(window, cx)
            })
            .child(
                Input::new(&self.filter_input)
                    .small()
                    .aria_label(tr!("検索の対象の絞り込み", "Filter files to search", "검색 대상 필터"))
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
                    .accessibility_label(tr!("置換", "Replace", "바꾸기"))
                    .tooltip(tr!(
                        "置換の欄を表示",
                        "Show the replace field",
                        "바꾸기 입력란 표시"
                    ))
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
            Some(Err(error)) => Some(SharedString::from(error.to_string())),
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
                            .aria_label(tr!("置換後の文", "Replace with", "바꿀 내용"))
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
                    .label(tr!("すべて置換…", "Replace all…", "모두 바꾸기…"))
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
                        .label(tr!("置換", "Replace", "바꾸기"))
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

    fn render_rows(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.focus_handle.contains_focused(window, cx);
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
                    let description = tr!(
                        "このファイルの一致を置換",
                        "Replace the matches in this file",
                        "이 파일의 일치 항목 바꾸기"
                    );
                    self.with_replace_button(ix, row, target, description, cx)
                }
                Row::Line { file, line } => {
                    let found = &result.files[file];
                    let row = self.render_line(ix, &found.lines[line], focused, cx);
                    let target = Target::Line { file, line };
                    let description = tr!(
                        "この行の一致を置換",
                        "Replace the matches on this line",
                        "이 줄의 일치 항목 바꾸기"
                    );
                    self.with_replace_button(ix, row, target, description, cx)
                }
            })
            .collect()
    }

    fn render_line(
        &self,
        ix: usize,
        line: &GrepLine,
        focused: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        // 色だけに頼らないよう、太字にもする。
        let mark = HighlightStyle {
            background_color: Some(theme.warning.opacity(0.3)),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let (shown_number, line_text) = (line.line + 1, &line.text);
        let mut label = tr_format!(
            "{shown_number} 行、{line_text}",
            "Line {shown_number}, {line_text}",
            "{shown_number}줄, {line_text}"
        );
        let mut refused = None;
        let text = if let Some(Ok(replacer)) = &self.replacer {
            let preview = Preview::new(line, &replacer.changes(line));
            if preview.after != line.text {
                label.push_str(" → ");
                label.push_str(&preview.after);
            }
            if let Some(reason) = preview.refused {
                let text = tr_format!(
                    "置き換えません: {reason}",
                    "Not replaced: {reason}",
                    "바꾸지 않음: {reason}"
                );
                label.push_str(tr!("、", ", ", ", "));
                label.push_str(&text);
                refused = Some(text);
            }
            styled_preview(preview, mark, cx)
        } else {
            StyledText::new(line.text.clone())
                .with_highlights(line.matches.iter().map(|range| (range.clone(), mark)))
        };
        let selected = self.selected == Some(ix);
        ListItem::new(row_id(ix))
            .h(px(ROW_HEIGHT))
            .w_full()
            .py_0()
            .pl_2()
            .pr_2()
            .rounded_none()
            .text_sm()
            .when(selected, |item| selected_row::highlight(item, focused, cx))
            .role(Role::ListItem)
            .accessibility_label(label)
            .aria_selected(selected)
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
                            .child(shown_number.to_string()),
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
            .on_click(cx.listener(move |this, event, _, cx| {
                this.open_row(ix, Tenure::of_click(event), cx);
            }))
            .into_any_element()
    }
}

/// 置換後の形を並べた行。置き換えない一致は `mark` で示す。
fn styled_preview(preview: Preview, mark: HighlightStyle, cx: &App) -> StyledText {
    let theme = cx.theme();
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
}

/// 開いているファイルの、待っている自動保存を済ませる。検索をやめても、始めた保存は終わらせる。
pub fn save_open_files(
    editor: &Entity<EditorTabs>,
    window: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<()> {
    let saves = editor.update(cx, |editor, cx| editor.flush(window, cx));
    let (sender, receiver) = oneshot::channel();
    cx.background_spawn(async move {
        saves.await;
        sender.send(()).ok();
    })
    .detach();
    receiver
}

/// 一覧の代わりに出す文。
pub fn message(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    grouped_rows::message("text-search-message", text, cx)
}

impl Scope {
    /// 何も見つからなかったときの文。
    fn not_found(&self) -> String {
        match (&self.excluded, &self.filter) {
            (Some(dir), _) => tr_format!(
                "見つかりません。「{dir}」は除外しているディレクトリなので、中を探していません\
                 （ツリーの右クリックの「除外を解除」で探せます）",
                "No matches. “{dir}” is an excluded directory, so it was not searched (to search \
                 it, right-click it in the tree and choose “Cancel exclusion”)",
                "찾을 수 없습니다. ‘{dir}’은(는) 제외한 디렉터리라서 검색하지 않았습니다\
                 (트리에서 마우스 오른쪽 버튼으로 클릭하고 ‘제외 취소’를 선택하면 검색할 수 있습니다)"
            ),
            (None, Some(filter)) => tr_format!(
                "見つかりません（絞り込み: {filter}）",
                "No matches (filter: {filter})",
                "찾을 수 없습니다(필터: {filter})"
            ),
            (None, None) => tr!("見つかりません", "No matches", "찾을 수 없습니다").to_owned(),
        }
    }
}

fn outcome(result: Result<GrepResult, GrepError>, query: GrepQuery, scope: Scope) -> Outcome {
    match result {
        Ok(result) => Outcome::Found {
            rows: rows(&result),
            result: Arc::new(result),
            query,
            scope,
        },
        Err(error) => Outcome::Failed(Failure::Search(error)),
    }
}

fn searching() -> &'static str {
    tr!("検索しています…", "Searching…", "검색 중…")
}

/// すべてを `new`（空なら削除）に置き換える前に確かめる文。
fn describe_replacement(totals: &Totals, new: &str) -> String {
    let Totals {
        places,
        files,
        refused,
    } = totals;
    let matches = plural(*places, "match", "matches");
    let files_noun = plural(*files, "file", "files");
    let mut text = if new.is_empty() {
        tr_format!(
            "{places} か所（{files} ファイル）を削除します。",
            "{places} {matches} in {files} {files_noun} will be deleted.",
            "파일 {files}개에서 {places}곳을 삭제합니다."
        )
    } else {
        tr_format!(
            "{places} か所（{files} ファイル）を「{new}」に置き換えます。",
            "{places} {matches} in {files} {files_noun} will be replaced with “{new}”.",
            "파일 {files}개에서 {places}곳을 ‘{new}’(으)로 바꿉니다."
        )
    };
    if *refused > 0 {
        let matches = plural(*refused, "match", "matches");
        text.push_str(&tr_format!(
            "ほかの {refused} か所は、置き換えられないので残します。",
            " {refused} other {matches} can't be replaced and will be left as is.",
            " 다른 {refused}곳은 바꿀 수 없어 그대로 둡니다."
        ));
    }
    text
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

/// `from` か、その後の、最初の一致した行。
fn next_line(rows: &[Row], from: usize) -> Option<usize> {
    (from..rows.len()).find(|ix| matches!(rows[*ix], Row::Line { .. }))
}

/// `before` より前の、最後の一致した行。
fn previous_line(rows: &[Row], before: usize) -> Option<usize> {
    (0..before)
        .rev()
        .find(|ix| matches!(rows[*ix], Row::Line { .. }))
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

/// 正規表現の間違いの理由のうち、よくあるものを画面の言語にする。ほかは、そのまま出す。
fn explain(reason: &str) -> &str {
    match reason {
        "missing closing parenthesis" => tr!(
            "( に対応する ) がありません",
            "( has no matching )",
            "(에 대응하는 )가 없습니다"
        ),
        "unmatched closing parenthesis" => tr!(
            ") に対応する ( がありません",
            ") has no matching (",
            ")에 대응하는 (가 없습니다"
        ),
        "missing terminating ] for character class" => tr!(
            "[ に対応する ] がありません",
            "[ has no matching ]",
            "[에 대응하는 ]가 없습니다"
        ),
        "quantifier does not follow a repeatable item" => tr!(
            "* や + の前に、繰り返すものがありません",
            "there is nothing to repeat before * or +",
            "*나 + 앞에 반복할 항목이 없습니다"
        ),
        "range out of order in character class" => tr!(
            "[ ] の中の範囲の順が逆です",
            "a range inside [ ] is out of order",
            "[ ] 안의 범위 순서가 거꾸로입니다"
        ),
        "\\ at end of pattern" => tr!(
            "末尾の \\ の後に文字がありません",
            "there is nothing after the \\ at the end",
            "끝의 \\ 뒤에 문자가 없습니다"
        ),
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
        let count = self.rows().len();
        let list = if let Some(text) = self.message() {
            message(text, cx)
        } else {
            div()
                .id("text-search-list")
                .role(Role::List)
                .aria_label(tr!("検索の結果", "Search results", "검색 결과"))
                .size_full()
                .child(
                    uniform_list(
                        "text-search-rows",
                        count,
                        cx.processor(|this, range: Range<usize>, window, cx| {
                            this.render_rows(range, window, cx)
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
            // 入力欄より先に受ける（欄は、上下のキーをカーソルの移動に使う）。
            .capture_action(cx.listener(Self::escape))
            .capture_action(cx.listener(Self::enter))
            .capture_action(cx.listener(Self::select_previous))
            .capture_action(cx.listener(Self::select_next))
            .size_full()
            .child(self.render_toolbar(cx))
            .children(self.replacing.then(|| self.render_replacement(cx)))
            .child(div().flex_1().min_h_0().child(list))
    }
}

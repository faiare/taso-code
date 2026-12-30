//! ローカル履歴のタブ。左に残してある版を並べ、右で選んだ版といまの内容を比べて戻す。
//!
//! 1 つのファイルの版を並べるものと、削除したファイルを並べるものがある。いまの内容は、開いていれば
//! エディタの本文、開いていなければディスクのファイル。変わったら、描くときに読み直す（見えない間は
//! 何もしない）。

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    DiffFile, DiffGutterMarker, DiffLinePosition, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollStrategy,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, UniformListScrollHandle, WeakEntity, Window, div, px, uniform_list,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::{LocalHistory, Reason, RestoreFileError, Version, is_missing};
use crate::diff_view::{change_button, side_by_side};
use crate::document::{self, LoadError};
use crate::editor_tabs::{EditorTabs, EditorTabsEvent};
use crate::file_ops::{display_name, rebase};
use crate::file_watcher::FileChanges;
use crate::git_log::{SelectNext, SelectPrevious};
use crate::grouped_rows::message;
use crate::languages;
use crate::line_hunks::{Hunk, Lines, hunks_within};
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use crate::selected_row::highlight;
use crate::shutdown;

/// 版の一覧のキーの文脈。
pub const CONTEXT: &str = "LocalHistory";

const ROW_HEIGHT: f32 = 40.;

/// 編集が止まってから比べ直すまでの時間。
const SETTLE_DELAY: Duration = Duration::from_millis(200);

/// 比べる時間の上限。
const TIME_LIMIT: Duration = Duration::from_millis(200);

/// いまの内容がこれより大きければ、並べて比べない（丸ごと戻すことはできる）。
const MAX_COMPARED_BYTES: usize = 4 * 1024 * 1024;

/// 比較の部品に渡す名前。見出しは出さないので、行の場所を表すためだけに使う。
const DIFF_PATH: &str = "file";

/// 何の版を並べるか。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    File(PathBuf),
    /// 版があって、いまはないファイル。
    Deleted,
}

pub struct LocalHistoryView {
    target: Target,
    history: LocalHistory,
    editor: WeakEntity<EditorTabs>,
    versions: Rc<[Version]>,
    selected: Option<Version>,
    content: Content,
    /// 出している比較の元。同じなら、スクロールの位置などを保つために作り直さない。
    shown: Option<Shown>,
    /// 読み直すのを待っているか。描くときに始める。
    stale: Option<Duration>,
    load: Option<Task<()>>,
    /// 戻すために開いている途中のファイル。
    opening: Option<Restoring>,
    /// 開いているエディタの編集の購読。
    edits: Option<Subscription>,
    focus_handle: FocusHandle,
    list_focus: FocusHandle,
    scroll_handle: UniformListScrollHandle,
    _editor_events: Option<Subscription>,
}

enum Content {
    Loading,
    /// 並べる版がない。
    Empty,
    Diff(Entity<DiffState>),
    Same,
    TooLarge,
    Failed(SharedString),
}

/// 比べている 2 つの内容。
struct Shown {
    version: Version,
    old: Rc<str>,
    /// いまの内容。ファイルがなければ `None`。
    current: Option<Rc<str>>,
    hunks: Rc<[Hunk]>,
}

/// ファイルの内容を `before` から `after` にする途中。
struct Restoring {
    path: PathBuf,
    before: Rc<str>,
    after: String,
}

/// 読み直した結果。
struct Loaded {
    versions: Vec<Version>,
    compared: Option<Compared>,
}

struct Compared {
    version: Version,
    result: Result<Comparison, String>,
}

struct Comparison {
    old: String,
    current: Option<String>,
    hunks: Vec<Hunk>,
    /// 並べる行。同じ内容か、大きすぎれば `None`。
    file: Option<DiffFile>,
}

impl LocalHistoryView {
    pub fn new(
        target: Target,
        history: LocalHistory,
        editor: WeakEntity<EditorTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor_events = editor
            .upgrade()
            .map(|editor| cx.subscribe_in(&editor, window, Self::editor_event));
        Self {
            target,
            history,
            editor,
            versions: Rc::new([]),
            selected: None,
            content: Content::Loading,
            shown: None,
            stale: Some(Duration::ZERO),
            load: None,
            opening: None,
            edits: None,
            focus_handle: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            scroll_handle: UniformListScrollHandle::default(),
            _editor_events: editor_events,
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    /// タブに出す名前。
    pub fn title(&self) -> SharedString {
        match &self.target {
            Target::File(path) => {
                let name = display_name(path);
                tr_format!(
                    "{name}（ローカル履歴）",
                    "{name} (local history)",
                    "{name}(로컬 기록)"
                )
                .into()
            }
            Target::Deleted => deleted_title().into(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.list_focus.focus(window, cx);
    }

    /// `from` が `to` に移った。
    pub fn path_renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        if let Target::File(path) = &mut self.target
            && let Some(moved) = rebase(path, from, to)
        {
            *path = moved;
        }
        self.refresh_after(SETTLE_DELAY, cx);
    }

    /// ディスクのファイルが変わった。
    pub fn files_changed(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        let is_touched = changes.needs_rescan()
            || match &self.target {
                Target::File(path) => path
                    .ancestors()
                    .any(|ancestor| changes.paths().contains(ancestor)),
                Target::Deleted => true,
            };
        if is_touched {
            self.refresh_after(SETTLE_DELAY, cx);
        }
    }

    fn editor_event(
        &mut self,
        _: &Entity<EditorTabs>,
        event: &EditorTabsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            EditorTabsEvent::Opened { path, editor } => {
                if let Some(restoring) = self.opening.take_if(|opening| opening.path == *path) {
                    let done = EditorTabs::replace_text(
                        editor,
                        &restoring.before,
                        &restoring.after,
                        window,
                        cx,
                    );
                    if !done {
                        self.warn_changed(cx);
                    }
                }
            }
            EditorTabsEvent::Saved(_) | EditorTabsEvent::Closed(_) => {}
            _ => return,
        }
        self.refresh_after(SETTLE_DELAY, cx);
    }

    /// `delay` の間、次の変化がなければ読み直す。見えていなければ、見えたときに読み直す。
    fn refresh_after(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.stale = Some(delay);
        cx.notify();
    }

    /// 比べるファイル。並べる版がなければ `None`。
    fn compared_path(&self) -> Option<PathBuf> {
        match &self.target {
            Target::File(path) => Some(path.clone()),
            Target::Deleted => Some(self.selected.as_ref()?.path().to_path_buf()),
        }
    }

    fn start_loading(&mut self, delay: Duration, window: &mut Window, cx: &mut Context<Self>) {
        self.load = Some(cx.spawn_in(window, async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok(loading) = this.update(cx, |this, cx| {
                let current = this.follow_editor(cx);
                let (target, history) = (this.target.clone(), this.history.clone());
                let selected = this.selected.clone();
                cx.background_spawn(async move { read(&target, &history, selected, current) })
            }) else {
                return;
            };
            let loaded = loading.await;
            this.update_in(cx, |this, window, cx| {
                this.load = None;
                this.show(loaded, window, cx);
            })
            .ok();
        }));
    }

    /// 比べるファイルを開いているエディタの編集を見張り、その本文を返す。
    fn follow_editor(&mut self, cx: &mut Context<Self>) -> Option<(PathBuf, String)> {
        self.edits = None;
        let path = self.compared_path()?;
        let state = self.editor.upgrade()?.read(cx).editor_of(&path)?;
        self.edits = Some(cx.subscribe(&state, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_after(SETTLE_DELAY, cx);
            }
        }));
        let text = state.read(cx).value().to_string();
        Some((path, text))
    }

    fn show(&mut self, loaded: io::Result<Loaded>, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Loaded { versions, compared } = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                self.shown = None;
                self.set_content(Content::Failed(error.to_string().into()), window, cx);
                return;
            }
        };
        self.versions = versions.into();
        let Some(Compared { version, result }) = compared else {
            self.selected = None;
            self.shown = None;
            self.set_content(Content::Empty, window, cx);
            return;
        };
        let was_following = self.compared_path();
        self.selected = Some(version.clone());
        if self.compared_path() != was_following {
            // 初めて選んだファイルを、エディタで開いているかもしれない。
            self.stale = Some(Duration::ZERO);
        }
        let comparison = match result {
            Ok(comparison) => comparison,
            Err(error) => {
                self.shown = None;
                self.set_content(Content::Failed(error.into()), window, cx);
                return;
            }
        };
        let is_same = self.shown.as_ref().is_some_and(|shown| {
            *shown.old == *comparison.old
                && shown.current.as_deref() == comparison.current.as_deref()
        });
        if is_same {
            if let Some(shown) = &mut self.shown {
                shown.version = version;
            }
            return;
        }
        let kept_side = self
            .shown
            .as_ref()
            .is_some_and(|shown| *shown.old == *comparison.old);
        let is_equal = comparison.current.as_deref() == Some(&*comparison.old);
        self.shown = Some(Shown {
            version,
            old: comparison.old.into(),
            current: comparison.current.map(Into::into),
            hunks: comparison.hunks.into(),
        });
        match comparison.file {
            Some(file) => self.show_diff(file, kept_side, window, cx),
            None if is_equal => self.set_content(Content::Same, window, cx),
            None => self.set_content(Content::TooLarge, window, cx),
        }
    }

    /// 比較を出す。`kept_side` なら、同じ版を比べ直しただけなので、見ていたあたりの変更を出し直す。
    fn show_diff(
        &mut self,
        file: DiffFile,
        kept_side: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Content::Diff(diff) = &self.content else {
            let diff = cx.new(|cx| DiffState::new([file], cx).with_mode(DiffMode::Split));
            self.set_content(Content::Diff(diff), window, cx);
            return;
        };
        // 部品は先頭に戻す。
        let line = diff
            .read(cx)
            .top_visible_line(DiffSide::Original)
            .filter(|_| kept_side)
            .map(|position| position.line());
        let reveal = line.zip(self.shown.as_ref()).and_then(|(line, shown)| {
            let at = shown
                .hunks
                .iter()
                .position(|hunk| line <= hunk.old.end.max(hunk.old.start + 1))
                .or(shown.hunks.len().checked_sub(1))?;
            (at > 0).then(|| hunk_start(&shown.hunks[at]))
        });
        diff.update(cx, |diff, cx| {
            diff.set_files([file], cx);
            if let Some(position) = reveal {
                diff.scroll_to_line(position, cx);
            }
        });
    }

    /// 中身を入れ替える。消える比較にフォーカスがあれば、一覧に移す。
    fn set_content(&mut self, content: Content, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.contains_focused(window, cx);
        self.content = content;
        if focused {
            self.focus(window, cx);
        }
        cx.notify();
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(version) = self.versions.get(ix) else {
            return;
        };
        if self.selected.as_ref() != Some(version) {
            self.selected = Some(version.clone());
            self.scroll_handle
                .scroll_to_item(ix, ScrollStrategy::Nearest);
            self.refresh_after(Duration::ZERO, cx);
        }
    }

    fn selected_ix(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.versions.iter().position(|version| version == selected)
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected_ix().map_or(0, |ix| ix.saturating_sub(1)), cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected_ix().map_or(0, |ix| ix + 1), cx);
    }

    /// 比べている版が、選んでいる版か。選び直した直後は、まだ前の版を比べている。
    fn shown_selected(&self) -> Option<&Shown> {
        let shown = self.shown.as_ref()?;
        (Some(&shown.version) == self.selected.as_ref()).then_some(shown)
    }

    /// 選んでいる版の内容に、丸ごと戻す。ファイルがなければ作る。
    fn restore_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_selected() else {
            return;
        };
        match &shown.current {
            Some(current) => {
                let (before, after) = (current.clone(), shown.old.to_string());
                self.replace(before, after, window, cx);
            }
            None => self.restore_file(shown.version.clone(), window, cx),
        }
    }

    /// 比べている版の塊 `hunk` だけを戻す。
    fn restore_hunk(&mut self, hunk: &Hunk, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_selected() else {
            return;
        };
        // 押すまでの間に比べ直していたら、違う行を戻さない。
        let Some(current) = shown.current.clone().filter(|_| shown.hunks.contains(hunk)) else {
            return;
        };
        let after = with_hunk_restored(&shown.old, &current, hunk);
        self.replace(current, after, window, cx);
    }

    /// 比べているファイルの内容を、`before` のままなら `after` にする。いまの内容も版として残す。
    fn replace(
        &mut self,
        before: Rc<str>,
        after: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(path), Some(editor)) = (self.compared_path(), self.editor.upgrade()) else {
            return;
        };
        self.history
            .keep_later(path.clone(), before.to_string(), Reason::Restore, cx);
        let Some(state) = editor.read(cx).editor_of(&path) else {
            self.opening = Some(Restoring {
                path: path.clone(),
                before,
                after,
            });
            editor.update(cx, |editor, cx| editor.open(path, window, cx));
            return;
        };
        if !EditorTabs::replace_text(&state, &before, &after, window, cx) {
            self.warn_changed(cx);
        }
        self.refresh_after(SETTLE_DELAY, cx);
    }

    /// なくなったファイルを、`version` の内容で作り直して開く。
    fn restore_file(&mut self, version: Version, window: &mut Window, cx: &mut Context<Self>) {
        let history = self.history.clone();
        let writing = shutdown::of(cx).hold();
        cx.spawn_in(window, async move |this, cx| {
            let path = version.path().to_path_buf();
            let result = cx
                .background_spawn(async move {
                    let _writing = writing;
                    history.restore_file(&version)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        this.editor
                            .update(cx, |editor, cx| editor.open(path, window, cx))
                            .ok();
                    }
                    Err(error) => {
                        let name = display_name(&path);
                        let notice = Notice::error(error.message()).title(tr_format!(
                            "{name} を戻せません",
                            "Couldn't restore {name}",
                            "{name}을(를) 복원할 수 없습니다"
                        ));
                        this.tell(notice, cx);
                    }
                }
                this.refresh_after(Duration::ZERO, cx);
            })
            .ok();
        })
        .detach();
    }

    fn warn_changed(&self, cx: &mut Context<Self>) {
        self.tell(
            Notice::warning(tr!(
                "比べた後にファイルの内容が変わったので、戻しませんでした。比べ直した結果を確かめて、もう一度行ってください。",
                "The file changed after it was compared, so nothing was restored. Check the updated diff and try again.",
                "비교한 뒤 파일 내용이 바뀌어 되돌리지 않았습니다. 다시 비교한 결과를 확인하고 다시 시도하세요."
            )),
            cx,
        );
    }

    fn tell(&self, notice: Notice, cx: &mut Context<Self>) {
        self.editor.update(cx, |_, cx| cx.emit(notice)).ok();
    }

    fn render_rows(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let selected = self.selected_ix();
        let focused = self.list_focus.contains_focused(window, cx);
        range
            .filter_map(|ix| {
                let version = self.versions.get(ix)?;
                let (first, second) = match &self.target {
                    Target::File(_) => (date(version), version.reason().label().to_owned()),
                    Target::Deleted => {
                        let path = version.path();
                        let path = path.strip_prefix(self.history.root()).unwrap_or(path);
                        (path.display().to_string(), date(version))
                    }
                };
                let item = ListItem::new(ElementId::Name(format!("local-history:{ix}").into()))
                    .h(px(ROW_HEIGHT))
                    .w_full()
                    .py_0()
                    .px_2()
                    .rounded_none()
                    .role(Role::ListItem)
                    .accessibility_label(tr_format!(
                        "{first}、{second}",
                        "{first}, {second}",
                        "{first}, {second}"
                    ))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().truncate().text_sm().child(first))
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(second),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.list_focus.focus(window, cx);
                        this.select(ix, cx);
                    }));
                let item = if selected == Some(ix) {
                    highlight(item, focused, cx)
                } else {
                    item
                };
                Some(item.into_any_element())
            })
            .collect()
    }

    fn render_list(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("local-history-list")
            .key_context(CONTEXT)
            .track_focus(&self.list_focus)
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .role(Role::List)
            .aria_label(self.title())
            .flex_none()
            .w_1_3()
            .max_w(px(240.))
            .h_full()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                uniform_list(
                    "local-history-rows",
                    self.versions.len(),
                    cx.processor(|this, range: Range<usize>, window, cx| {
                        this.render_rows(range, window, cx)
                    }),
                )
                .size_full()
                .track_scroll(&self.scroll_handle),
            )
            .vertical_scrollbar(&self.scroll_handle)
    }

    /// 左右の内容の見出しと、変更の間を移るボタン・戻すボタン。
    fn render_header(&self, shown: &Shown, cx: &Context<Self>) -> impl IntoElement {
        let side = |name: SharedString| {
            h_flex()
                .flex_1()
                .px_2()
                .child(div().flex_1().min_w_0().truncate().child(name))
        };
        let current = if shown.current.is_some() {
            tr!("いまの内容", "Current contents", "현재 내용")
        } else {
            tr!("なし", "None", "없음")
        };
        let restore = if shown.current.is_some() {
            tr!(
                "この版に戻す",
                "Restore this version",
                "이 버전으로 되돌리기"
            )
        } else {
            tr!("ファイルを戻す", "Restore file", "파일 복원")
        };
        let moves = match &self.content {
            Content::Diff(diff) if shown.current.is_some() => vec![
                change_button(
                    "previous-change",
                    IconName::ArrowUp,
                    tr!("前の変更", "Previous change", "이전 변경 사항"),
                    diff,
                    DiffState::previous_change,
                ),
                change_button(
                    "next-change",
                    IconName::ArrowDown,
                    tr!("次の変更", "Next change", "다음 변경 사항"),
                    diff,
                    DiffState::next_change,
                ),
            ],
            _ => Vec::new(),
        };
        let can_restore = !matches!(self.content, Content::Same);
        let buttons = h_flex()
            .flex_none()
            .pr_1()
            .children(moves)
            .children(can_restore.then(|| {
                Button::new("restore-version")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Undo2)
                    .label(restore)
                    .on_click(cx.listener(|this, _, window, cx| this.restore_version(window, cx)))
            }));
        h_flex()
            .flex_none()
            .h_8()
            .w_full()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_sm()
            // 狭くてボタンが入らなければ、左の日時（一覧にも出ている）を縮める。
            .child(side(date(&shown.version).into()).min_w_0().overflow_hidden())
            .child(side(current.into()).child(buttons))
    }

    fn render_content(&self, cx: &Context<Self>) -> AnyElement {
        let text: SharedString = match &self.content {
            Content::Diff(diff) => {
                let hunks = self
                    .shown
                    .as_ref()
                    .filter(|shown| shown.current.is_some())
                    .map(|shown| shown.hunks.clone());
                let diff = side_by_side(diff);
                return match hunks {
                    Some(hunks) => with_restore_buttons(diff, hunks, cx).into_any_element(),
                    None => diff.into_any_element(),
                };
            }
            Content::Loading => tr!("読み込んでいます…", "Loading…", "불러오는 중…").into(),
            Content::Same => tr!(
                "いまの内容と同じです",
                "Same as the current contents",
                "현재 내용과 같습니다"
            )
            .into(),
            Content::TooLarge => tr!(
                "ファイルが大きいので、並べて比べられません",
                "The file is too large to compare side by side",
                "파일이 커서 나란히 비교할 수 없습니다"
            )
            .into(),
            Content::Empty => match self.target {
                Target::File(_) => tr!(
                    "残してある版はありません。秘密の値のファイル・Git が無視するファイル・除外したディレクトリ・大きなファイルは残しません",
                    "No versions have been kept. Secret files, files ignored by Git, excluded directories, and large files aren't kept",
                    "저장된 버전이 없습니다. 비밀 값 파일, Git이 무시하는 파일, 제외한 디렉터리, 큰 파일은 저장하지 않습니다"
                )
                .into(),
                Target::Deleted => tr!(
                    "戻せる削除したファイルはありません",
                    "There are no deleted files to restore",
                    "복원할 수 있는 삭제된 파일이 없습니다"
                )
                .into(),
            },
            Content::Failed(error) => error.clone(),
        };
        message("local-history-message", text, cx)
    }
}

pub fn deleted_title() -> &'static str {
    tr!("削除したファイル", "Deleted files", "삭제된 파일")
}

/// 残した日時。描き直さなくても古くならないよう、「〜分前」とせずに出す。
fn date(version: &Version) -> String {
    Timestamp::from_millisecond(version.time()).map_or_else(
        |_| String::new(),
        |time| {
            time.to_zoned_datetime(TimeZone::system())
                .strftime("%Y/%m/%d %H:%M:%S")
                .to_string()
        },
    )
}

/// 塊ごとに、その塊だけを戻すボタンを付ける。
fn with_restore_buttons(
    diff: gpui_kit::component::diff::Diff,
    hunks: Rc<[Hunk]>,
    cx: &Context<LocalHistoryView>,
) -> gpui_kit::component::diff::Diff {
    let label = tr!(
        "この変更を戻す",
        "Restore this change",
        "이 변경 사항 되돌리기"
    );
    let markers: Vec<_> = hunks
        .iter()
        .map(|hunk| {
            let position = hunk_start(hunk);
            let side = match position.side() {
                DiffSide::Original => "old",
                DiffSide::Modified => "new",
            };
            let id = SharedString::from(format!("restore-hunk:{side}:{}", position.line()));
            DiffGutterMarker::new(id, position).with_label(label)
        })
        .collect();
    let this = cx.entity().downgrade();
    diff.gutter_markers(markers)
        .render_gutter_marker(move |marker, _, _| {
            let hunk = hunks
                .iter()
                .find(|hunk| hunk_start(hunk) == *marker.position())
                .cloned();
            let this = this.clone();
            Button::new(marker.id().clone())
                .ghost()
                .xsmall()
                .icon(IconName::Undo2)
                .tooltip(marker.label().clone())
                .on_click(move |_, window, cx| {
                    if let Some(hunk) = &hunk {
                        this.update(cx, |this, cx| this.restore_hunk(hunk, window, cx))
                            .ok();
                    }
                })
        })
}

/// 塊の最初の行（1 から数える）。いまの内容に行があれば、その行。
fn hunk_start(hunk: &Hunk) -> DiffLinePosition {
    let (side, line) = if hunk.new.is_empty() {
        (DiffSide::Original, hunk.old.start)
    } else {
        (DiffSide::Modified, hunk.new.start)
    };
    DiffLinePosition::new(DIFF_PATH, side, line + 1)
}

/// `current` のうち、`hunk` の行だけを `old` のものに戻した内容。
fn with_hunk_restored(old: &str, current: &str, hunk: &Hunk) -> String {
    let replaced = Lines::of(current).bytes(&hunk.new);
    let mut text = current.to_owned();
    text.replace_range(replaced, Lines::of(old).text(&hunk.old));
    text
}

/// 版の一覧と、選んでいる版の比較を読む。`current` は、開いているエディタのパスと本文。
fn read(
    target: &Target,
    history: &LocalHistory,
    selected: Option<Version>,
    current: Option<(PathBuf, String)>,
) -> io::Result<Loaded> {
    let versions = match target {
        Target::File(path) => history.versions(path)?,
        Target::Deleted => history.deleted()?,
    };
    // 同じ内容をもう一度残すと、時刻だけが変わる。
    let version = selected
        .and_then(|selected| {
            let same = |version: &&Version| version.is_same_contents(&selected);
            versions
                .iter()
                .find(|version| **version == selected)
                .or_else(|| versions.iter().find(same))
        })
        .or(versions.first())
        .cloned();
    let compared = version.map(|version| {
        let current = current
            .filter(|(path, _)| path == version.path())
            .map(|(_, text)| text);
        Compared {
            result: compare(history, &version, current),
            version,
        }
    });
    Ok(Loaded { versions, compared })
}

fn compare(
    history: &LocalHistory,
    version: &Version,
    current: Option<String>,
) -> Result<Comparison, String> {
    let old = history.text(version).map_err(|error| error.to_string())?;
    // なくなったファイルを開いたままのエディタがあっても、ファイルを戻せるようにする。
    let is_gone = std::fs::symlink_metadata(version.path()).is_err_and(|error| is_missing(&error));
    let current = match current {
        _ if is_gone => None,
        Some(text) => Some(text),
        None => match document::load(version.path()) {
            Ok(text) => Some(text),
            Err(LoadError::Io(error)) if is_missing(&error) => None,
            Err(error) => return Err(error.to_string()),
        },
    };
    let new = current.as_deref().unwrap_or_default();
    if current.as_ref() == Some(&old) || new.len() > MAX_COMPARED_BYTES {
        return Ok(Comparison {
            old,
            current,
            hunks: Vec::new(),
            file: None,
        });
    }
    let hunks = hunks_within(&Lines::of(&old), &Lines::of(new), TIME_LIMIT);
    let language = languages::language_for(version.path());
    let file = DiffFile::parse(&patch(&old, new, &hunks))
        .map_err(|error| error.to_string())?
        .into_iter()
        .next()
        .map(|file| file.with_language(language));
    Ok(Comparison {
        old,
        current,
        hunks,
        file,
    })
}

/// ファイル全体を 1 つの塊にした、統一形式のパッチ。
fn patch(old: &str, new: &str, hunks: &[Hunk]) -> String {
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let range = |lines: usize| format!("{},{lines}", usize::from(lines > 0));
    let (old_range, new_range) = (range(old.len()), range(new.len()));
    let mut patch =
        format!("--- a/{DIFF_PATH}\n+++ b/{DIFF_PATH}\n@@ -{old_range} +{new_range} @@\n");
    let mut add = |mark: char, lines: &[&str]| {
        for line in lines {
            patch.push(mark);
            patch.push_str(line);
            if !line.ends_with('\n') {
                patch.push_str("\n\\ No newline at end of file\n");
            }
        }
    };
    let mut at = 0;
    for hunk in hunks {
        add(' ', &old[at..hunk.old.start]);
        add('-', &old[hunk.old.clone()]);
        add('+', &new[hunk.new.clone()]);
        at = hunk.old.end;
    }
    add(' ', &old[at..]);
    patch
}

impl RestoreFileError {
    fn message(&self) -> String {
        match self {
            Self::Exists => tr!(
                "同じ場所に、別のファイルかディレクトリがあります。上書きしないので、名前を変えるか移してから、もう一度行ってください。",
                "Another file or directory is already there and won't be overwritten. Rename or move it, then try again.",
                "같은 위치에 다른 파일이나 디렉터리가 있습니다. 덮어쓰지 않으므로 이름을 바꾸거나 옮긴 뒤 다시 시도하세요."
            )
            .to_owned(),
            Self::Outside => tr!(
                "元の場所が、プロジェクトの外を指すリンクに変わっています。",
                "The original location is now a link that points outside the project.",
                "원래 위치가 프로젝트 밖을 가리키는 링크로 바뀌었습니다."
            )
            .to_owned(),
            Self::Io(error) => error.to_string(),
        }
    }
}

impl Focusable for LocalHistoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for LocalHistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(delay) = self.stale.take() {
            self.start_loading(delay, window, cx);
        }
        h_flex()
            .id("local-history")
            .test_support()
            .track_focus(&self.focus_handle)
            .size_full()
            .items_start()
            .child(self.render_list(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(
                        self.shown
                            .as_ref()
                            .map(|shown| self.render_header(shown, cx)),
                    )
                    .child(div().flex_1().min_h_0().child(self.render_content(cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::diff::DiffFile;

    use super::{hunk_start, patch, with_hunk_restored};
    use crate::line_hunks::{Hunk, Lines, hunks};

    const CASES: [(&str, &str); 7] = [
        ("a\nb\nc\n", "a\nx\nc\nd\n"),
        ("a\nb", "a\nb\n"),
        ("a\nb\n", "a\nb"),
        ("a\r\nb\r\n", "a\nb\r\n"),
        ("", "a\n"),
        ("a\n", ""),
        ("-- \n--- a\n@@ x\n", "-- \n+++ b\n\\ y\n"),
    ];

    #[test]
    fn restoring_every_hunk_from_the_end_gives_the_old_text() {
        for (old, new) in CASES {
            let hunks = hunks(&Lines::of(old), &Lines::of(new));
            let text = hunks.iter().rev().fold(new.to_owned(), |text, hunk| {
                with_hunk_restored(old, &text, hunk)
            });
            assert_eq!(text, old);
        }
    }

    #[test]
    fn only_the_chosen_hunk_is_restored() {
        let (old, new) = ("a\nb\nc\n", "x\nb\ny\n");
        let hunks = hunks(&Lines::of(old), &Lines::of(new));
        assert_eq!(with_hunk_restored(old, new, &hunks[0]), "a\nb\ny\n");
        assert_eq!(with_hunk_restored(old, new, &hunks[1]), "x\nb\nc\n");
    }

    #[test]
    fn the_patch_marks_exactly_the_changed_lines() {
        for (old, new) in CASES {
            let hunks = hunks(&Lines::of(old), &Lines::of(new));
            let files = DiffFile::parse(&patch(old, new, &hunks)).unwrap();
            assert_eq!(files.len(), 1, "{old:?}");
            let count = |lines: fn(&Hunk) -> usize| hunks.iter().map(lines).sum::<usize>();
            assert_eq!(
                files[0].deletions(),
                count(|hunk| hunk.old.len()),
                "{old:?}"
            );
            assert_eq!(
                files[0].additions(),
                count(|hunk| hunk.new.len()),
                "{new:?}"
            );
            for hunk in &hunks {
                let start = hunk_start(hunk);
                assert!(
                    files[0]
                        .source_lines()
                        .any(|(position, _)| position == start)
                );
            }
        }
    }
}

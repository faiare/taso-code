//! HEAD から変わった行を、エディタの行番号の左の帯で示す。帯を押すと変更前の行を見られ、その塊だけを
//! 元に戻せる。
//!
//! HEAD の本文はファイルごとに持っておき、見えているファイルの分だけ、HEAD が動いたときに読み直す。
//! 比べるのは編集が落ち着いてからで、それまでの帯は、部品が編集に合わせてずらす。

mod compare;
mod popup;

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{
    EditorState, GutterColumn, GutterDecoration, GutterDecorationCollection, InputHitArea,
    Position, RopeExt as _,
};
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, Hsla, InteractiveElement, MouseButton,
    MouseDownEvent, Subscription, Task, Window, actions, rgb,
};

use super::commands::apply;
use super::{EditorTabs, OpenTab};
use crate::appearance::contrast::{EDGE, readable};
use crate::document::LIGHT_BYTES;
use crate::editing::{Edit, TextChange};
use crate::git::ChangeKind;
use crate::git_state::GitState;
use crate::localization::tr;
use crate::notifications::Notice;
use compare::{Base, Kind, LineChange, at_rows, moved, neighbour};
pub(super) use popup::Popup;

actions!(
    editor_changes,
    [
        /// HEAD から変わった次の行へ移り、変更前の内容を見せる。
        NextChange,
        /// HEAD から変わった前の行へ移り、変更前の内容を見せる。
        PreviousChange,
        /// カーソルの行の変更の塊を、HEAD の内容に戻す。
        RevertChange
    ]
);

/// 編集が止まってから、比べ直すまでの時間。
const SETTLE_DELAY: Duration = Duration::from_millis(200);

/// これより大きい本文は比べない。ハイライトをやめる大きさに合わせる。
const MAX_BYTES: usize = LIGHT_BYTES;

/// 変更を調べるリポジトリ。
pub(super) struct Source {
    git: Entity<GitState>,
    _changes: [Subscription; 2],
}

/// HEAD の本文の在りか。変わったら読み直す。
#[derive(Clone, PartialEq, Eq)]
struct Origin {
    head: String,
    /// HEAD でのパス。名前を変えていれば、変える前のもの。
    path: String,
}

/// 1 つのファイルの、HEAD からの変更。
pub(super) struct Changes {
    strip: GutterDecorationCollection,
    /// 追跡していないか、コミットがまだなければ `None`。
    origin: Option<Origin>,
    /// 読み終えた HEAD の本文。HEAD にないか、比べられないファイルなら `None`。
    base: Option<Arc<Base>>,
    /// 最後に比べた結果。本文が大きすぎれば `None`。
    found: Option<Vec<LineChange>>,
    /// 最後に比べた後に、本文か HEAD が変わったか。
    is_stale: bool,
    /// HEAD の本文の読み込み。落とすと取りやめる。
    reading: Option<Task<()>>,
    /// 編集が落ち着くのを待っているか、比べている途中。落とすと取りやめる。
    comparing: Option<Task<()>>,
}

impl EditorTabs {
    /// HEAD からの変更を `git` から出す。`None` なら（制限モードなど）、出しているものも消す。
    pub fn set_git(&mut self, git: Option<Entity<GitState>>, cx: &mut Context<Self>) {
        self.git = git.map(|git| Source {
            _changes: [
                cx.observe(&git, |this, _, cx| this.refresh_changes(cx)),
                cx.observe_global::<Theme>(Self::recolor_changes),
            ],
            git,
        });
        if self.git.is_none() {
            self.change_popup = None;
            for file in self.tabs.iter_mut().filter_map(OpenTab::file_mut) {
                if let Some(changes) = file.changes.take() {
                    changes.strip.dispose(cx);
                }
            }
            cx.notify();
        }
        self.refresh_changes(cx);
    }

    /// 見えているファイルの HEAD の本文が古ければ、読み直す。
    pub(super) fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        let active = self.active_editor().cloned();
        self.change_popup
            .take_if(|popup| Some(&popup.state) != active.as_ref());
        let Some(git) = self.git.as_ref().map(|source| source.git.clone()) else {
            return;
        };
        let fronts: Vec<_> = self
            .tabs
            .fronts()
            .filter_map(|at| Some(self.file(at)?.state.clone()))
            .collect();
        for state in fronts {
            self.follow_origin(&state, &git, cx);
        }
    }

    fn follow_origin(
        &mut self,
        state: &Entity<EditorState>,
        git: &Entity<GitState>,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file_of(state) else {
            return;
        };
        let Some(path) = git.read(cx).repository().repo_path(&file.path) else {
            // リポジトリの外のファイル。
            if let Some(changes) = file.changes.take() {
                changes.strip.dispose(cx);
            }
            return;
        };
        let origin = origin_of(&path, git.read(cx));
        let on_disk = file.path.clone();
        let changes = file.changes.get_or_insert_with(|| {
            // 後から足すと本文が横にずれるので、出すものがなくても列を空けておく。
            let strip = state.update(cx, |state, cx| {
                state.create_gutter_decorations_collection(Vec::new(), cx)
            });
            Box::new(Changes {
                strip,
                origin: None,
                base: None,
                found: None,
                is_stale: false,
                reading: None,
                comparing: None,
            })
        });
        if changes.origin == origin {
            return;
        }
        changes.origin.clone_from(&origin);
        let Some(Origin { head, path }) = origin else {
            changes.reading = None;
            self.set_base(state, None, cx);
            return;
        };
        let text = git.read(cx).text_at(head, path, MAX_BYTES, cx);
        let state = state.clone();
        changes.reading = Some(cx.spawn(async move |this, cx| {
            let text = text.await;
            let base = cx
                .background_spawn(async move {
                    // リンクは、コミットには指す先のパスだけが入っている。
                    text.filter(|_| !on_disk.is_symlink())
                        .map(|text| Arc::new(Base::new(text)))
                })
                .await;
            this.update(cx, |this, cx| this.set_base(&state, base, cx))
                .ok();
        }));
    }

    fn set_base(
        &mut self,
        state: &Entity<EditorState>,
        base: Option<Arc<Base>>,
        cx: &mut Context<Self>,
    ) {
        let Some(changes) = self.changes_of(state) else {
            return;
        };
        changes.reading = None;
        changes.base = base;
        let has_base = changes.base.is_some();
        if !has_base {
            changes.comparing = None;
        }
        // 見せている変更前の行は、前の HEAD のもの。
        self.close_change_popup(state, cx);
        if has_base {
            self.compare_later(state, None, cx);
        } else {
            self.show_changes(state, None, cx);
        }
    }

    fn changes_of(&mut self, state: &Entity<EditorState>) -> Option<&mut Changes> {
        self.file_of(state)?.changes.as_deref_mut()
    }

    /// `state` の本文が変わった。
    pub(super) fn changes_edited(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        self.close_change_popup(state, cx);
        self.compare_later(state, Some(SETTLE_DELAY), cx);
    }

    /// `delay` だけ待ってから、本文を HEAD と比べる。待っているものと比べている途中のものは、やめる。
    fn compare_later(
        &mut self,
        state: &Entity<EditorState>,
        delay: Option<Duration>,
        cx: &mut Context<Self>,
    ) {
        let Some(changes) = self.changes_of(state) else {
            return;
        };
        let Some(base) = changes.base.clone() else {
            return;
        };
        changes.is_stale = true;
        let state = state.clone();
        changes.comparing = Some(cx.spawn(async move |this, cx| {
            if let Some(delay) = delay {
                cx.background_executor().timer(delay).await;
            }
            let found = cx.update(|cx| find_changes(&state, base, cx)).await;
            this.update(cx, |this, cx| this.show_changes(&state, found, cx))
                .ok();
        }));
    }

    /// 比べ終えたら `then` を行う。比べた後に本文が変わっていれば、待たずにすぐ比べ直す。
    fn with_changes(
        &mut self,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(changes) = self.changes_of(state) else {
            then(self, window, cx);
            return;
        };
        let (true, Some(base)) = (changes.is_stale, changes.base.clone()) else {
            then(self, window, cx);
            return;
        };
        let state = state.clone();
        changes.comparing = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(found) = cx.update(|_, cx| find_changes(&state, base, cx)) else {
                return;
            };
            let found = found.await;
            this.update_in(cx, |this, window, cx| {
                this.show_changes(&state, found, cx);
                then(this, window, cx);
            })
            .ok();
        }));
    }

    /// 比べた結果を帯に出す。
    fn show_changes(
        &mut self,
        state: &Entity<EditorState>,
        found: Option<Vec<LineChange>>,
        cx: &mut Context<Self>,
    ) {
        let popup = self.change_popup.take();
        let Some(changes) = self.changes_of(state) else {
            return;
        };
        changes.is_stale = false;
        changes.comparing = None;
        let is_shown = {
            let (old, new) = (changes.found.iter().flatten(), found.iter().flatten());
            // 部品がずらした帯が、もう合っていれば、描き直さない。
            let ranges = changes.strip.get_ranges(cx);
            old.map(LineChange::kind)
                .eq(new.clone().map(LineChange::kind))
                && ranges.iter().eq(new.map(|change| &change.bytes))
        };
        changes.found = found;
        if !is_shown {
            changes.draw(cx);
        }
        // 比べ直してなくなった塊の小窓は閉じる。
        let was_open = popup.is_some();
        self.change_popup = popup.filter(|popup| {
            popup.state != *state || changes.found.iter().flatten().any(|it| *it == popup.change)
        });
        if was_open && self.change_popup.is_none() {
            cx.notify();
        }
    }

    fn recolor_changes(&mut self, cx: &mut Context<Self>) {
        for file in self.tabs.iter().filter_map(OpenTab::file) {
            // 比べ直すのを待っているものは、終わったときの色で描く。
            if let Some(changes) = file.changes.as_deref().filter(|it| !it.is_stale) {
                changes.draw(cx);
            }
        }
    }

    /// 帯の列を押したなら、その変更の小窓を出すか閉じて `true` を返す。
    pub(super) fn click_change(
        &mut self,
        state: &Entity<EditorState>,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let editor = state.read(cx);
        let Some(hit) = editor.hit_test(event.position) else {
            return false;
        };
        let InputHitArea::Gutter {
            column: Some(GutterColumn::Decorations),
            ..
        } = hit.area
        else {
            return false;
        };
        let (MouseButton::Left, Some(row)) = (event.button, hit.row) else {
            return false;
        };
        let map = editor.display_map();
        let last = editor.text().lines_len();
        let end = (row + 1..last)
            .find(|row| !map.is_buffer_line_hidden(*row))
            .unwrap_or(row + 1);
        let lower = editor
            .row_bounds(row)
            .is_some_and(|bounds| event.position.y > bounds.center().y);
        cx.stop_propagation();
        self.with_changes(state, window, cx, {
            let state = state.clone();
            move |this, window, cx| {
                let found = this.found_changes(&state);
                let Some(change) = at_rows(found, &(row..end), lower).cloned() else {
                    return;
                };
                let is_open = this
                    .change_popup
                    .as_ref()
                    .is_some_and(|popup| popup.shows(&state, &change));
                if is_open {
                    this.close_change_popup(&state, cx);
                } else {
                    // Esc で閉じられるようにする。
                    state.update(cx, |state, cx| state.focus(window, cx));
                    this.open_change_popup(&state, change, cx);
                }
            }
        });
        true
    }

    fn found_changes(&self, state: &Entity<EditorState>) -> &[LineChange] {
        self.position_of(state)
            .and_then(|at| self.file(at)?.changes.as_ref()?.found.as_deref())
            .unwrap_or_default()
    }

    fn open_change_popup(
        &mut self,
        state: &Entity<EditorState>,
        change: LineChange,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.file_of(state) else {
            return;
        };
        let tab = file.tab_size.tab_size;
        let base = file.changes.as_ref().and_then(|it| it.base.clone());
        self.change_popup = base.map(|base| {
            let cursor = state.read(cx).cursor();
            Popup::new(state.clone(), change, &base, tab, cursor)
        });
        cx.notify();
    }

    /// `state` に出している小窓を閉じる。出していなければ `false`。
    pub(super) fn close_change_popup(
        &mut self,
        state: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> bool {
        let closed = self.change_popup.take_if(|popup| popup.state == *state);
        if closed.is_some() {
            cx.notify();
        }
        closed.is_some()
    }

    /// 小窓を出した後にカーソルが動いていれば、閉じる。
    pub(super) fn close_left_change_popup(
        &mut self,
        state: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let is_left = self
            .change_popup
            .as_ref()
            .is_some_and(|popup| popup.state == *state && popup.cursor != state.read(cx).cursor());
        if is_left {
            self.close_change_popup(state, cx);
        }
    }

    /// 変更の間の移動と、元に戻す操作を受ける。
    pub(super) fn on_change_actions<E: InteractiveElement>(element: E, cx: &Context<Self>) -> E {
        element
            .on_action(cx.listener(|this, _: &NextChange, window, cx| {
                this.act_on_changes(window, cx, |this, state, window, cx| {
                    this.go_to_change(state, true, window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &PreviousChange, window, cx| {
                this.act_on_changes(window, cx, |this, state, window, cx| {
                    this.go_to_change(state, false, window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &RevertChange, window, cx| {
                this.act_on_changes(window, cx, Self::revert_change_at_cursor);
            }))
    }

    /// 前面のエディタで `act` を行う。変更を調べられないファイルなら、その理由を知らせる。
    fn act_on_changes(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &Entity<EditorState>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(state) = self
            .editable_file(window, cx)
            .map(|file| file.state.clone())
        else {
            cx.propagate();
            return;
        };
        self.with_changes(&state.clone(), window, cx, move |this, window, cx| {
            let is_loading = this
                .git
                .as_ref()
                .is_some_and(|source| source.git.read(cx).is_loading());
            match this.changes_of(&state) {
                Some(changes) if changes.found.is_some() => act(this, &state, window, cx),
                // 開いたばかりで、HEAD を読み終えていない。
                Some(changes) if changes.reading.is_some() || is_loading => {}
                _ => cx.emit(Notice::info(unavailable())),
            }
        });
    }

    fn go_to_change(
        &mut self,
        state: &Entity<EditorState>,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = state.read(cx).cursor_position();
        // 小窓から続けて移るときは、カーソルでなく、見ている塊から数える。
        let row = match &self.change_popup {
            Some(popup) if popup.state == *state && forward => {
                popup.change.rows.end.max(popup.change.rows.start + 1) - 1
            }
            Some(popup) if popup.state == *state => popup.change.rows.start,
            _ => from.line as usize,
        };
        let Some(change) = neighbour(self.found_changes(state), row, forward).cloned() else {
            cx.emit(Notice::info(tr!(
                "HEAD から変わった行はありません。",
                "No lines have changed since HEAD.",
                "HEAD에서 변경된 줄이 없습니다."
            )));
            return;
        };
        let Some(at) = self.position_of(state) else {
            return;
        };
        self.jumped_within(state, from, cx);
        let line = u32::try_from(change.rows.start).unwrap_or(u32::MAX);
        let placement = Box::new(move |_: &_| Position::new(line, 0));
        self.place_cursor(at, placement, window, cx);
        self.open_change_popup(state, change, cx);
    }

    fn revert_change_at_cursor(
        &mut self,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = state.read(cx).cursor_position().line as usize;
        let change = match &self.change_popup {
            Some(popup) if popup.state == *state => Some(popup.change.clone()),
            _ => at_rows(self.found_changes(state), &(row..row + 1), false).cloned(),
        };
        match change {
            Some(change) => self.revert_change(state, &change, window, cx),
            None => cx.emit(Notice::info(tr!(
                "カーソルの行は、HEAD から変わっていません。",
                "The line at the cursor hasn't changed since HEAD.",
                "커서가 있는 줄은 HEAD에서 변경되지 않았습니다."
            ))),
        }
    }

    /// `change` の行だけを、HEAD の内容に戻す。1 度で取り消せる。
    fn revert_change(
        &mut self,
        state: &Entity<EditorState>,
        change: &LineChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(changes) = self.changes_of(state) else {
            return;
        };
        // 比べた後に本文が変わっていたら、違う所を書き換えてしまう。
        let is_current =
            !changes.is_stale && changes.found.iter().flatten().any(|found| found == change);
        let Some(base) = changes.base.clone().filter(|_| is_current) else {
            return;
        };
        state.update(cx, |state, cx| {
            if state.is_composing() {
                return;
            }
            let text = base.restored(change, &state.text().to_string());
            let selections = state.selections().into_iter().map(|(range, _)| {
                moved(range.start, change, text.len())..moved(range.end, change, text.len())
            });
            let change = TextChange {
                selections: selections.collect(),
                edits: vec![Edit {
                    range: change.bytes.clone(),
                    text,
                }],
            };
            let scroll = state.scroll_offset();
            apply(state, change, window, cx);
            state.set_scroll_offset(scroll, cx);
            window.focus(&state.focus_handle(cx), cx);
        });
        self.close_change_popup(state, cx);
    }
}

impl Changes {
    fn draw(&self, cx: &mut App) {
        let theme = cx.theme();
        let marks = self.found.iter().flatten().map(|change| {
            GutterDecoration::new(change.bytes.clone()).with_color(color(change.kind(), theme))
        });
        let marks = marks.collect();
        self.strip.set(marks, cx);
    }
}

/// 帯の色。隣の本文と見分けられる明るさにする。
fn color(kind: Kind, theme: &Theme) -> Hsla {
    let (on_light, on_dark) = match kind {
        // 緑
        Kind::Added => (0x001a_7f37, 0x003f_b950),
        // 青
        Kind::Modified => (0x0009_69da, 0x0058_a6ff),
        // 赤
        Kind::Deleted => (0x00cf_222e, 0x00f8_5149),
    };
    let color = rgb(if theme.is_dark() { on_dark } else { on_light });
    readable(color.into(), &[theme.background], EDGE)
}

fn find_changes(
    state: &Entity<EditorState>,
    base: Arc<Base>,
    cx: &App,
) -> Task<Option<Vec<LineChange>>> {
    let text = state.read(cx).text().clone();
    cx.background_spawn(async move {
        (text.len() <= MAX_BYTES).then(|| base.changes(&text.to_string()))
    })
}

/// `path`（最上位からの相対パス）の、HEAD の本文の在りか。追跡していないファイルと無視している
/// ファイルでは `None`。
fn origin_of(path: &str, git: &GitState) -> Option<Origin> {
    let loaded = git.loaded();
    let changes = loaded.snapshot().changes();
    let head = loaded.snapshot().head().oid()?.to_owned();
    let is_untracked = changes
        .unstaged_file(path)
        .is_some_and(|file| file.kind() == ChangeKind::Untracked);
    if is_untracked || loaded.tree_status().is_ignored(path) {
        return None;
    }
    let renamed = changes
        .staged_file(path)
        .filter(|file| file.kind() == ChangeKind::Renamed)
        .and_then(|file| file.old_path());
    Some(Origin {
        head,
        path: renamed.unwrap_or(path).to_owned(),
    })
}

fn unavailable() -> &'static str {
    tr!(
        "このファイルでは、HEAD からの変更を調べられません。調べられるのは、信頼した Git の\
         プロジェクトの、コミットしたことのあるファイルだけです。大きすぎるファイルも調べません。",
        "Changes since HEAD aren't available for this file. They're shown only for files \
         that have been committed in a trusted Git project and aren't too large.",
        "이 파일에서는 HEAD 이후의 변경 사항을 확인할 수 없습니다. 신뢰한 Git 프로젝트에서 \
         커밋한 적이 있고 너무 크지 않은 파일만 확인할 수 있습니다."
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui_kit::component::input::{EditorState, GutterColumn, InputHitArea, Undo};
    use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
    use gpui_kit::{
        Action, AnyWindowHandle, AppContext as _, Entity, Focusable as _, MouseButton, Pixels,
        Point, TestAppContext, point, px,
    };

    use super::compare::{Kind, LineChange};
    use super::{NextChange, PreviousChange, RevertChange, SETTLE_DELAY, color};
    use crate::appearance::contrast::{EDGE, contrast};
    use crate::appearance::each_scheme;
    use crate::editor_tabs::EditorTabs;
    use crate::editor_tabs::tests::{open_file, press, render, setup, type_text};
    use crate::file_watcher::FileChanges;
    use crate::git::Repository;
    use crate::git::test_repo::{git, init};
    use crate::git_state::GitState;
    use crate::notifications::record_notices;
    use crate::settings::{KeymapScheme, Settings};

    const TEXT: &str = "a\nb\nc\nd\ne\nf\n";

    struct Opened {
        dir: tempfile::TempDir,
        handle: AnyWindowHandle,
        tabs: Entity<EditorTabs>,
        git: Entity<GitState>,
        editor: Entity<EditorState>,
    }

    /// `committed` をコミットした `a.txt` に `text` を書いて開く。
    async fn open(cx: &mut TestAppContext, committed: &str, text: &str) -> Opened {
        let dir = init();
        git(dir.path(), &["config", "core.autocrlf", "false"]);
        let path = dir.path().join("a.txt");
        std::fs::write(&path, committed).unwrap();
        git(dir.path(), &["add", "a.txt"]);
        git(dir.path(), &["commit", "-q", "-m", "Add"]);
        std::fs::write(&path, text).unwrap();
        let (handle, tabs) = setup(cx).await;
        let repository = Repository::discover(dir.path()).unwrap();
        let git = cx.new(|cx| GitState::new(repository, cx));
        tabs.update(cx, |tabs, cx| tabs.set_git(Some(git.clone()), cx));
        cx.run_until_parked();
        open_file(cx, handle, &tabs, &path);
        let editor = editor_of(cx, &tabs);
        cx.run_until_parked();
        render(cx, handle);
        Opened {
            dir,
            handle,
            tabs,
            git,
            editor,
        }
    }

    fn editor_of(cx: &TestAppContext, tabs: &Entity<EditorTabs>) -> Entity<EditorState> {
        cx.read(|cx| tabs.read(cx).active_file().unwrap().state.clone())
    }

    impl Opened {
        /// 帯に出ている変更の種類と、本文でのバイトの範囲。列がなければ `None`。
        fn strip(&self, cx: &TestAppContext) -> Option<Vec<(Kind, std::ops::Range<usize>)>> {
            cx.read(|cx| {
                let changes = self.tabs.read(cx).active_file()?.changes.as_ref()?;
                let kinds = changes.found.iter().flatten().map(LineChange::kind);
                Some(kinds.zip(changes.strip.get_ranges(cx)).collect())
            })
        }

        fn settle(&self, cx: &mut TestAppContext) {
            cx.executor().advance_clock(SETTLE_DELAY);
            cx.run_until_parked();
            render(cx, self.handle);
        }

        fn reload_git(&self, cx: &mut TestAppContext) {
            self.git.update(cx, GitState::refresh);
            cx.run_until_parked();
        }

        fn act(&self, cx: &mut TestAppContext, action: &dyn Action) {
            cx.update_window(self.handle, |_, window, cx| {
                let focus = self.editor.focus_handle(cx);
                focus.focus(window, cx);
                focus.dispatch_action(action, window, cx);
            })
            .unwrap();
            cx.run_until_parked();
            render(cx, self.handle);
        }

        fn place(&self, cx: &mut TestAppContext, offset: usize) {
            self.editor.update(cx, |editor, cx| {
                editor.set_selected_range(offset..offset, cx);
            });
            cx.run_until_parked();
        }

        fn text(&self, cx: &TestAppContext) -> String {
            cx.read(|cx| self.editor.read(cx).value().to_string())
        }

        fn line(&self, cx: &TestAppContext) -> u32 {
            cx.read(|cx| self.editor.read(cx).cursor_position().line)
        }

        fn title(&self, cx: &TestAppContext) -> Option<String> {
            cx.read(|cx| Some(self.tabs.read(cx).change_popup.as_ref()?.title()))
        }

        /// `row` 行目の、帯の列の中。
        fn mark(&self, cx: &TestAppContext, row: usize) -> Point<Pixels> {
            cx.read(|cx| {
                let editor = self.editor.read(cx);
                let bounds = editor.row_bounds(row).unwrap();
                (0..200_u8)
                    .map(|x| point(bounds.left() + px(f32::from(x)), bounds.center().y))
                    .find(|at| {
                        matches!(
                            editor.hit_test(*at).map(|hit| hit.area),
                            Some(InputHitArea::Gutter {
                                column: Some(GutterColumn::Decorations),
                                ..
                            })
                        )
                    })
                    .expect("帯の列がある")
            })
        }

        fn click(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
            cx.update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                window.pointer_down(at, MouseButton::Left, cx);
                window.pointer_up(at, MouseButton::Left, cx);
            })
            .unwrap();
            cx.run_until_parked();
            render(cx, self.handle);
        }

        fn click_button(&self, cx: &mut TestAppContext, id: &'static str) {
            cx.update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                window.click(id, cx);
            })
            .unwrap();
            cx.run_until_parked();
            render(cx, self.handle);
        }
    }

    #[gpui_kit::test]
    async fn the_strip_shows_what_changed_and_follows_typing(cx: &mut TestAppContext) {
        let opened = open(cx, TEXT, "new\na\nB\nc\nd\nf\n").await;
        let expected = [
            (Kind::Added, 0..4),
            (Kind::Modified, 6..8),
            (Kind::Deleted, 12..12),
        ];
        assert_eq!(opened.strip(cx).unwrap(), expected);

        // 比べ直すまでは、部品がずらす。
        opened.place(cx, 5);
        type_text(cx, opened.handle, "xy");
        let moved = [
            (Kind::Added, 0..4),
            (Kind::Modified, 8..10),
            (Kind::Deleted, 14..14),
        ];
        assert_eq!(opened.strip(cx).unwrap(), moved);
        opened.settle(cx);
        // `a` の行も変わったので、下とつながる。
        let compared = [(Kind::Modified, 0..10), (Kind::Deleted, 14..14)];
        assert_eq!(opened.strip(cx).unwrap(), compared);

        opened.act(cx, &Undo);
        opened.settle(cx);
        assert_eq!(opened.strip(cx).unwrap(), expected);
    }

    #[gpui_kit::test]
    async fn commits_and_branches_change_what_is_compared(cx: &mut TestAppContext) {
        let opened = open(cx, "a\n", "a\nb\n").await;
        let path = opened.dir.path().join("a.txt");
        assert_eq!(opened.strip(cx).unwrap(), [(Kind::Added, 2..4)]);

        git(opened.dir.path(), &["commit", "-qam", "Second"]);
        opened.reload_git(cx);
        assert_eq!(opened.strip(cx).unwrap(), []);

        git(opened.dir.path(), &["switch", "-qc", "topic", "HEAD~1"]);
        cx.update_window(opened.handle, |_, window, cx| {
            let changes = FileChanges::of([path.clone()]);
            opened
                .tabs
                .update(cx, |tabs, cx| tabs.files_changed(&changes, window, cx));
        })
        .unwrap();
        opened.reload_git(cx);
        opened.settle(cx);
        assert_eq!(opened.text(cx), "a\n");
        assert_eq!(opened.strip(cx).unwrap(), []);

        // 名前を変えても、変える前のものと比べる。
        git(opened.dir.path(), &["mv", "a.txt", "b.txt"]);
        let renamed = opened.dir.path().join("b.txt");
        opened
            .tabs
            .update(cx, |tabs, cx| tabs.path_renamed(&path, &renamed, cx));
        opened.reload_git(cx);
        opened.place(cx, 0);
        type_text(cx, opened.handle, "x\n");
        opened.settle(cx);
        assert_eq!(opened.strip(cx).unwrap(), [(Kind::Added, 0..2)]);
    }

    #[gpui_kit::test]
    async fn files_that_are_not_tracked_and_lost_trust_show_nothing(cx: &mut TestAppContext) {
        let opened = open(cx, "a\n", "b\n").await;
        let dir = opened.dir.path();
        std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
        let notices = record_notices(&opened.tabs, cx);
        let show = |cx: &mut TestAppContext, name: &str| {
            let path: &Path = &dir.join(name);
            std::fs::write(path, "x\n").unwrap();
            opened.reload_git(cx);
            open_file(cx, opened.handle, &opened.tabs, path);
            cx.run_until_parked();
            render(cx, opened.handle);
            editor_of(cx, &opened.tabs)
        };
        for name in ["untracked.txt", "ignored.log"] {
            let editor = show(cx, name);
            // 後から出たときに本文がずれないよう、列だけはある。
            assert_eq!(opened.strip(cx).unwrap(), [], "{name}");
            let before = notices.borrow().len();
            let opened = Opened {
                dir: tempfile::tempdir().unwrap(),
                handle: opened.handle,
                tabs: opened.tabs.clone(),
                git: opened.git.clone(),
                editor,
            };
            opened.act(cx, &NextChange);
            assert_eq!(notices.borrow().len(), before + 1);
        }

        // 見えていない間に取り消した信頼も、効く。
        opened.tabs.update(cx, |tabs, cx| tabs.set_git(None, cx));
        assert_eq!(opened.strip(cx), None);
        open_file(cx, opened.handle, &opened.tabs, &dir.join("a.txt"));
        cx.run_until_parked();
        assert_eq!(opened.strip(cx), None);
    }

    #[gpui_kit::test]
    async fn a_link_is_not_compared_with_the_path_it_points_to(cx: &mut TestAppContext) {
        let opened = open(cx, "a\n", "a\n").await;
        let dir = opened.dir.path();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink("a.txt", &link).unwrap();
        git(dir, &["add", "link.txt"]);
        git(dir, &["commit", "-qm", "Link"]);
        opened.reload_git(cx);
        open_file(cx, opened.handle, &opened.tabs, &link);
        cx.run_until_parked();
        assert_eq!(opened.strip(cx).unwrap(), []);
    }

    #[gpui_kit::test]
    fn marks_can_be_seen_and_told_apart_in_every_scheme(cx: &mut TestAppContext) {
        each_scheme(cx, |scheme, theme| {
            let colors = [Kind::Added, Kind::Modified, Kind::Deleted].map(|it| color(it, theme));
            for (ix, one) in colors.iter().enumerate() {
                assert!(contrast(*one, theme.background) >= EDGE, "{scheme} {ix}");
                assert!(!colors[ix + 1..].contains(one), "{scheme} {ix}");
            }
        });
    }

    #[gpui_kit::test]
    async fn newline_styles_do_not_mark_the_whole_file(cx: &mut TestAppContext) {
        let opened = open(cx, "a\nb\nc\n", "a\r\nB\r\nc\r\n").await;
        assert_eq!(opened.strip(cx).unwrap(), [(Kind::Modified, 3..6)]);
        opened.place(cx, 3);
        opened.act(cx, &RevertChange);
        assert_eq!(opened.text(cx), "a\r\nb\r\nc\r\n");
    }

    #[gpui_kit::test]
    async fn clicking_a_mark_shows_the_old_lines_and_reverts_only_that_change(
        cx: &mut TestAppContext,
    ) {
        let text = "a\nB\nB\nc\nd\nE\nf\n";
        let opened = open(cx, TEXT, text).await;
        let mark = opened.mark(cx, 1);
        opened.click(cx, mark);
        assert_eq!(opened.title(cx).as_deref(), Some("1 行を 2 行に変更"));
        // もう一度押すと閉じ、Esc と、ほかの所のクリックでも閉じる。
        opened.click(cx, mark);
        assert_eq!(opened.title(cx), None);
        opened.click(cx, mark);
        press(cx, opened.handle, "escape");
        assert_eq!(opened.title(cx), None);
        opened.click(cx, mark);
        opened.click(cx, mark + point(px(300.), px(300.)));
        assert_eq!(opened.title(cx), None);

        opened.click(cx, mark);
        opened.click_button(cx, "next-change");
        assert_eq!(opened.title(cx).as_deref(), Some("1 行を 1 行に変更"));
        assert_eq!(opened.line(cx), 5);
        opened.click_button(cx, "previous-change");
        assert_eq!(opened.line(cx), 1);
        opened.click_button(cx, "revert-change");
        assert_eq!(opened.text(cx), "a\nb\nc\nd\nE\nf\n");
        assert_eq!(opened.title(cx), None);
        opened.settle(cx);
        assert_eq!(opened.strip(cx).unwrap(), [(Kind::Modified, 8..10)]);

        opened.act(cx, &Undo);
        assert_eq!(opened.text(cx), text);
    }

    #[gpui_kit::test]
    async fn escape_in_vim_closes_the_old_lines_first(cx: &mut TestAppContext) {
        let opened = open(cx, TEXT, "a\nB\nc\nd\ne\nf\n").await;
        cx.update(|cx| {
            Settings::init_with_file(None, cx);
            Settings::set_keymap(KeymapScheme::Vim, cx);
        });
        opened.place(cx, 0);
        opened.act(cx, &NextChange);
        assert!(opened.title(cx).is_some());
        press(cx, opened.handle, "escape");
        assert_eq!(opened.title(cx), None);
    }

    #[gpui_kit::test]
    async fn keys_go_around_the_changes_even_right_after_typing(cx: &mut TestAppContext) {
        let opened = open(cx, TEXT, "a\nB\nc\nd\nE\nf\n").await;
        opened.place(cx, 0);
        opened.act(cx, &NextChange);
        assert_eq!(opened.line(cx), 1);
        assert!(opened.title(cx).is_some());
        // カーソルを動かすと、小窓は閉じる。
        press(cx, opened.handle, "down");
        assert_eq!(opened.title(cx), None);
        opened.act(cx, &NextChange);
        assert_eq!(opened.line(cx), 4);
        opened.act(cx, &NextChange);
        assert_eq!(opened.line(cx), 1);
        opened.act(cx, &PreviousChange);
        assert_eq!(opened.line(cx), 4);

        // 落ち着くのを待たずに、打った後の本文で比べる。
        opened.place(cx, 0);
        type_text(cx, opened.handle, "x\n");
        opened.act(cx, &NextChange);
        assert_eq!(opened.line(cx), 2);
        opened.act(cx, &RevertChange);
        assert_eq!(opened.text(cx), "x\na\nb\nc\nd\nE\nf\n");
    }
}

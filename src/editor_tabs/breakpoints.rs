//! エディタの行の左の、ブレークポイントの印と、デバッグで止まっている行の強調。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    EditorState, GutterColumn, InputEditsEvent, InputHitArea, LineDecoration,
    LineDecorationCollection, LineDecorationProvider,
};
use gpui_kit::{App, Context, Entity, MouseButton, MouseDownEvent, Pixels, Point, Window};

use super::{EditorTabs, OpenFile, OpenTab};
use crate::assets;
use crate::debugger::adapters::is_debuggable;
use crate::debugger::{Breakpoint, Debugger, LineEdit, Position, ValueHover, breakpoint_dialog};

/// 1 つのファイルの印。描くたびに、デバッグの状態から作る。
struct Marks {
    path: PathBuf,
    debugger: Entity<Debugger>,
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let debugger = self.debugger.read(cx);
        let theme = cx.theme();
        let mut decorations = Vec::new();
        if let Some((line, position)) = debugger.position_in(&self.path)
            && let Some(row) = row_of(line)
        {
            let color = match position {
                Position::Current => theme.warning,
                Position::Caller => theme.success,
            };
            decorations.push(LineDecoration::new(row).with_background(color.opacity(0.25)));
        }
        for breakpoint in debugger.breakpoints().read(cx).of(&self.path) {
            let Some(row) = row_of(breakpoint.at.line).filter(|row| rows.contains(row)) else {
                continue;
            };
            let is_refused = debugger
                .refusal(&self.path, breakpoint.at.line, cx)
                .is_some();
            let color = if is_refused {
                theme.muted_foreground
            } else {
                theme.danger
            };
            decorations.push(LineDecoration::new(row).with_gutter_icon(icon(breakpoint), color));
        }
        decorations
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

/// 1 から数えた行の、0 から数えた番号。
fn row_of(line: u32) -> Option<usize> {
    usize::try_from(line).ok()?.checked_sub(1)
}

fn icon(breakpoint: &Breakpoint) -> &'static str {
    if !breakpoint.enabled {
        assets::BREAKPOINT_DISABLED
    } else if breakpoint.is_plain() {
        assets::BREAKPOINT
    } else {
        assets::BREAKPOINT_CONDITIONAL
    }
}

/// `position` が印の列の上なら、その行（1 から数える）。
fn marked_line(state: &EditorState, position: Point<Pixels>) -> Option<u32> {
    let hit = state.hit_test(position)?;
    let InputHitArea::Gutter {
        column: Some(GutterColumn::Icons),
        ..
    } = hit.area
    else {
        return None;
    };
    u32::try_from(hit.row?).ok()?.checked_add(1)
}

impl EditorTabs {
    /// ブレークポイントの印と止まっている行を、`debugger` から出す。ファイルを開く前に呼ぶ。
    pub fn show_debugger(&mut self, debugger: Entity<Debugger>, cx: &mut Context<Self>) {
        let changes = cx.observe(&debugger, |_, _, cx| cx.notify());
        self.debugger = Some((debugger, changes));
    }

    /// `path` のファイルに印を付ける。ブレークポイントを置けないファイルなら `None`。
    pub(super) fn marks_for(
        &self,
        path: &Path,
        language: &'static str,
        readonly: bool,
        state: &Entity<EditorState>,
        cx: &mut App,
    ) -> Option<Box<LineDecorationCollection>> {
        let (debugger, _) = self.debugger.as_ref()?;
        if readonly || !is_debuggable(language) {
            return None;
        }
        let marks = Rc::new(Marks {
            path: path.to_path_buf(),
            debugger: debugger.clone(),
        });
        let values = ValueHover::new(debugger.downgrade(), path.to_path_buf());
        let marks = state.update(cx, |state, cx| {
            // 言語サーバーにつなぐと、その答えと合わせたものに替わる。
            let hover = &mut state.lsp_mut().hover_provider;
            hover.get_or_insert_with(|| Rc::new(values));
            state.create_line_decorations_collection(marks, cx)
        });
        Some(Box::new(marks))
    }

    /// パスか種類が変わったファイルの印を、付け直す。
    pub(super) fn refresh_marks(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let Some(file) = self.file_of(state) else {
            return;
        };
        if let Some(old) = file.breakpoint_marks.take() {
            old.dispose(cx);
        }
        let (path, language, readonly) = (file.path.clone(), file.language, file.readonly);
        let marks = self.marks_for(&path, language, readonly, state, cx);
        if let Some(file) = self.file_of(state) {
            file.breakpoint_marks = marks;
        }
    }

    /// 印の列のクリックで置くか取り除き、印の右クリックで条件などを直す。
    pub(super) fn click_marks(
        &mut self,
        state: &Entity<EditorState>,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = marked_line(state.read(cx), event.position) else {
            return;
        };
        let Some(path) = self.marked_path(state) else {
            return;
        };
        let Some((debugger, _)) = &self.debugger else {
            return;
        };
        let breakpoints = debugger.read(cx).breakpoints().clone();
        cx.stop_propagation();
        match event.button {
            MouseButton::Left => {
                breakpoints.update(cx, |breakpoints, cx| breakpoints.toggle(&path, line, cx));
            }
            MouseButton::Right => breakpoint_dialog::open(&breakpoints, &path, line, window, cx),
            _ => {}
        }
    }

    /// 印を付けているファイルのパス。
    fn marked_path(&mut self, state: &Entity<EditorState>) -> Option<PathBuf> {
        let file: &OpenFile = self.file_of(state)?;
        file.breakpoint_marks.as_ref()?;
        Some(file.path.clone())
    }

    /// 前面のエディタの、カーソルの行のブレークポイントを置くか取り除く。
    pub fn toggle_breakpoint(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.active_editor().cloned() else {
            return;
        };
        let (Some(path), Some((debugger, _))) = (self.marked_path(&state), &self.debugger) else {
            return;
        };
        let line = state.read(cx).cursor_position().line + 1;
        let breakpoints = debugger.read(cx).breakpoints().clone();
        breakpoints.update(cx, |breakpoints, cx| breakpoints.toggle(&path, line, cx));
    }

    /// `state` の編集に、ブレークポイントを付いていかせる。
    pub(super) fn move_breakpoints(
        &mut self,
        state: &Entity<EditorState>,
        event: &InputEditsEvent,
        cx: &mut Context<Self>,
    ) {
        let edits: Vec<LineEdit> = event
            .edits()
            .iter()
            .map(|(edit, _)| {
                let point = |row, column| (u32::try_from(row).unwrap_or(u32::MAX), column);
                LineEdit {
                    start: point(edit.start_position.row, edit.start_position.column),
                    old_end: point(edit.old_end_position.row, edit.old_end_position.column),
                    new_end: point(edit.new_end_position.row, edit.new_end_position.column),
                }
            })
            .filter(LineEdit::changes_lines)
            .collect();
        if edits.is_empty() {
            return;
        }
        let (Some(path), Some((debugger, _))) = (self.marked_path(state), &self.debugger) else {
            return;
        };
        let breakpoints = debugger.read(cx).breakpoints().clone();
        breakpoints.update(cx, |breakpoints, cx| breakpoints.edited(&path, &edits, cx));
    }

    /// アプリの中での移動に、ブレークポイントを合わせる。
    pub(super) fn breakpoints_renamed(&self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        if let Some((debugger, _)) = &self.debugger {
            let breakpoints = debugger.read(cx).breakpoints().clone();
            breakpoints.update(cx, |breakpoints, cx| breakpoints.renamed(from, to, cx));
        }
    }

    /// 消えたファイルのものを忘れる。タブが残っているなら、残す。
    pub(super) fn forget_breakpoints(&self, gone: &Path, cx: &mut Context<Self>) {
        if self
            .tabs
            .position(|tab| tab.path().is_some_and(|path| path.starts_with(gone)))
            .is_some()
        {
            return;
        }
        if let Some((debugger, _)) = &self.debugger {
            let breakpoints = debugger.read(cx).breakpoints().clone();
            breakpoints.update(cx, |breakpoints, cx| breakpoints.forget(gone, cx));
        }
    }

    /// `state` で編集しているファイルのパス。
    pub fn path_of(&self, state: &Entity<EditorState>) -> Option<&Path> {
        self.tabs
            .iter()
            .filter_map(OpenTab::file)
            .find(|file| file.state == *state)
            .map(|file| &*file.path)
    }
}

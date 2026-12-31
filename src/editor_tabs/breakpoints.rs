//! エディタの行の左の、ブレークポイントの印と、デバッグで止まっている行の強調。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    EditorState, InputEditsEvent, LineDecoration, LineDecorationProvider,
};
use gpui_kit::{App, Context, Entity, MouseButton, Window};

use super::gutter::{Layer, row_of};
use super::{EditorTabs, OpenTab};
use crate::assets;
use crate::debugger::adapters::is_debuggable;
use crate::debugger::{Breakpoint, Debugger, Position, ValueHover, breakpoint_dialog};
use crate::line_edit::LineEdit;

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

fn icon(breakpoint: &Breakpoint) -> &'static str {
    if !breakpoint.enabled {
        assets::BREAKPOINT_DISABLED
    } else if breakpoint.is_plain() {
        assets::BREAKPOINT
    } else {
        assets::BREAKPOINT_CONDITIONAL
    }
}

impl EditorTabs {
    /// ブレークポイントの印と止まっている行を、`debugger` から出す。ファイルを開く前に呼ぶ。
    pub fn show_debugger(&mut self, debugger: Entity<Debugger>, cx: &mut Context<Self>) {
        let changes = cx.observe(&debugger, |_, _, cx| cx.notify());
        self.debugger = Some((debugger, changes));
    }

    /// `path` のファイルの印。ブレークポイントを置けないファイルなら `None`。
    pub(super) fn breakpoint_layer(
        &self,
        path: &Path,
        language: &'static str,
        readonly: bool,
        state: &Entity<EditorState>,
        cx: &mut App,
    ) -> Option<Layer> {
        let (debugger, _) = self.debugger.as_ref()?;
        if readonly || !is_debuggable(language) {
            return None;
        }
        let values = ValueHover::new(debugger.downgrade(), path.to_path_buf());
        state.update(cx, |state, _| {
            // 言語サーバーにつなぐと、その答えと合わせたものに替わる。
            let hover = &mut state.lsp_mut().hover_provider;
            hover.get_or_insert_with(|| Rc::new(values));
        });
        Some(Rc::new(Marks {
            path: path.to_path_buf(),
            debugger: debugger.clone(),
        }))
    }

    /// 印の列のクリックで `line` に置くか取り除き、右クリックで条件などを直す。
    pub(super) fn click_breakpoint(
        &mut self,
        state: &Entity<EditorState>,
        line: u32,
        button: MouseButton,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(path), Some((debugger, _))) = (self.breakable_path(state), &self.debugger) else {
            return;
        };
        let breakpoints = debugger.read(cx).breakpoints().clone();
        cx.stop_propagation();
        match button {
            MouseButton::Left => {
                breakpoints.update(cx, |breakpoints, cx| breakpoints.toggle(&path, line, cx));
            }
            MouseButton::Right => breakpoint_dialog::open(&breakpoints, &path, line, window, cx),
            _ => {}
        }
    }

    /// `line` に、ブレークポイントの印が出ているか。
    pub(super) fn has_breakpoint(&self, state: &Entity<EditorState>, line: u32, cx: &App) -> bool {
        let (Some(path), Some((debugger, _))) = (self.breakable_path(state), &self.debugger) else {
            return false;
        };
        let breakpoints = debugger.read(cx).breakpoints().read(cx);
        breakpoints.of(&path).iter().any(|it| it.at.line == line)
    }

    /// ブレークポイントを置けるファイルなら、そのパス。
    fn breakable_path(&self, state: &Entity<EditorState>) -> Option<PathBuf> {
        let mut files = self.tabs.iter().filter_map(OpenTab::file);
        let file = files.find(|file| file.state == *state)?;
        let can_break = file.readonly.is_none() && is_debuggable(file.language);
        can_break.then(|| file.path.clone())
    }

    /// 前面のエディタの、カーソルの行のブレークポイントを置くか取り除く。
    pub fn toggle_breakpoint(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.active_editor().cloned() else {
            return;
        };
        let (Some(path), Some((debugger, _))) = (self.breakable_path(&state), &self.debugger)
        else {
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
        let edits = LineEdit::of(event);
        if edits.is_empty() {
            return;
        }
        let (Some(path), Some((debugger, _))) = (self.breakable_path(state), &self.debugger) else {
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

//! エディタの行の左の、テストを実行するボタン。
//!
//! テストは、開いたときと、編集が止まってしばらくしてから、バックグラウンドで探す。その間の編集には、
//! 前に見つけた行を付いていかせる。

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    EditorState, InputEditsEvent, LineDecoration, LineDecorationProvider,
};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EntityId, EventEmitter, Focusable as _, MouseButton,
    MouseDownEvent, Subscription, Task, WeakEntity, Window, actions,
};

use super::EditorTabs;
use super::gutter::{Layer, row_of};
use crate::assets;
use crate::document::LIGHT_BYTES;
use crate::line_edit::LineEdit;
use crate::localization::tr;
use crate::test_runs::frameworks::{self, Framework};

/// 編集が止まってから、テストを探し直すまでの間。
const SCAN_DELAY: Duration = Duration::from_millis(500);

actions!(
    editor_tabs,
    [
        /// 印を右クリックしたテストを実行する。
        RunMarkedTest,
        /// 印を右クリックしたテストをデバッグする。
        DebugMarkedTest,
        /// 印を右クリックした行に、ブレークポイントを置く。
        BreakOnMarkedTest,
    ]
);

/// `path` の `line` 行（1 から数える）のテストを動かしてほしい。
pub struct TestRequest {
    pub path: PathBuf,
    pub line: u32,
    pub debug: bool,
}

impl EventEmitter<TestRequest> for EditorTabs {}

pub(super) struct TestMarks {
    files: Entity<Files>,
    /// 右クリックしたテストのエディタと行。
    menu: Option<(WeakEntity<EditorState>, u32)>,
    _changes: Subscription,
}

/// 開いているファイルごとの、テストのある行。
#[derive(Default)]
struct Files(HashMap<EntityId, FileTests>);

struct FileTests {
    editor: WeakEntity<EditorState>,
    path: PathBuf,
    language: &'static str,
    framework: &'static dyn Framework,
    /// 1 から数える。
    lines: Vec<u32>,
    scanning: Option<Task<()>>,
}

impl Files {
    /// `delay` だけ待ってから、`id` のファイルのテストを探し直す。
    fn scan(&mut self, id: EntityId, delay: Duration, cx: &mut Context<Self>) {
        let Some(file) = self.0.get_mut(&id) else {
            return;
        };
        let (path, language, framework) = (file.path.clone(), file.language, file.framework);
        let editor = file.editor.clone();
        file.scanning = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Ok(text) = editor.read_with(cx, |editor, _| editor.text().clone()) else {
                return;
            };
            let lines = cx
                .background_spawn(async move {
                    if text.len() > LIGHT_BYTES {
                        return Vec::new();
                    }
                    let found = frameworks::find(framework, &path, language, &text.to_string());
                    found.iter().map(|it| it.line).collect()
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(file) = this.0.get_mut(&id) {
                    file.scanning = None;
                    if file.lines != lines {
                        file.lines = lines;
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
    }
}

/// 1 つのファイルの印。
struct Marks {
    files: Entity<Files>,
    editor: EntityId,
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let Some(file) = self.files.read(cx).0.get(&self.editor) else {
            return Vec::new();
        };
        let color = cx.theme().success;
        let shown = file.lines.iter().filter_map(|&line| row_of(line));
        shown
            .filter(|row| rows.contains(row))
            .map(|row| LineDecoration::new(row).with_gutter_icon(assets::RUN_TEST, color))
            .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

impl EditorTabs {
    /// テストの行に、実行のボタンを出す。ファイルを開く前に呼ぶ。
    pub fn show_tests(&mut self, cx: &mut Context<Self>) {
        let files = cx.new(|_| Files::default());
        let changes = cx.observe(&files, |_, _, cx| cx.notify());
        self.tests = Some(TestMarks {
            files,
            menu: None,
            _changes: changes,
        });
    }

    /// `path` のファイルの印。テストを書けないファイルなら `None`。
    pub(super) fn test_layer(
        &self,
        path: &Path,
        language: &'static str,
        readonly: bool,
        state: &Entity<EditorState>,
        cx: &mut App,
    ) -> Option<Layer> {
        let files = self.tests.as_ref()?.files.clone();
        let id = state.entity_id();
        let framework = frameworks::for_language(language).filter(|_| !readonly);
        files.update(cx, |files, cx| {
            files
                .0
                .retain(|other, file| *other != id && file.editor.upgrade().is_some());
            if let Some(framework) = framework {
                let file = FileTests {
                    editor: state.downgrade(),
                    path: path.to_path_buf(),
                    language,
                    framework,
                    lines: Vec::new(),
                    scanning: None,
                };
                files.0.insert(id, file);
                files.scan(id, Duration::ZERO, cx);
            }
        });
        framework?;
        Some(Rc::new(Marks { files, editor: id }))
    }

    /// `state` の編集に、テストの行を付いていかせ、止まったら探し直す。
    pub(super) fn move_tests(
        &mut self,
        state: &Entity<EditorState>,
        event: &InputEditsEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(tests) = &self.tests else {
            return;
        };
        let id = state.entity_id();
        let edits = LineEdit::of(event);
        tests.files.update(cx, |files, cx| {
            let Some(file) = files.0.get_mut(&id) else {
                return;
            };
            if !edits.is_empty() {
                let moved = |line: &mut u32| {
                    let after = edits.iter().try_fold(*line, |line, edit| edit.moved(line));
                    if let Some(after) = after {
                        *line = after;
                    }
                    after.is_some()
                };
                file.lines.retain_mut(moved);
                cx.notify();
            }
            files.scan(id, SCAN_DELAY, cx);
        });
    }

    /// 印の列の `line` を押した。実行のボタンのある行なら、左クリックで動かし、右クリックでメニューを
    /// 出して、`true` を返す。
    pub(super) fn click_test(
        &mut self,
        state: &Entity<EditorState>,
        line: u32,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_test = self.tests.as_ref().is_some_and(|tests| {
            let files = tests.files.read(cx);
            let file = files.0.get(&state.entity_id());
            file.is_some_and(|file| file.lines.contains(&line))
        });
        if !is_test || self.has_breakpoint(state, line, cx) {
            return false;
        }
        match event.button {
            MouseButton::Left => self.request_test(state, line, false, cx),
            MouseButton::Right => {
                if let Some(tests) = &mut self.tests {
                    tests.menu = Some((state.downgrade(), line));
                }
                // 項目は、フォーカスのあるエディタへのアクションになる。
                state.focus_handle(cx).focus(window, cx);
                NativeMenu::new()
                    .menu(
                        tr!("テストを実行", "Run test", "테스트 실행"),
                        Box::new(RunMarkedTest),
                    )
                    .menu(
                        tr!("テストをデバッグ", "Debug test", "테스트 디버그"),
                        Box::new(DebugMarkedTest),
                    )
                    .separator()
                    .menu(
                        tr!(
                            "ブレークポイントを置く",
                            "Add breakpoint",
                            "브레이크포인트 추가"
                        ),
                        Box::new(BreakOnMarkedTest),
                    )
                    .show(event.position, window, cx);
            }
            _ => return false,
        }
        cx.stop_propagation();
        true
    }

    fn request_test(
        &self,
        state: &Entity<EditorState>,
        line: u32,
        debug: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.path_of(state).map(Path::to_path_buf) {
            cx.emit(TestRequest { path, line, debug });
        }
    }

    /// 右クリックしたテスト。
    fn marked_test(&self) -> Option<(Entity<EditorState>, u32)> {
        let (state, line) = self.tests.as_ref()?.menu.as_ref()?;
        Some((state.upgrade()?, *line))
    }

    pub(super) fn run_marked_test(
        &mut self,
        _: &RunMarkedTest,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((state, line)) = self.marked_test() {
            self.request_test(&state, line, false, cx);
        }
    }

    pub(super) fn debug_marked_test(
        &mut self,
        _: &DebugMarkedTest,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((state, line)) = self.marked_test() {
            self.request_test(&state, line, true, cx);
        }
    }

    pub(super) fn break_on_marked_test(
        &mut self,
        _: &BreakOnMarkedTest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((state, line)) = self.marked_test() {
            self.click_breakpoint(&state, line, MouseButton::Left, window, cx);
        }
    }

    /// 実行のボタンのある行。
    #[cfg(test)]
    pub fn test_lines(&self, state: &Entity<EditorState>, cx: &App) -> Vec<u32> {
        let files = self.tests.as_ref().map(|tests| tests.files.read(cx));
        files
            .and_then(|files| files.0.get(&state.entity_id()))
            .map_or_default(|file| file.lines.clone())
    }
}

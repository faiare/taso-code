//! プロジェクトのウィンドウの下端に出すステータスバー。
//!
//! 左にこのアプリが使っている CPU とメモリ、右に前面のエディタのカーソルの位置と選択の大きさを出す。

use std::ops::Range;
use std::time::Duration;

use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::component::status_bar::StatusBar as Bar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement, Styled as _, Subscription, Task, TestSupportExt as _,
    Window, div,
};

use crate::editor_tabs::EditorTabs;
use crate::resource_usage::{self, CpuMeter};

/// CPU とメモリを測り直す間隔。
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

pub struct StatusBar {
    editor: Option<ObservedEditor>,
    usage: Usage,
    /// ウィンドウが前面にある間だけ動かす、使用量の計測。
    sampling: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

/// 前面のタブのエディタと、そのカーソルの動きの見張り。
struct ObservedEditor {
    state: Entity<EditorState>,
    _changes: Subscription,
}

impl StatusBar {
    pub fn new(tabs: &Entity<EditorTabs>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let front_tab = cx.observe(tabs, |this, tabs, cx| {
            let state = tabs.read(cx).active_editor().cloned();
            this.follow(state, cx);
        });
        let activation = cx.observe_window_activation(window, Self::sample_while_active);
        let mut this = Self {
            editor: None,
            usage: Usage {
                cpu_percent: None,
                memory_mb: memory_mb(),
            },
            sampling: None,
            _subscriptions: [front_tab, activation],
        };
        this.sample_while_active(window, cx);
        this
    }

    /// 位置を出すエディタを `state` に替える。
    fn follow(&mut self, state: Option<Entity<EditorState>>, cx: &mut Context<Self>) {
        if self.editor.as_ref().map(|editor| &editor.state) == state.as_ref() {
            return;
        }
        self.editor = state.map(|state| ObservedEditor {
            _changes: cx.observe(&state, |_, _, cx| cx.notify()),
            state,
        });
        cx.notify();
    }

    /// ウィンドウが前面にある間だけ、使用量を測り続ける。見ていない間はアプリを起こさない。
    fn sample_while_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() {
            self.sampling = None;
            return;
        }
        if self.sampling.is_some() {
            return;
        }
        self.sampling = Some(cx.spawn(async move |this, cx| {
            let mut cpu = CpuMeter::start();
            loop {
                cx.background_executor().timer(SAMPLE_INTERVAL).await;
                let usage = Usage {
                    cpu_percent: Some(rounded(cpu.lap())),
                    memory_mb: memory_mb(),
                };
                if this
                    .update(cx, |this, cx| this.show_usage(usage, cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    /// 表示が変わるときだけ描き直す。
    fn show_usage(&mut self, usage: Usage, cx: &mut Context<Self>) {
        if self.usage != usage {
            self.usage = usage;
            cx.notify();
        }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = Bar::new().flex_none().w_full().py_0p5().left(
            item("resource-usage", self.usage.label()).tooltip(|window, cx| {
                Tooltip::new("このアプリの使用量（CPU は 1 コアを使い切ると 100%）")
                    .build(window, cx)
            }),
        );
        if let Some(editor) = &self.editor {
            let editor = editor.state.read(cx);
            let selections = editor.selections().into_iter().map(|(range, _)| range);
            if let Some(selection) = SelectionSize::of(editor.text(), selections) {
                bar = bar.right(item("selection-size", selection.label()));
            }
            let position = editor.cursor_position();
            bar = bar.right(item(
                "cursor-position",
                format!("{} 行、{} 列", position.line + 1, position.character + 1),
            ));
        }
        bar
    }
}

/// バーに並べる、読むだけの項目。
fn item(
    id: &'static str,
    label: impl Into<SharedString>,
) -> impl StatefulInteractiveElement + IntoElement {
    let label = label.into();
    div()
        .id(id)
        .flex_none()
        .whitespace_nowrap()
        .role(Role::Label)
        .test_support()
        .aria_label(label.clone())
        .child(label)
}

/// 出す単位に丸めた使用量。読めないものは `None`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Usage {
    cpu_percent: Option<u32>,
    memory_mb: Option<u64>,
}

impl Usage {
    fn label(self) -> String {
        let cpu = self
            .cpu_percent
            .map_or_else(|| "–".to_owned(), |percent| format!("{percent}%"));
        let memory = self
            .memory_mb
            .map_or_else(|| "–".to_owned(), |mb| format!("{mb} MB"));
        format!("CPU {cpu}　メモリ {memory}")
    }
}

#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn rounded(percent: f64) -> u32 {
    percent.round() as u32
}

fn memory_mb() -> Option<u64> {
    resource_usage::memory_bytes().map(|bytes| bytes / (1024 * 1024))
}

/// 選択している文字数（改行を含む）と行数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SelectionSize {
    chars: usize,
    lines: usize,
}

impl SelectionSize {
    /// `selections`（UTF-8 のバイトの範囲。重ならない）をまとめて数える。何も選んでいなければ `None`。
    ///
    /// 行の先頭で終わる選択では、その行を数えない（1 行を改行まで選ぶと 1 行）。
    /// 同じ行にある複数の選択は、1 行と数える。
    fn of(text: &Rope, selections: impl IntoIterator<Item = Range<usize>>) -> Option<Self> {
        let mut selections: Vec<_> = selections
            .into_iter()
            .filter(|range| !range.is_empty())
            .collect();
        if selections.is_empty() {
            return None;
        }
        selections.sort_unstable_by_key(|range| range.start);
        let mut size = Self { chars: 0, lines: 0 };
        // まだ数えていない最初の行。
        let mut uncounted = 0;
        for range in selections {
            size.chars += text.slice(range.clone()).len_chars();
            let first = text.offset_to_point(range.start).row.max(uncounted);
            let end = text.offset_to_point(range.end);
            let past = if end.column == 0 {
                end.row
            } else {
                end.row + 1
            };
            size.lines += past.saturating_sub(first);
            uncounted = uncounted.max(past);
        }
        Some(size)
    }

    fn label(self) -> String {
        format!("{} 文字、{} 行を選択", self.chars, self.lines)
    }
}

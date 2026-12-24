//! プロジェクトと単体のファイルのウィンドウの下端に出すステータスバー。
//!
//! 左にこのアプリが使っている CPU とメモリ、言語サーバーのダウンロードと準備の様子、右に前面の
//! エディタのカーソルの位置と選択の大きさを出す。

use std::ops::Range;
use std::time::Duration;

use gpui_kit::component::input::{EditorState, Rope, RopeExt as _};
use gpui_kit::component::status_bar::StatusBar as Bar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, StatefulInteractiveElement, Styled as _, Subscription, Task,
    TestSupportExt as _, Window, div,
};

use crate::editor_tabs::EditorTabs;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{Download, DownloadProgress, LanguageServers};
use crate::resource_usage::{self, CpuMeter};

/// CPU とメモリを測り直す間隔。
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

pub struct StatusBar {
    editor: Option<ObservedEditor>,
    /// vim の組での、エディタのモード。
    vim: Option<SharedString>,
    language_servers: Option<ObservedServers>,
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

/// ダウンロードと準備の様子を出す言語サーバーと、その見張り。
struct ObservedServers {
    servers: Entity<LanguageServers>,
    _changes: Subscription,
}

impl StatusBar {
    pub fn new(tabs: &Entity<EditorTabs>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let front_tab = cx.observe(tabs, |this, tabs, cx| {
            let vim = tabs.read(cx).vim_label(cx);
            if this.vim != vim {
                this.vim = vim;
                cx.notify();
            }
            let state = tabs.read(cx).active_editor().cloned();
            this.follow(state, cx);
        });
        let activation = cx.observe_window_activation(window, Self::sample_while_active);
        let mut this = Self {
            editor: None,
            vim: None,
            language_servers: None,
            usage: Usage::default(),
            sampling: None,
            _subscriptions: [front_tab, activation],
        };
        this.sample_while_active(window, cx);
        this
    }

    /// ダウンロードと準備の様子を出す言語サーバーを替える。制限モードでは `None`。
    pub fn set_language_servers(
        &mut self,
        servers: Option<Entity<LanguageServers>>,
        cx: &mut Context<Self>,
    ) {
        self.language_servers = servers.map(|servers| ObservedServers {
            _changes: cx.observe(&servers, |_, _, cx| cx.notify()),
            servers,
        });
        cx.notify();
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
                Tooltip::new(tr!(
                    "このアプリの使用量（CPU は 1 コアを使い切ると 100%）",
                    "Resources used by this app (100% CPU is one full core)",
                    "이 앱의 사용량(CPU는 코어 하나를 모두 쓰면 100%)"
                ))
                .build(window, cx)
            }),
        );
        if let Some(vim) = &self.vim {
            bar = bar.left(item("vim-mode", vim.clone()));
        }
        if let Some(language) = &self.language_servers {
            let servers = language.servers.read(cx);
            for (ix, download) in servers.downloads().iter().enumerate() {
                bar = bar.left(item(("download", ix), download_label(download)));
            }
            let preparing = servers.preparing();
            if !preparing.is_empty() {
                let names = preparing.join(tr!("、", ", ", ", "));
                let servers = plural(preparing.len(), "server", "servers");
                bar = bar.left(item(
                    "preparing-servers",
                    tr_format!(
                        "言語サーバーを準備中（{names}）",
                        "Preparing language {servers} ({names})",
                        "언어 서버 준비 중({names})"
                    ),
                ));
            }
        }
        if let Some(editor) = &self.editor {
            let editor = editor.state.read(cx);
            let selections = editor.selections().into_iter().map(|(range, _)| range);
            if let Some(selection) = SelectionSize::of(editor.text(), selections) {
                bar = bar.right(item("selection-size", selection.label()));
            }
            let position = editor.cursor_position();
            let (line, column) = (position.line + 1, position.character + 1);
            bar = bar.right(item(
                "cursor-position",
                tr_format!(
                    "{line} 行、{column} 列",
                    "Ln {line}, Col {column}",
                    "줄 {line}, 열 {column}"
                ),
            ));
        }
        bar
    }
}

/// バーに並べる、読むだけの項目。
fn item(
    id: impl Into<ElementId>,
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

fn download_label(download: &Download) -> String {
    let name = download.name;
    match download.progress {
        DownloadProgress::Downloading(None) => tr_format!(
            "{name} をダウンロード中",
            "Downloading {name}",
            "{name} 다운로드 중"
        ),
        DownloadProgress::Downloading(Some(percent)) => {
            tr_format!(
                "{name} をダウンロード中 {percent}%",
                "Downloading {name} {percent}%",
                "{name} 다운로드 중 {percent}%"
            )
        }
        DownloadProgress::Installing => tr_format!(
            "{name} をインストール中",
            "Installing {name}",
            "{name} 설치 중"
        ),
    }
}

/// 出す単位に丸めた使用量。まだ測っていないものと、読めないものは `None`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
        tr_format!(
            "CPU {cpu}　メモリ {memory}",
            "CPU {cpu}  Memory {memory}",
            "CPU {cpu}  메모리 {memory}"
        )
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
        let Self { chars, lines } = self;
        let characters = plural(chars, "char", "chars");
        let rows = plural(lines, "line", "lines");
        tr_format!(
            "{chars} 文字、{lines} 行を選択",
            "{chars} {characters}, {lines} {rows} selected",
            "{chars}자, {lines}줄 선택"
        )
    }
}

#[cfg(test)]
// 選択が 1 つだけの場合も、範囲の並びとして渡す。
#[expect(clippy::single_range_in_vec_init)]
mod tests {
    use std::ops::Range;

    use gpui_kit::component::input::Rope;

    use super::{SelectionSize, Usage};

    fn size(text: &str, selections: &[Range<usize>]) -> Option<SelectionSize> {
        SelectionSize::of(&Rope::from(text), selections.iter().cloned())
    }

    #[test]
    fn nothing_selected_has_no_size() {
        assert_eq!(size("abc", &[]), None);
    }

    #[test]
    fn only_empty_ranges_have_no_size() {
        assert_eq!(size("ab\ncd", &[0..0, 3..3, 5..5]), None);
    }

    #[test]
    fn a_selection_within_a_line_counts_one_line() {
        assert_eq!(
            size("abcdef", &[1..4]),
            Some(SelectionSize { chars: 3, lines: 1 })
        );
    }

    #[test]
    fn characters_are_counted_instead_of_bytes() {
        let text = "日本語😀a";
        assert_eq!(
            size(text, &[0..text.len()]),
            Some(SelectionSize { chars: 5, lines: 1 })
        );
    }

    #[test]
    fn newlines_count_as_characters() {
        // "b\ncd\ne"
        assert_eq!(
            size("ab\ncd\nef", &[1..7]),
            Some(SelectionSize { chars: 6, lines: 3 })
        );
    }

    #[test]
    fn a_line_selected_with_its_newline_is_one_line() {
        assert_eq!(
            size("ab\ncd", &[0..3]),
            Some(SelectionSize { chars: 3, lines: 1 })
        );
    }

    #[test]
    fn a_line_where_the_selection_ends_at_its_start_is_not_counted() {
        assert_eq!(
            size("ab\ncd\nef", &[0..6]),
            Some(SelectionSize { chars: 6, lines: 2 })
        );
    }

    #[test]
    fn a_selected_newline_alone_is_one_line() {
        assert_eq!(
            size("ab\ncd", &[2..3]),
            Some(SelectionSize { chars: 1, lines: 1 })
        );
    }

    #[test]
    fn several_selections_on_one_line_count_it_once() {
        assert_eq!(
            size("abcdef", &[0..1, 2..3, 4..6]),
            Some(SelectionSize { chars: 4, lines: 1 })
        );
    }

    #[test]
    fn selections_on_separate_lines_add_up() {
        // 2 行目は選んでいないので数えない。
        assert_eq!(
            size("ab\ncd\nef", &[0..1, 6..8]),
            Some(SelectionSize { chars: 3, lines: 2 })
        );
    }

    #[test]
    fn a_line_shared_by_two_multiline_selections_is_counted_once() {
        // 1〜2 行目と、2〜3 行目。
        assert_eq!(
            size("abc\ndef\nghi", &[1..5, 6..9]),
            Some(SelectionSize { chars: 7, lines: 3 })
        );
    }

    #[test]
    fn the_order_of_the_selections_does_not_matter() {
        let text = "abc\ndef\nghi";

        assert_eq!(size(text, &[6..9, 1..5]), size(text, &[1..5, 6..9]));
        assert_eq!(
            size(text, &[10..11, 0..1, 5..6]),
            Some(SelectionSize { chars: 3, lines: 3 })
        );
    }

    #[test]
    fn empty_ranges_among_selections_are_ignored() {
        // 選択のないカーソルがある行は数えない。
        assert_eq!(
            size("ab\ncd\nef", &[7..7, 0..2, 4..4]),
            Some(SelectionSize { chars: 2, lines: 1 })
        );
    }

    #[test]
    fn the_selection_label_shows_characters_and_lines() {
        let size = SelectionSize {
            chars: 16,
            lines: 3,
        };

        assert_eq!(size.label(), "16 文字、3 行を選択");
    }

    #[test]
    fn the_usage_label_shows_cpu_and_memory_separated_by_a_fullwidth_space() {
        let usage = Usage {
            cpu_percent: Some(3),
            memory_mb: Some(120),
        };

        assert_eq!(usage.label(), "CPU 3%\u{3000}メモリ 120 MB");
    }

    #[test]
    fn unmeasured_usage_is_shown_as_a_dash() {
        assert_eq!(Usage::default().label(), "CPU –\u{3000}メモリ –");
    }

    #[test]
    fn each_unmeasured_value_is_shown_as_a_dash_by_itself() {
        let cpu_only = Usage {
            cpu_percent: Some(250),
            memory_mb: None,
        };
        let memory_only = Usage {
            cpu_percent: None,
            memory_mb: Some(0),
        };

        assert_eq!(cpu_only.label(), "CPU 250%\u{3000}メモリ –");
        assert_eq!(memory_only.label(), "CPU –\u{3000}メモリ 0 MB");
    }
}

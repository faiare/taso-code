//! TODO のツールウィンドウ。プロジェクトの `TODO` などのコメントを、ファイルごとにまとめて並べる。
//!
//! 索引は持たず、開いたときと、読み直すよう頼まれたときにだけ `git grep` で調べる。出すのは調べた
//! ときの写しで、その後の編集には合わせず、移動するときに行の文から探し直す。

mod comments;

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Position, Rope, RopeExt as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::v_flex;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, FontWeight,
    HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledText, TestSupportExt as _,
    UniformListScrollHandle, Window, div, uniform_list,
};

use crate::editor_tabs::{EditorTabs, Tenure};
use crate::exclusions::Exclusions;
use crate::file_types;
use crate::git::{self, GrepCancel, GrepError, GrepLine, GrepQuery, GrepResult};
use crate::grouped_rows::{self, file_row, line_row};
use crate::line_anchor;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{self, Encoding};
use crate::text_search::{Failure, Running, save_open_files};

/// 探す語。変数の名前などと取り違えないよう、大文字のものだけ。
const KEYWORDS: [&str; 4] = ["TODO", "FIXME", "HACK", "XXX"];

/// 調べる行の数の上限。超えたら、探すのをやめる。
const MAX_LINES: usize = 5_000;

/// 選んだ TODO へ移動する。
#[derive(Clone)]
pub struct OpenTodo {
    pub path: PathBuf,
    /// 0 から数えた行。
    line: u32,
    /// 行の先頭からのバイト数。
    column: u32,
    /// `column` のうち、字下げの長さ。
    indent: u32,
    /// 調べたときの行の文。
    text: String,
    /// ダブルクリックで選んだら、タブを残す。
    pub tenure: Tenure,
}

impl OpenTodo {
    /// `text` の中の、いまの位置。調べた後に行がずれていても、同じ文の行を指す。
    pub fn position_in(&self, text: &Rope) -> Position {
        let found = usize::try_from(self.line)
            .ok()
            .and_then(|row| line_anchor::find(text, row, &self.text));
        let (row, column) = match found {
            // 字下げが変わっていても、同じ語を指す。
            Some(row) => (
                u32::try_from(row).unwrap_or(self.line),
                self.column - self.indent + indent_of(text.slice_line(row).chars()),
            ),
            None => (self.line, self.column),
        };
        lsp::to_editor_position(text, Position::new(row, column), Encoding::Utf8)
    }
}

/// 字下げの長さ（バイト）。
fn indent_of(line: impl Iterator<Item = char>) -> u32 {
    let indent = line.take_while(|ch| ch.is_whitespace());
    u32::try_from(indent.map(char::len_utf8).sum::<usize>()).unwrap_or(0)
}

impl EventEmitter<OpenTodo> for Todos {}

/// 一覧の 1 行。値は `GrepResult` の中の番号。
#[derive(Clone, Copy)]
enum Row {
    File(usize),
    Line { file: usize, line: usize },
}

/// 最後に終わった検索の結果。
enum Outcome {
    Found { result: GrepResult, rows: Vec<Row> },
    Failed(GrepError),
}

pub struct Todos {
    root: PathBuf,
    editor: Entity<EditorTabs>,
    exclusions: Entity<Exclusions>,
    /// 一覧が見えているか。見えていない間は調べず、結果も持たない。
    shown: bool,
    running: Option<Running>,
    outcome: Option<Outcome>,
    scroll_handle: UniformListScrollHandle,
}

impl Todos {
    pub fn new(root: PathBuf, editor: Entity<EditorTabs>, exclusions: Entity<Exclusions>) -> Self {
        Self {
            root,
            editor,
            exclusions,
            shown: false,
            running: None,
            outcome: None,
            scroll_handle: UniformListScrollHandle::default(),
        }
    }

    pub fn is_shown(&self) -> bool {
        self.shown
    }

    /// 一覧が見えるようになったら調べ、見えなくなったら結果を捨てる。`git` を呼ぶので、制限モードでは
    /// `shown` にしない。
    pub fn set_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        self.running = None;
        self.outcome = None;
        if shown {
            self.refresh(window, cx);
        }
        cx.notify();
    }

    /// 調べ直す。結果が出るまでは、前の結果を出しておく。
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.running = None;
        if !self.shown {
            return;
        }
        cx.notify();
        let cancel = GrepCancel::default();
        let root = self.root.clone();
        let task = cx.spawn_in(window, {
            let cancel = cancel.clone();
            async move |this, cx| {
                let Ok((saved, excluded)) = this.update_in(cx, |this, window, cx| {
                    let excluded = this
                        .exclusions
                        .update(cx, |exclusions, cx| exclusions.settled(cx));
                    (save_open_files(&this.editor, window, cx), excluded)
                }) else {
                    return;
                };
                // 保存できなかったものは、ディスクの内容で探す。
                saved.await.ok();
                let excluded = excluded.await;
                let found = cx
                    .background_spawn(async move {
                        git::grep(&root, &query(), &excluded, MAX_LINES, &cancel)
                    })
                    .await;
                let outcome = match found {
                    Ok(mut result) => {
                        let Ok(languages) = this.update(cx, |this, cx| {
                            let files = result.files.iter();
                            files
                                .map(|file| {
                                    file_types::language_of(Some(&this.root), &file.path, cx)
                                })
                                .collect::<Vec<_>>()
                        }) else {
                            return;
                        };
                        cx.background_spawn(async move {
                            for (file, language) in result.files.iter_mut().zip(languages) {
                                comments::keep_comments(file, language);
                            }
                            result.files.retain(|file| !file.lines.is_empty());
                            let rows = rows(&result);
                            Outcome::Found { result, rows }
                        })
                        .await
                    }
                    Err(error) => Outcome::Failed(error),
                };
                this.update(cx, |this, cx| {
                    this.running = None;
                    this.outcome = Some(outcome);
                    cx.notify();
                })
                .ok();
            }
        });
        self.running = Some(Running::new(cancel, task));
    }

    /// 一覧の上に出す、見つけた数。
    fn summary(&self) -> Option<SharedString> {
        let Some(Outcome::Found { result, .. }) = &self.outcome else {
            return None;
        };
        if self.running.is_some() {
            return Some(searching().into());
        }
        let files = result.files.len();
        let lines: usize = result.files.iter().map(|file| file.lines.len()).sum();
        let items = plural(lines, "item", "items");
        let files_noun = plural(files, "file", "files");
        let text = if result.truncated {
            tr_format!(
                "{lines} 件（{files} ファイル）。該当する行が多いので、{MAX_LINES} 行までを調べました",
                "{lines} {items} in {files} {files_noun}. Only the first {MAX_LINES} matching lines \
                 were checked",
                "{lines}개(파일 {files}개). 해당하는 줄이 많아 {MAX_LINES}줄까지만 확인했습니다"
            )
        } else {
            tr_format!(
                "{lines} 件（{files} ファイル）",
                "{lines} {items} in {files} {files_noun}",
                "{lines}개(파일 {files}개)"
            )
        };
        Some(text.into())
    }

    /// 一覧の代わりに出す文。
    fn message(&self) -> Option<SharedString> {
        match &self.outcome {
            Some(Outcome::Failed(error)) => Some(Failure::Search(error.clone()).to_string().into()),
            Some(Outcome::Found { rows, result }) if rows.is_empty() && !result.truncated => Some(
                tr!(
                    "TODO・FIXME・HACK・XXX のコメントはありません",
                    "There are no TODO, FIXME, HACK, or XXX comments",
                    "TODO, FIXME, HACK, XXX 주석이 없습니다"
                )
                .into(),
            ),
            Some(Outcome::Found { .. }) => None,
            None => Some(searching().into()),
        }
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(Outcome::Found { result, rows }) = &self.outcome else {
            return Vec::new();
        };
        range
            .filter_map(|ix| Some((ix, *rows.get(ix)?)))
            .map(|(ix, row)| match row {
                Row::File(file) => {
                    let found = &result.files[file];
                    file_row(row_id(ix), &self.root, &found.path, found.lines.len(), cx)
                }
                Row::Line { file, line } => {
                    let found = &result.files[file];
                    Self::render_line(ix, &found.path, &found.lines[line], cx)
                }
            })
            .collect()
    }

    fn render_line(ix: usize, path: &Path, line: &GrepLine, cx: &Context<Self>) -> AnyElement {
        let mark = HighlightStyle {
            color: Some(cx.theme().warning),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        let text = StyledText::new(line.text.clone())
            .with_highlights(line.matches.iter().map(|range| (range.clone(), mark)));
        let path = path.to_path_buf();
        let (row, column) = (line.line, line.column);
        let source = line.source.as_ref();
        let anchor = source.map_or_default(|source| line_anchor::text_of(source.text.chars()));
        let indent = source.map_or(0, |source| indent_of(source.text.chars()));
        line_row(row_id(ix), row + 1, &line.text, text, None, cx)
            .on_click(cx.listener(move |_, event, _, cx| {
                cx.emit(OpenTodo {
                    path: path.clone(),
                    line: row,
                    column,
                    indent,
                    text: anchor.clone(),
                    tenure: Tenure::of_click(event),
                });
            }))
            .into_any_element()
    }
}

fn query() -> GrepQuery {
    let words = KEYWORDS.join("|");
    GrepQuery {
        // `\b` は、日本語が続く語（`TODOを`）の終わりとみなすかが、`git` の版で違う。
        text: format!("(?<![A-Za-z0-9_])(?:{words})(?![A-Za-z0-9_])"),
        case_sensitive: true,
        regex: true,
        ..GrepQuery::default()
    }
}

fn searching() -> &'static str {
    tr!("調べています…", "Searching…", "찾는 중…")
}

fn row_id(ix: usize) -> ElementId {
    ElementId::Name(format!("todo:{ix}").into())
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

/// 一覧の代わりに出す文。
pub fn message(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    grouped_rows::message("todos-message", text, cx)
}

impl Render for Todos {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(text) = self.message() {
            return message(text, cx);
        }
        let count = match &self.outcome {
            Some(Outcome::Found { rows, .. }) => rows.len(),
            _ => 0,
        };
        v_flex()
            .size_full()
            .children(self.summary().map(|summary| {
                div()
                    .id("todos-summary")
                    .role(Role::Status)
                    .test_support()
                    .aria_label(summary.clone())
                    .flex_none()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(summary)
            }))
            .child(
                div()
                    .id("todos-list")
                    .role(Role::List)
                    .aria_label("TODO")
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "todo-rows",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                this.render_rows(range, cx)
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll_handle),
                    )
                    .vertical_scrollbar(&self.scroll_handle),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use gpui_kit::component::input::{Position, Rope};

    use super::{MAX_LINES, OpenTodo, query};
    use crate::editor_tabs::Tenure;
    use crate::exclusions::ExcludedDirs;
    use crate::git::{self, GrepCancel};

    #[test]
    fn only_whole_upper_case_words_are_searched() {
        let dir = tempfile::tempdir().unwrap();
        let text = "// TODOを直す\n// todo\nTODOS\nMY_TODO\nXXXX\n// (FIXME)\n// HACK: x\nXXX\n";
        fs::write(dir.path().join("a.rs"), text).unwrap();
        let excluded = ExcludedDirs::default();
        let cancel = GrepCancel::default();
        let found = git::grep(dir.path(), &query(), &excluded, MAX_LINES, &cancel).unwrap();
        let lines: Vec<u32> = found.files[0].lines.iter().map(|it| it.line + 1).collect();
        assert_eq!(lines, [1, 6, 7, 8]);
    }

    #[test]
    fn a_todo_is_followed_to_where_its_line_moved() {
        let todo = OpenTodo {
            path: "a.rs".into(),
            line: 1,
            column: 5,
            indent: 1,
            text: "日 TODO x".into(),
            tenure: Tenure::Tentative,
        };
        let moved = Rope::from("a\nb\nc\n   日 TODO x\n");
        assert_eq!(todo.position_in(&moved), Position::new(3, 5));
        // なくなっていれば、元の行に移る。
        let gone = Rope::from("a\nbcdefghijk\n");
        assert_eq!(todo.position_in(&gone), Position::new(1, 5));
    }
}

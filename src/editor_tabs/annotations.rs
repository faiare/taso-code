//! エディタの行の左に出す、その行を最後に変えたコミットの日付と作者（`git blame`）。
//!
//! 本文を編集するか HEAD が動いたら、行や内容が合わなくなるので消す。

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, RopeExt as _};
use gpui_kit::{
    Bounds, ContentMask, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Styled as _, Task, TestSupportExt as _, TextAlign, TextRun, Window, canvas, div, font,
    point, px,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use super::EditorTabs;
use crate::git::Blame;
use crate::git_state::GitState;
use crate::localization::tr;
use crate::notifications::Notice;

/// 注釈の列の幅。
pub(super) const WIDTH: Pixels = px(190.);

/// 注釈を付ける行数の上限。`git` の出力は、行ごとに増える。
const MAX_LINES: usize = 100_000;

pub(super) enum Annotations {
    /// 保存して、`git` の答えを待っている。落とすと取りやめる。
    Reading { _task: Task<()> },
    Shown {
        /// 調べたときの HEAD。
        head: Option<String>,
        blame: Rc<Blame>,
    },
}

impl EditorTabs {
    /// 前面のエディタに、注釈を出しているか、読んでいる途中か。
    pub fn is_annotated(&self) -> bool {
        self.active_file()
            .is_some_and(|file| file.annotations.is_some())
    }

    /// 前面のエディタに注釈を付けられるか。
    pub fn can_annotate(&self, cx: &gpui_kit::App) -> bool {
        self.active_file().is_some_and(|file| {
            file.shows_editor()
                && !file.light
                && file.state.read(cx).text().lines_len() <= MAX_LINES
        })
    }

    /// 前面のエディタの注釈を消す。
    pub fn close_annotations(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = self.active_file().map(|file| file.state.clone())
            && let Some(file) = self.file_of(&state)
        {
            file.annotations = None;
            cx.notify();
        }
    }

    /// 前面のファイル（リポジトリの最上位から見て `path`）に注釈を付ける。
    pub fn annotate(
        &mut self,
        path: String,
        git: &Entity<GitState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_annotate(cx) {
            return;
        }
        let Some(state) = self.active_editor().cloned() else {
            return;
        };
        // `git` はディスクの中身を調べるので、先に保存して本文と揃える。
        let saved = self.flush(window, cx);
        let git = git.downgrade();
        let task = cx.spawn({
            let state = state.clone();
            async move |this, cx| {
                saved.await;
                let is_dirty = this
                    .update(cx, |this, _| {
                        this.file_of(&state)
                            .is_none_or(|file| file.revision.is_dirty())
                    })
                    .unwrap_or(true);
                let result = if is_dirty {
                    Err(tr!(
                        "保存していない変更があります。保存してからやり直してください。",
                        "The file has unsaved changes. Save it and try again.",
                        "저장하지 않은 변경 사항이 있습니다. 저장한 후 다시 시도하세요."
                    )
                    .to_owned())
                } else {
                    let Ok((head, blame)) = git.update(cx, |git, cx| {
                        let head = git.loaded().snapshot().head().oid().map(str::to_owned);
                        (head, git.blame(path, cx))
                    }) else {
                        return;
                    };
                    blame
                        .await
                        .map(|blame| (head, blame))
                        .map_err(|error| error.to_string())
                };
                this.update(cx, |this, cx| {
                    let Some(file) = this.file_of(&state) else {
                        return;
                    };
                    match result {
                        Ok((head, blame)) => {
                            let blame = Rc::new(blame);
                            file.annotations = Some(Box::new(Annotations::Shown { head, blame }));
                        }
                        Err(error) => {
                            file.annotations = None;
                            cx.emit(Notice::error(error).title(tr!(
                                "注釈を付けられません",
                                "Couldn't annotate the file",
                                "주석을 표시할 수 없습니다"
                            )));
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        if let Some(file) = self.file_of(&state) {
            file.annotations = Some(Box::new(Annotations::Reading { _task: task }));
        }
    }

    /// `head` でない HEAD で調べた注釈を消す。
    pub fn keep_annotations(&mut self, current: Option<&str>, cx: &mut Context<Self>) {
        for file in self.tabs.iter_mut().filter_map(super::OpenTab::file_mut) {
            if let Some(Annotations::Shown { head, .. }) = file.annotations.as_deref()
                && head.as_deref() != current
            {
                file.annotations = None;
                cx.notify();
            }
        }
    }
}

/// 注釈の列。エディタの左に空けた [`WIDTH`] の幅に重ねる。エディタの後に描く。
pub(super) fn column(state: &Entity<EditorState>, blame: Rc<Blame>) -> impl IntoElement + use<> {
    let state = state.clone();
    div()
        .id("annotations")
        .test_support()
        .absolute()
        .top_0()
        .left_0()
        .h_full()
        .w(WIDTH)
        .child(
            canvas(
                |_, _, _| (),
                move |column, (), window, cx| {
                    let editor = state.read(cx);
                    let shown: Vec<_> = editor
                        .visible_row_range()
                        .unwrap_or_default()
                        .filter_map(|line| {
                            let commit = blame.commit(line)?;
                            let start = editor.text().line_start_offset(line);
                            let row = editor.range_to_bounds(&(start..start))?;
                            let text = format!("{}  {}", date(commit.timestamp), commit.author);
                            Some((text, row))
                        })
                        .collect();
                    let theme = cx.theme();
                    let color = theme.muted_foreground;
                    let font = font(theme.mono_font_family.clone());
                    let font_size = theme.mono_font_size * 0.9;
                    let padding = px(8.);
                    let mask = ContentMask {
                        bounds: Bounds::from_corners(
                            column.origin,
                            point(column.right() - padding, column.bottom()),
                        ),
                    };
                    window.with_content_mask(Some(mask), |window| {
                        for (text, row) in shown {
                            let run = TextRun {
                                len: text.len(),
                                font: font.clone(),
                                color,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            window
                                .text_system()
                                .shape_line(text.into(), font_size, &[run], None)
                                .paint(
                                    point(column.left() + padding, row.top()),
                                    row.size.height,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                )
                                .ok();
                        }
                    });
                },
            )
            .size_full(),
        )
}

/// 利用者の地域での日付。
fn date(timestamp: i64) -> String {
    Timestamp::from_second(timestamp).map_or_else(
        |_| String::new(),
        |time| {
            TimeZone::system()
                .to_datetime(time)
                .strftime("%Y/%m/%d")
                .to_string()
        },
    )
}

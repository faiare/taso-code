//! 言語サーバーの知っている名前の種類で、構文木では見分けられない名前の色を直す。
//!
//! 部品のセマンティックトークンの受け口は、色の範囲が編集に合わせて動かず、種類の一覧も 1 つしか
//! 持てないので、編集に合わせて動く文字の装飾に出す。

use std::ops::Range;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, TextDecoration, TextDecorationCollection};
use gpui_kit::{App, Context, Entity, Task};

use super::servers::{SETTLE_DELAY, is_covered, rows_around};
use super::{EditorTabs, OpenTab};
use crate::lsp::{LanguageServers, NameToken};

/// 1 つのファイルの、種類で色を付けた名前。
#[derive(Default)]
pub(super) struct NameColors {
    /// 初めて出すときに作る。
    marks: Option<TextDecorationCollection>,
    /// 尋ね終えた行。編集されるか、尋ねられなければ `None`。
    rows: Option<Range<usize>>,
    /// 尋ねている行と、その処理。落とすと取りやめる。
    asking: Option<(Range<usize>, Task<()>)>,
}

impl NameColors {
    pub(super) fn clear(&mut self, cx: &mut App) {
        self.outdate();
        if let Some(marks) = &self.marks {
            marks.clear(cx);
        }
    }

    /// 本文が変わった。出している色は、新しい答えが届くまで、編集に合わせて動かして残す。
    pub(super) fn outdate(&mut self) {
        self.rows = None;
        self.asking = None;
    }
}

impl EditorTabs {
    /// 見えている所をまだ尋ねていなければ、落ち着いてから尋ねる。
    pub(super) fn color_names(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        // まだ描いていなければ、描いたときに呼ばれる。
        let Some(visible) = state.read(cx).visible_row_range() else {
            return;
        };
        // 待つ間に持ち続けると、アプリを終えるときにサーバーを止められない。
        let Some(servers) = self
            .servers
            .as_ref()
            .map(|source| source.servers.downgrade())
        else {
            return;
        };
        if !self.is_front(state) {
            return;
        }
        let Some(file) = self.file_of(state) else {
            return;
        };
        let colors = &mut file.answers.name_colors;
        if colors
            .rows
            .as_ref()
            .is_some_and(|rows| is_covered(rows, &visible))
        {
            colors.asking = None;
            return;
        }
        if colors
            .asking
            .as_ref()
            .is_some_and(|(rows, _)| is_covered(rows, &visible))
        {
            return;
        }
        let rows = rows_around(Some(visible), state.read(cx).text());
        let editor = state.clone();
        let asked = rows.clone();
        let asking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE_DELAY).await;
            let Ok(finding) = servers.update(cx, |_, cx| {
                LanguageServers::name_tokens(editor.clone(), asked.clone(), cx)
            }) else {
                return;
            };
            let found = finding.await;
            this.update(cx, |this, cx| {
                // 尋ねられなければ、前の色を残し、サーバーの準備が進んだら尋ね直す。
                if let Ok(found) = found {
                    this.show_name_colors(&editor, asked, &found, cx);
                }
            })
            .ok();
        });
        colors.asking = Some((rows, asking));
    }

    /// サーバーが、前の答えはもう古いと知らせてきた。
    pub(super) fn name_colors_outdated(&mut self, cx: &mut Context<Self>) {
        for file in self.tabs.iter_mut().filter_map(OpenTab::file_mut) {
            file.answers.name_colors.outdate();
        }
        self.consult_servers(cx);
    }

    /// サーバーの準備が進んだ。尋ねられなかったものを、尋ね直す。
    pub(super) fn retry_name_colors(
        &mut self,
        state: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        if let Some(file) = self.file_of(state)
            && let Some((_, asking)) = &file.answers.name_colors.asking
            && asking.is_ready()
        {
            file.answers.name_colors.asking = None;
        }
        self.color_names(state, cx);
    }

    fn show_name_colors(
        &mut self,
        state: &Entity<EditorState>,
        rows: Range<usize>,
        found: &[NameToken],
        cx: &mut Context<Self>,
    ) {
        let syntax = cx.theme().highlight_theme.style.syntax.clone();
        let Some(file) = self.file_of(state) else {
            return;
        };
        let colors = &mut file.answers.name_colors;
        colors.rows = Some(rows);
        colors.asking = None;
        let decorations: Vec<_> = found
            .iter()
            .filter_map(|name| {
                let style = syntax.style(name.kind.syntax_name())?;
                Some(TextDecoration::new(name.range.clone(), style))
            })
            .collect();
        if let Some(marks) = &colors.marks {
            marks.set(decorations, cx);
        } else if !decorations.is_empty() {
            colors.marks = Some(state.update(cx, |state, cx| {
                state.create_decorations_collection(decorations, cx)
            }));
        }
    }

    /// `state` で、種類の色を付けている範囲。
    #[cfg(test)]
    pub(crate) fn colored_names(
        &mut self,
        state: &Entity<EditorState>,
        cx: &App,
    ) -> Vec<Range<usize>> {
        self.file_of(state)
            .and_then(|file| file.answers.name_colors.marks.as_ref())
            .map_or_default(|marks| marks.get_ranges(cx))
    }
}

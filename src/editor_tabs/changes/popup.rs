//! 変更の塊の、変更前の行を見せる小窓。塊のすぐ下か上に重ね、元に戻すボタンと、前後の変更へ移る
//! ボタンを付ける。

use std::ops::Range;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{EditorState, Escape};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AvailableSpace, Bounds, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, canvas, div, point, px, size,
};

use super::super::{EditorTabs, OpenFile};
use super::compare::{Base, Kind, LineChange};
use crate::localization::{plural, tr, tr_format};

/// 見せる変更前の行数の上限。
const MAX_LINES: usize = 200;
/// 1 行に見せる文字数の上限。長い行を組むと、画面が固まる。
const MAX_CHARS: usize = 500;
const MAX_WIDTH: Pixels = px(760.);
const MAX_BODY_HEIGHT: Pixels = px(220.);
/// 本文の端との間。
const MARGIN: Pixels = px(8.);

/// 1 つの変更を見せている小窓。
pub struct Popup {
    pub state: Entity<EditorState>,
    pub change: LineChange,
    /// 出したときのカーソルの位置。動いたら閉じる。
    pub cursor: usize,
    /// 変更前の行。長すぎるものは切ってある。
    lines: Vec<SharedString>,
}

impl Popup {
    /// `tab` は、タブの幅。
    pub fn new(
        state: Entity<EditorState>,
        change: LineChange,
        base: &Base,
        tab: usize,
        cursor: usize,
    ) -> Self {
        let lines = base.old_text(&change).lines().take(MAX_LINES);
        Self {
            lines: lines.map(|line| shortened(line, tab)).collect(),
            state,
            change,
            cursor,
        }
    }

    pub fn shows(&self, state: &Entity<EditorState>, change: &LineChange) -> bool {
        self.state == *state && self.change == *change
    }

    pub fn title(&self) -> String {
        let (added, removed) = (self.change.rows.len(), self.change.old_rows);
        match self.change.kind() {
            Kind::Added => {
                let lines = plural(added, "line", "lines");
                tr_format!(
                    "{added} 行を追加",
                    "Added {added} {lines}",
                    "{added}줄 추가됨"
                )
            }
            Kind::Deleted => {
                let lines = plural(removed, "line", "lines");
                tr_format!(
                    "{removed} 行を削除",
                    "Deleted {removed} {lines}",
                    "{removed}줄 삭제됨"
                )
            }
            Kind::Modified => {
                let lines = plural(added, "line", "lines");
                tr_format!(
                    "{removed} 行を {added} 行に変更",
                    "Changed {removed} to {added} {lines}",
                    "{removed}줄을 {added}줄로 변경함"
                )
            }
        }
    }
}

/// 1 行を、タブを空白にし、長すぎれば切った形にする。
fn shortened(line: &str, tab: usize) -> SharedString {
    let mut shown = String::new();
    let mut column = 0;
    for (ix, character) in line.chars().enumerate() {
        if ix == MAX_CHARS {
            shown.push('…');
            break;
        }
        if character == '\t' {
            let width = tab.max(1) - column % tab.max(1);
            shown.extend(std::iter::repeat_n(' ', width));
            column += width;
        } else {
            shown.push(character);
            column += 1;
        }
    }
    shown.into()
}

impl EditorTabs {
    /// Esc で小窓を閉じる。出していなければ、部品に任せる。
    pub(in crate::editor_tabs) fn escape_change_popup(
        &mut self,
        _: &Escape,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.active_editor().cloned()
            && self.close_change_popup(&state, cx)
        {
            cx.stop_propagation();
        }
    }

    pub(in crate::editor_tabs) fn render_change_popup(
        &self,
        file: &OpenFile,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let popup = self
            .change_popup
            .as_ref()
            .filter(|popup| popup.state == file.state)?;
        let mut panel = Self::render_change(popup, cx);
        let (state, rows) = (popup.state.clone(), popup.change.rows.clone());
        // エディタの後に置き、この描画で決まった行の位置に合わせる。
        let overlay = canvas(
            move |area, window, cx| {
                let left = {
                    let editor = state.read(cx);
                    editor.input_bounds().left() + editor.line_number_width()
                };
                let width = (area.right() - left - MARGIN * 2.).clamp(px(0.), MAX_WIDTH);
                let space = size(AvailableSpace::Definite(width), AvailableSpace::MinContent);
                let height = panel.layout_as_root(space, window, cx).height;
                let top = place(state.read(cx), &rows, area, height)?;
                panel.prepaint_at(point(left + MARGIN, top), window, cx);
                Some(panel)
            },
            |_, panel, window, cx| {
                if let Some(mut panel) = panel {
                    panel.paint(window, cx);
                }
            },
        );
        Some(overlay.absolute().top_0().left_0().size_full())
    }

    fn render_change(popup: &Popup, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (state, change) = (popup.state.clone(), popup.change.clone());
        v_flex()
            .id("change-popup")
            .test_support()
            .w_full()
            .occlude()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .shadow_md()
            .on_mouse_down_out(cx.listener({
                let (state, change) = (state.clone(), change.clone());
                move |this, _, _, cx| {
                    let popup = this.change_popup.as_ref();
                    if popup.is_some_and(|popup| popup.shows(&state, &change)) {
                        this.close_change_popup(&state, cx);
                    }
                }
            }))
            .child(Self::render_change_header(popup, cx))
            .children(Self::render_old_lines(popup, cx))
            .into_any_element()
    }

    /// 何が変わったかと、操作のボタン。
    fn render_change_header(popup: &Popup, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (state, change) = (popup.state.clone(), popup.change.clone());
        h_flex()
            .gap_1()
            .px_2()
            .py_1()
            .text_sm()
            .child(
                div()
                    .id("change-title")
                    .test_support()
                    .role(Role::Label)
                    .aria_label(popup.title())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(popup.title()),
            )
            .child(
                Button::new("previous-change")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ArrowUp)
                    .tooltip(tr!("前の変更", "Previous change", "이전 변경 사항"))
                    .on_click(cx.listener({
                        let state = state.clone();
                        move |this, _, window, cx| {
                            this.go_to_change(&state, false, window, cx);
                        }
                    })),
            )
            .child(
                Button::new("next-change")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ArrowDown)
                    .tooltip(tr!("次の変更", "Next change", "다음 변경 사항"))
                    .on_click(cx.listener({
                        let state = state.clone();
                        move |this, _, window, cx| {
                            this.go_to_change(&state, true, window, cx);
                        }
                    })),
            )
            .child(
                Button::new("revert-change")
                    .outline()
                    .xsmall()
                    .label(tr!("元に戻す", "Revert", "되돌리기"))
                    .on_click(cx.listener({
                        let state = state.clone();
                        move |this, _, window, cx| {
                            this.revert_change(&state, &change, window, cx);
                        }
                    })),
            )
            .child(
                Button::new("close-change")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(tr!("閉じる", "Close", "닫기"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_change_popup(&state, cx);
                    })),
            )
    }

    /// 変更前の行。追加した行なら `None`。
    fn render_old_lines(popup: &Popup, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if popup.lines.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let hidden = popup.change.old_rows.saturating_sub(popup.lines.len());
        Some(
            div()
                .id("old-lines")
                .test_support()
                .max_h(MAX_BODY_HEIGHT)
                .overflow_scroll()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(theme.border)
                .font_family(theme.mono_font_family.clone())
                .text_size(theme.mono_font_size)
                .children(popup.lines.iter().map(|line| {
                    // 空の行も、1 行の高さを取る。
                    let line = if line.is_empty() {
                        " ".into()
                    } else {
                        line.clone()
                    };
                    div().whitespace_nowrap().child(line)
                }))
                .when(hidden > 0, |this| {
                    let lines = plural(hidden, "line", "lines");
                    this.child(div().text_color(theme.muted_foreground).child(tr_format!(
                        "ほか {hidden} 行",
                        "{hidden} more {lines}",
                        "외 {hidden}줄"
                    )))
                }),
        )
    }
}

/// `rows` の行に重ねない、小窓の上端。`area` に収まらなければ重ねる。行が見えていなければ `None`。
fn place(
    editor: &EditorState,
    rows: &Range<usize>,
    area: Bounds<Pixels>,
    height: Pixels,
) -> Option<Pixels> {
    let map = editor.display_map();
    // 折りたたまれた行は、まとめて描かれている行で代える。
    let bounds = |row: usize| {
        let shown = (0..=row).rev().find(|row| !map.is_buffer_line_hidden(*row));
        editor.row_bounds(shown?)
    };
    let (top, bottom) = if rows.is_empty() {
        let edge = bounds(rows.start)
            .map(|row| row.top())
            .or_else(|| Some(bounds(rows.start.checked_sub(1)?)?.bottom()))?;
        (edge, edge)
    } else {
        let (first, last) = (bounds(rows.start), bounds(rows.end - 1));
        let shown = editor.visible_row_range()?;
        if first.is_none() && last.is_none() && (shown.end <= rows.start || rows.end <= shown.start)
        {
            return None;
        }
        (
            first.map_or(area.top(), |row| row.top()),
            last.map_or(area.bottom(), |row| row.bottom()),
        )
    };
    if bottom < area.top() || area.bottom() < top {
        return None;
    }
    Some(if bottom + height <= area.bottom() {
        bottom
    } else if area.top() + height <= top {
        top - height
    } else {
        (area.bottom() - height).max(area.top())
    })
}

#[cfg(test)]
mod tests {
    use super::{MAX_CHARS, shortened};

    #[test]
    fn long_lines_are_cut_and_tabs_reach_the_next_stop() {
        assert_eq!(shortened("a\tb\t\tc", 4), "a   b       c");
        assert_eq!(shortened("\t", 0), " ");
        let long = shortened(&"あ".repeat(MAX_CHARS + 1), 4);
        assert_eq!(long.chars().count(), MAX_CHARS + 1);
        assert!(long.ends_with('…'));
    }
}

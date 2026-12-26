//! 依存の行の右に重ねて描く版。
//!
//! 部品の行内のヒントは色を選べないので、エディタの上に自分で描く。本文の並びは変えない。

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::EditorState;
use gpui_kit::{
    App, Bounds, ContentMask, Entity, Hsla, IntoElement, Styled as _, TextAlign, TextRun, Window,
    canvas, fill, font, point, px, size,
};

use super::status::Tone;
use crate::appearance::contrast::{TEXT, blend, readable};

/// 1 行に重ねる版。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    /// 行の終わりのバイトの位置。
    pub line_end: usize,
    pub parts: Vec<(String, Tone)>,
}

pub fn overlay(state: &Entity<EditorState>, hints: Rc<[Hint]>) -> impl IntoElement + use<> {
    let state = state.clone();
    canvas(
        |_, _, _| (),
        move |_, (), window, cx| {
            let editor = state.read(cx);
            // 横にスクロールしても、行番号には重ねない。
            let input = editor.input_bounds();
            let left = input.left() + editor.line_number_width();
            let mask = ContentMask {
                bounds: Bounds::from_corners(point(left, input.top()), input.bottom_right()),
            };
            // 見えている行のものだけ、場所が分かる。
            let shown: Vec<_> = hints
                .iter()
                .filter_map(|hint| {
                    let end = editor.range_to_bounds(&(hint.line_end..hint.line_end))?;
                    Some((hint, end))
                })
                .collect();
            window.with_content_mask(Some(mask), |window| {
                for (hint, end) in shown {
                    paint(hint, end, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// 行の終わり `end` の右に描く。
fn paint(hint: &Hint, end: Bounds<gpui_kit::Pixels>, window: &mut Window, cx: &mut App) {
    let theme = cx.theme();
    let background = blend(theme.background, theme.muted);
    let color = |tone: Tone| -> Hsla {
        let color = match tone {
            Tone::Muted => theme.muted_foreground,
            Tone::Newer => theme.info,
            Tone::Vulnerable => theme.warning,
        };
        readable(color, &[background], TEXT)
    };
    let text: String = hint.parts.iter().map(|(text, _)| text.as_str()).collect();
    let runs: Vec<_> = hint
        .parts
        .iter()
        .map(|(text, tone)| TextRun {
            len: text.len(),
            font: font(theme.mono_font_family.clone()),
            color: color(*tone),
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect();
    let font_size = theme.mono_font_size * 0.9;
    let radius = theme.radius;
    let line = window
        .text_system()
        .shape_line(text.into(), font_size, &runs, None);
    let height = end.size.height;
    let padding = px(5.);
    let left = end.right() + font_size;
    let pill = Bounds::new(
        point(left, end.top() + px(1.)),
        size(line.width + padding * 2., height - px(2.)),
    );
    window.paint_quad(fill(pill, background).corner_radii(radius));
    line.paint(
        point(left + padding, end.top()),
        height,
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .ok();
}

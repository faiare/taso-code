//! 透過のある画像の、不透明なところが背景に溶けて見えにくいかを決める。
//!
//! 基準は、WCAG の非テキストのコントラスト（3:1）。これに満たない画素が多ければ、市松模様を敷く。

use gpui_kit::{Hsla, Rgba, rgb};

/// 見分けられるとみなす、最低のコントラスト（WCAG 2.2 の 1.4.11）。
const MIN_CONTRAST: f32 = 3.;

/// 見えにくい画素がこの割合あれば、見えにくい画像とする。
const TOO_MANY: f32 = 0.3;

/// 縦と横のそれぞれで、調べる画素の数の上限。
const SAMPLES: usize = 256;

/// 市松模様の 2 色の組。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Checkerboard {
    Light,
    Dark,
}

impl Checkerboard {
    pub fn colors(self) -> [Hsla; 2] {
        self.squares().map(Hsla::from)
    }

    fn squares(self) -> [Rgba; 2] {
        match self {
            Self::Light => [rgb(0xff_ff_ff), rgb(0xcc_cc_cc)],
            Self::Dark => [rgb(0x1e_1e_1e), rgb(0x3c_3c_3c)],
        }
    }
}

/// 透過のある画像の判定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Judgement {
    /// 敷くなら、画像が見えやすいほう。
    pub board: Checkerboard,
    /// 敷かないと見えにくいか。
    pub is_needed: bool,
}

/// 幅 `width` の画像 `pixels`（BGRA。色にアルファを掛けていない）を、`background` の上に描いたときの
/// 見えやすさを決める。透過がなければ `None`。
pub fn judge(pixels: &[u8], width: usize, background: Rgba) -> Option<Judgement> {
    let height = pixels.len() / 4 / width.max(1);
    let (step_x, step_y) = (width.div_ceil(SAMPLES), height.div_ceil(SAMPLES));
    if step_x == 0 || step_y == 0 {
        return None;
    }
    let samples: Vec<[u8; 4]> = pixels
        .chunks_exact(width * 4)
        .step_by(step_y)
        .flat_map(|row| row.as_chunks::<4>().0.iter().step_by(step_x).copied())
        .collect();
    if samples.iter().all(|[.., alpha]| *alpha == u8::MAX) {
        return None;
    }
    // 影やにじみは、もともと薄い。はっきり描かれたところがあれば、そこだけで決める。
    let with_alpha = |min: u8| -> Vec<[u8; 4]> {
        let visible = samples.iter().filter(|[.., alpha]| *alpha >= min);
        visible.copied().collect()
    };
    let mut visible = with_alpha(128);
    if visible.is_empty() {
        visible = with_alpha(26);
    }

    let faint_on_board = |board: Checkerboard| {
        let [first, second] = board.squares();
        faint_ratio(&visible, |pixel| {
            is_faint(pixel, first) || is_faint(pixel, second)
        })
    };
    let (light, dark) = (
        faint_on_board(Checkerboard::Light),
        faint_on_board(Checkerboard::Dark),
    );
    let (board, on_board) = if light <= dark {
        (Checkerboard::Light, light)
    } else {
        (Checkerboard::Dark, dark)
    };
    let faint = faint_ratio(&visible, |pixel| is_faint(pixel, background));
    Some(Judgement {
        board,
        // 敷いても見えやすくならないなら、敷かない。
        is_needed: faint >= TOO_MANY && on_board < faint,
    })
}

#[allow(clippy::cast_precision_loss)] // 多くても SAMPLES の 2 乗。
fn faint_ratio(pixels: &[[u8; 4]], is_faint: impl Fn([u8; 4]) -> bool) -> f32 {
    let faint = pixels.iter().filter(|pixel| is_faint(**pixel)).count();
    faint as f32 / pixels.len().max(1) as f32
}

fn is_faint([b, g, r, a]: [u8; 4], background: Rgba) -> bool {
    let alpha = f32::from(a) / 255.;
    let over = |color: u8, behind: f32| f32::from(color) / 255. * alpha + behind * (1. - alpha);
    let drawn = [
        over(r, background.r),
        over(g, background.g),
        over(b, background.b),
    ];
    let (a, b) = (
        luminance(drawn),
        luminance([background.r, background.g, background.b]),
    );
    (a.max(b) + 0.05) / (a.min(b) + 0.05) < MIN_CONTRAST
}

/// WCAG の相対輝度。
fn luminance(rgb: [f32; 3]) -> f32 {
    let [r, g, b] = rgb.map(|channel| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Rgba, rgb};

    use super::{Checkerboard, Judgement, SAMPLES, judge};

    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    fn dark() -> Rgba {
        rgb(0x1e_1e_1e)
    }

    /// 透明な画素 1 つと `pixels` を、横に並べた画像。
    fn judge_row(pixels: &[[u8; 4]], background: Rgba) -> Option<Judgement> {
        let row = [&[CLEAR], pixels].concat();
        judge(row.as_flattened(), row.len(), background)
    }

    #[test]
    fn an_opaque_image_is_left_alone() {
        assert_eq!(judge(BLACK.as_slice(), 1, dark()), None);
        assert_eq!(judge(&[], 0, dark()), None);
    }

    #[test]
    fn a_board_is_needed_only_where_the_image_is_hard_to_see() {
        let needed = |pixels, background| judge_row(pixels, background).unwrap().is_needed;
        assert!(needed(&[BLACK], dark()));
        assert!(!needed(&[BLACK], rgb(0xff_ff_ff)));
        assert!(needed(&[WHITE], rgb(0xff_ff_ff)));
        assert!(!needed(&[WHITE], dark()));
    }

    #[test]
    fn the_board_differs_from_the_image() {
        let board = |pixel| judge_row(&[pixel], dark()).unwrap().board;
        assert_eq!(board(BLACK), Checkerboard::Light);
        assert_eq!(board(WHITE), Checkerboard::Dark);
    }

    #[test]
    fn a_few_faint_pixels_are_tolerated() {
        // 暗い背景でも、明るい市松模様でも見える灰色。
        let gray = [0x6c, 0x6c, 0x6c, 255];
        let row = |faint: usize| [vec![BLACK; faint], vec![gray; 10 - faint]].concat();
        assert!(!judge_row(&row(2), dark()).unwrap().is_needed);
        assert!(judge_row(&row(4), dark()).unwrap().is_needed);
    }

    #[test]
    fn a_faint_shadow_does_not_decide_for_a_clear_image() {
        let shadow = [0, 0, 0, 60];
        let row = [vec![shadow; 9], vec![WHITE]].concat();
        assert!(!judge_row(&row, dark()).unwrap().is_needed);
        // 薄いところしかなければ、それで決める。
        assert!(judge_row(&[[0, 0, 0, 120]], dark()).unwrap().is_needed);
        assert!(!judge_row(&[], dark()).unwrap().is_needed);
    }

    #[test]
    fn no_board_is_laid_if_it_would_not_help() {
        // 白と黒が半分ずつでは、どちらを敷いても半分が溶ける。
        assert!(!judge_row(&[BLACK, WHITE], dark()).unwrap().is_needed);
    }

    #[test]
    fn a_large_image_is_sampled_in_both_directions() {
        // 上の半分は透明で、下の半分は黒。
        let side = SAMPLES * 3 + 1;
        let half = side * side / 2;
        let pixels = [vec![CLEAR; half], vec![BLACK; side * side - half]].concat();
        let judged = judge(pixels.as_flattened(), side, dark()).unwrap();
        assert!(judged.is_needed);
    }
}

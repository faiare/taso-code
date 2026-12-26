//! 色の見分けやすさ（WCAG のコントラスト比）と、読めるようになるまで明暗を動かす計算。

use gpui_kit::{Hsla, Rgba};

/// 文字と背景の比（WCAG AA）。
pub const TEXT: f32 = 4.5;
/// 選択や強調の境目と、背景との比。
pub const EDGE: f32 = 3.;

/// 明暗を動かす刻みの数。
const STEPS: u8 = 32;
/// 8 ビットの色に丸めても、求めた比を下回らないための余り。
const MARGIN: f32 = 0.05;

/// 透けない `under` の上に `over` を重ねた色。
pub fn blend(under: Hsla, over: Hsla) -> Hsla {
    let over = Rgba::from(over);
    mix(under, Rgba { a: 1., ..over }.into(), over.a)
}

/// `from` を `to` に `amount`（0〜1）だけ近づけた、透けない色。
pub fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let (from, to) = (Rgba::from(from), Rgba::from(to));
    let channel = |from: f32, to: f32| from + (to - from) * amount;
    Rgba {
        r: channel(from.r, to.r),
        g: channel(from.g, to.g),
        b: channel(from.b, to.b),
        a: 1.,
    }
    .into()
}

/// WCAG の相対輝度。透け具合は見ない。
fn luminance(color: Rgba) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.040_45 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// 透けない 2 つの色の比。
pub fn contrast(a: impl Into<Rgba>, b: impl Into<Rgba>) -> f32 {
    let (a, b) = (luminance(a.into()), luminance(b.into()));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `background` の上で最も読みやすい、黒か白。
pub fn black_or_white(background: Hsla) -> Hsla {
    let (black, white) = (gpui_kit::black(), gpui_kit::white());
    if contrast(black, background) >= contrast(white, background) {
        black
    } else {
        white
    }
}

/// `color` を、どの `backgrounds` の上でも比が `ratio` 以上になるまで、黒か白に近づける。足りていれば
/// そのまま返す。先頭を、向きを決める地の色とする。
pub fn readable(color: Hsla, backgrounds: &[Hsla], ratio: f32) -> Hsla {
    let is_enough = |color: Hsla, ratio: f32| {
        backgrounds
            .iter()
            .all(|background| contrast(color, *background) >= ratio)
    };
    let Some(base) = backgrounds.first() else {
        return color;
    };
    if is_enough(color, ratio) {
        return color;
    }
    let end = black_or_white(*base);
    (1..STEPS)
        .map(|step| mix(color, end, f32::from(step) / f32::from(STEPS)))
        .find(|color| is_enough(*color, ratio + MARGIN))
        .unwrap_or(end)
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Hsla, black, rgb, white};

    use super::{TEXT, blend, contrast, readable};

    #[test]
    fn the_ratio_follows_wcag() {
        assert!((contrast(black(), white()) - 21.).abs() < 0.01);
        assert!((contrast(rgb(0x0076_7676), white()) - 4.54).abs() < 0.01);
    }

    #[test]
    fn only_colors_that_are_hard_to_read_are_moved() {
        let blue: Hsla = rgb(0x0000_00ff).into();
        assert_eq!(readable(blue, &[white()], TEXT), blue);
        let on_black = readable(blue, &[black()], TEXT);
        assert!(contrast(on_black, black()) >= TEXT);
        // 白にするのでなく、色味を残す。
        assert!(on_black.s > 0.5, "{on_black:?}");
        let pale: Hsla = rgb(0x00ff_ff00).into();
        assert!(contrast(readable(pale, &[white()], TEXT), white()) >= TEXT);
    }

    #[test]
    fn translucent_colors_are_mixed_with_what_is_under_them() {
        let half = blend(black(), white().opacity(0.5));
        assert!((half.l - 0.5).abs() < 0.01);
        assert!((half.a - 1.).abs() < f32::EPSILON);
    }
}

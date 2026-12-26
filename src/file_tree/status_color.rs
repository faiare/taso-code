//! Git の状態を表す文字の色。
//!
//! テーマの `success` などは塗りに使う色で、文字にすると明るい背景で読みにくい。
//! そこで、ライト・ダークのそれぞれで、行の背景（通常・ホバー・選択・フォーカスのない選択）とのコントラスト比が
//! WCAG AA（4.5:1）を満たす色を決めておく。色だけに頼らないよう、行には記号も出す。

use gpui_kit::{Hsla, rgb};

use crate::git::Stage;

pub fn status_color(stage: Stage, dark: bool) -> Hsla {
    let (on_light, on_dark) = match stage {
        // 緑
        Stage::Staged => (0x0011_6329, 0x0056_d364),
        // 紫
        Stage::Partial => (0x0066_39ba, 0x00d2_a8ff),
        // 青
        Stage::Unstaged => (0x0005_50ae, 0x0079_c0ff),
        // 橙
        Stage::Untracked => (0x0095_3800, 0x00ff_a657),
        // 赤
        Stage::Conflicted => (0x00b3_1235, 0x00ff_8f9c),
        // 灰
        Stage::Ignored => (0x0066_6666, 0x008b_949e),
    };
    rgb(if dark { on_dark } else { on_light }).into()
}

/// 検索などの対象から外したディレクトリと、その中身の色（茶）。
pub fn excluded_color(dark: bool) -> Hsla {
    rgb(if dark { 0x00c8_b88a } else { 0x006b_5520 }).into()
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode};
    use gpui_kit::{Hsla, Rgba, TestAppContext};

    use super::{excluded_color, status_color};
    use crate::git::Stage;
    use crate::selected_row::unfocused_background;

    const STAGES: [Stage; 6] = [
        Stage::Staged,
        Stage::Partial,
        Stage::Unstaged,
        Stage::Untracked,
        Stage::Conflicted,
        Stage::Ignored,
    ];

    /// `under` の上に `over` を重ねた色。
    fn blend(under: Rgba, over: Hsla) -> Rgba {
        let over = Rgba::from(over);
        let mix = |under: f32, over_channel: f32| under + (over_channel - under) * over.a;
        Rgba {
            r: mix(under.r, over.r),
            g: mix(under.g, over.g),
            b: mix(under.b, over.b),
            a: 1.,
        }
    }

    /// WCAG の相対輝度。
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

    fn contrast(a: Rgba, b: Rgba) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[gpui_kit::test]
    fn every_status_color_reaches_wcag_aa_on_every_row_background(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut failures = Vec::new();
        for (mode, dark) in [(ThemeMode::Light, false), (ThemeMode::Dark, true)] {
            cx.update(|cx| {
                Theme::change(mode, None, cx);
                let theme = cx.theme();
                assert_eq!(theme.is_dark(), dark);
                let base = blend(Rgba::default(), theme.background);
                assert!((theme.background.a - 1.).abs() < f32::EPSILON);
                for (row, background) in [
                    ("normal", base),
                    ("hover", blend(base, theme.list_hover)),
                    ("selected", blend(base, theme.list_active)),
                    ("unfocused", blend(base, unfocused_background(cx))),
                ] {
                    let colors = STAGES
                        .map(|stage| (format!("{stage:?}"), status_color(stage, dark)))
                        .into_iter()
                        .chain([("Excluded".to_owned(), excluded_color(dark))]);
                    for (name, color) in colors {
                        let ratio = contrast(blend(background, color), background);
                        if ratio < 4.5 {
                            failures.push(format!("{mode:?} {row} {name}: {ratio:.2}"));
                        }
                    }
                }
            });
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn statuses_are_told_apart_by_color_and_by_mark() {
        for dark in [false, true] {
            for (ix, a) in STAGES.iter().enumerate() {
                assert_ne!(
                    status_color(*a, dark),
                    excluded_color(dark),
                    "{a:?} dark={dark}"
                );
                for b in &STAGES[ix + 1..] {
                    assert_ne!(
                        status_color(*a, dark),
                        status_color(*b, dark),
                        "{a:?} {b:?} dark={dark}"
                    );
                    assert_ne!(a.mark(), b.mark(), "{a:?} {b:?}");
                }
            }
        }
    }
}

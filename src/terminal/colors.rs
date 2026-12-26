//! ターミナルの 16 色。プログラムが選ぶ色なので、テーマの背景の上で読めるものを決めておく。

use gpui_kit::Hsla;
use gpui_kit::component::ThemeColor;

use crate::appearance::contrast::{TEXT, mix, readable};

/// 黒・赤・緑・黄・青・紫・水色・白と、それぞれの明るいもの。
///
/// ダークの黒は、背景に使われることが多いので、文字としては読めないまま残す。ライトの白は、背景と
/// 同じ色では文字が消えるので、灰色にする。
pub fn ansi_colors(theme: &ThemeColor, dark: bool) -> [Hsla; 16] {
    let background = theme.background;
    let text = |color| readable(color, &[background], TEXT);
    let gray = text(theme.muted_foreground);
    let (black, white, bright_white) = if dark {
        (
            mix(background, theme.foreground, 0.2),
            text(mix(theme.foreground, background, 0.15)),
            text(theme.foreground),
        )
    } else {
        (text(theme.foreground), gray, gray)
    };
    [
        black,
        text(theme.red),
        text(theme.green),
        text(theme.yellow),
        text(theme.blue),
        text(theme.magenta),
        text(theme.cyan),
        white,
        gray,
        text(theme.red_light),
        text(theme.green_light),
        text(theme.yellow_light),
        text(theme.blue_light),
        text(theme.magenta_light),
        text(theme.cyan_light),
        bright_white,
    ]
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::ansi_colors;
    use crate::appearance::contrast::{TEXT, contrast};
    use crate::appearance::each_scheme;

    #[gpui_kit::test]
    fn the_terminal_can_be_read_in_every_scheme(cx: &mut TestAppContext) {
        let mut failures = Vec::new();
        each_scheme(cx, |scheme, theme| {
            let dark = theme.is_dark();
            for (ix, color) in ansi_colors(theme, dark).into_iter().enumerate() {
                let ratio = contrast(color, theme.background);
                // ダークの黒は、背景に使う色として残す。
                if ratio < TEXT && !(dark && ix == 0) {
                    failures.push(format!("{scheme} {ix}: {ratio:.2}"));
                }
            }
        });
        assert!(failures.is_empty(), "{failures:#?}");
    }
}

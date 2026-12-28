//! GitHub のラベル。

use gpui_kit::{IntoElement, ParentElement as _, SharedString, Styled as _, div, px, rgb};
use serde::Deserialize;

use super::visible::visible;

/// 読めない色のラベルに使う灰色。
const UNKNOWN: u32 = 0x0088_8888;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Label {
    pub name: SharedString,
    /// `#` の付かない 6 桁の 16 進数。
    pub color: SharedString,
}

impl Label {
    fn background(&self) -> u32 {
        Some(self.color.as_ref())
            .filter(|color| color.len() == 6)
            .and_then(|color| u32::from_str_radix(color, 16).ok())
            .unwrap_or(UNKNOWN)
    }

    /// ラベルの色で塗り、読める方の色で名前を書いた札。
    pub fn chip(&self) -> impl IntoElement {
        let background = self.background();
        div()
            .flex_none()
            .max_w_full()
            .px_1p5()
            .rounded(px(8.))
            .text_xs()
            .truncate()
            .bg(rgb(background))
            .text_color(rgb(if is_light(background) {
                0x0000_0000
            } else {
                0x00ff_ffff
            }))
            .child(visible(self.name.clone()))
    }
}

/// 黒い文字の方が読みやすい明るさか。
fn is_light(color: u32) -> bool {
    let [_, red, green, blue] = color.to_be_bytes().map(u32::from);
    red * 299 + green * 587 + blue * 114 > 140_000
}

#[cfg(test)]
mod tests {
    use super::{Label, UNKNOWN, is_light};

    #[test]
    fn a_broken_color_falls_back_and_the_text_follows_the_brightness() {
        let color = |color: &'static str| {
            Label {
                name: "bug".into(),
                color: color.into(),
            }
            .background()
        };
        assert_eq!(color("a2eeef"), 0x00a2_eeef);
        assert_eq!(color(""), UNKNOWN);
        assert_eq!(color("あ"), UNKNOWN);
        assert_eq!(color("zzzzzz"), UNKNOWN);
        assert!(is_light(0x00a2_eeef));
        assert!(!is_light(0x00b6_0205));
    }
}

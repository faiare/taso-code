//! Git の状態を表す文字の色。
//!
//! テーマの `success` などは塗りに使う色で、文字にすると明るい背景で読みにくい。
//! そこで、ライト・ダークのそれぞれで色を決め、行の背景（通常・ホバー・選択・フォーカスのない
//! 選択）とのコントラスト比が WCAG AA（4.5:1）に足りない配色では、明暗を動かして使う。色だけに
//! 頼らないよう、行には記号も出す。

use gpui_kit::component::Theme;
use gpui_kit::{Hsla, rgb};

use crate::appearance::contrast::{TEXT, blend, readable};
use crate::git::Stage;
use crate::selected_row::unfocused_background;

pub fn status_color(stage: Stage, theme: &Theme) -> Hsla {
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
    on_rows(on_light, on_dark, theme)
}

/// 検索などの対象から外したディレクトリと、その中身の色（茶）。
pub fn excluded_color(theme: &Theme) -> Hsla {
    on_rows(0x006b_5520, 0x00c8_b88a, theme)
}

/// 行の背景の上で読める色にする。
fn on_rows(on_light: u32, on_dark: u32, theme: &Theme) -> Hsla {
    let color = rgb(if theme.is_dark() { on_dark } else { on_light });
    readable(color.into(), &row_backgrounds(theme), TEXT)
}

/// 通常・ホバー・選択・フォーカスのない選択の行の背景。
fn row_backgrounds(theme: &Theme) -> [Hsla; 4] {
    let base = theme.background;
    [
        base,
        blend(base, theme.list_hover),
        blend(base, theme.list_active),
        blend(base, unfocused_background(theme)),
    ]
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::{excluded_color, row_backgrounds, status_color};
    use crate::appearance::contrast::{TEXT, contrast};
    use crate::appearance::each_scheme;
    use crate::git::Stage;

    const STAGES: [Stage; 6] = [
        Stage::Staged,
        Stage::Partial,
        Stage::Unstaged,
        Stage::Untracked,
        Stage::Conflicted,
        Stage::Ignored,
    ];

    #[gpui_kit::test]
    fn statuses_can_be_read_and_told_apart_in_every_scheme(cx: &mut TestAppContext) {
        let mut failures = Vec::new();
        each_scheme(cx, |scheme, theme| {
            let mut colors: Vec<_> = STAGES
                .map(|stage| (format!("{stage:?}"), status_color(stage, theme)))
                .into();
            colors.push(("Excluded".to_owned(), excluded_color(theme)));
            for (ix, (name, color)) in colors.iter().enumerate() {
                for background in row_backgrounds(theme) {
                    let ratio = contrast(*color, background);
                    if ratio < TEXT {
                        failures.push(format!("{scheme} {name}: {ratio:.2}"));
                    }
                }
                for (other, same) in &colors[ix + 1..] {
                    if color == same {
                        failures.push(format!("{scheme} {name} = {other}"));
                    }
                }
            }
        });
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn statuses_are_told_apart_by_mark() {
        for (ix, a) in STAGES.iter().enumerate() {
            for b in &STAGES[ix + 1..] {
                assert_ne!(a.mark(), b.mark(), "{a:?} {b:?}");
            }
        }
    }
}

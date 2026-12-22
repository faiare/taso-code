//! Git の状態を表す文字の色。
//!
//! テーマの `success` などは塗りに使う色で、文字にすると明るい背景で読みにくい。
//! そこで、ライト・ダークのそれぞれで、行の背景（通常・ホバー・選択）とのコントラスト比が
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

//! 名前で探して実行できる操作。

use gpui_kit::Action;

use crate::keymap::operations::operations;

/// 操作の名前と、そのアクション。エディタにフォーカスを置いて送る。
pub fn commands() -> Vec<(&'static str, Box<dyn Action>)> {
    operations()
        .into_iter()
        .filter(|operation| operation.is_command)
        .filter_map(|operation| {
            let target = operation.targets.into_iter().next()?;
            Some((operation.name, target.action))
        })
        .collect()
}

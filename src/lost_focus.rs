//! フォーカスがどこにもなくなったときに、エディタへ戻す。
//!
//! 部品のダイアログは、閉じる動きが終わると、開く前にフォーカスのあった所へ戻す。メニューから開くと
//! そこは閉じたメニューなので、フォーカスが画面のどこにもなくなり、キーがどのアクションにも届かなくなる。

use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::dialog::ANIMATION_DURATION;
use gpui_kit::{Context, Entity, FocusHandle, Subscription, Task, Window};

use crate::editor_tabs::EditorTabs;

/// ダイアログの動きが終わってから確かめるまでの余裕。
const MARGIN: Duration = Duration::from_millis(50);

/// フォーカスがなくなったら、`editor` の前面のファイルに戻す。ファイルがなければ `fallback` に戻す。
///
/// 閉じるダイアログが自分で戻すのを妨げないよう、少し待ち、それでも画面のどこにもなければ戻す。
pub fn return_to_editor<V: 'static>(
    editor: &Entity<EditorTabs>,
    fallback: &FocusHandle,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Subscription {
    let editor = editor.downgrade();
    let fallback = fallback.clone();
    // 待つのは最後になくなった分だけにする。前の分が残っていると、次のダイアログが閉じる途中に戻す。
    let mut waiting: Option<Task<()>> = None;
    cx.on_focus_lost(window, move |_, window, cx| {
        let (editor, fallback) = (editor.clone(), fallback.clone());
        drop(waiting.replace(cx.spawn_in(window, async move |_, cx| {
            cx.background_executor()
                .timer(*ANIMATION_DURATION + MARGIN)
                .await;
            cx.update(|window, cx| {
                let is_somewhere = window
                    .focused(cx)
                    .is_some_and(|focused| focused.is_rendered(window));
                // 開いているダイアログの中のフォーカスは、部品が保つ。
                if is_somewhere || window.has_active_dialog(cx) {
                    return;
                }
                editor
                    .upgrade()
                    .and_then(|editor| editor.read(cx).active_focus(cx))
                    .unwrap_or(fallback)
                    .focus(window, cx);
            })
            .ok();
        })));
    })
}

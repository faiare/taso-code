//! エディタのあるウィンドウを、未保存の変更を失わずに閉じる。プロジェクトのウィンドウと、
//! 単体のファイルのウィンドウが使う。

use gpui_kit::{App, Entity, Window};

use crate::editor_tabs::EditorTabs;
use crate::localization::{plural, tr, tr_format};
use crate::unsaved_dialog;

/// ウィンドウの閉じるボタンで、`editor` に未保存の変更があれば、保存してから閉じる。
pub fn save_before_closing(editor: &Entity<EditorTabs>, window: &mut Window, cx: &mut App) {
    let editor = editor.downgrade();
    window.on_window_should_close(cx, move |window, cx| {
        editor
            .upgrade()
            .is_none_or(|editor| close_if_saved(&editor, window, cx))
    });
}

/// ウィンドウを閉じる。`editor` に未保存の変更があれば、保存してから閉じる。
pub fn close_window(editor: &Entity<EditorTabs>, window: &mut Window, cx: &mut App) {
    if close_if_saved(editor, window, cx) {
        window.remove_window();
    }
}

/// 未保存のファイルを片付けた後に、ウィンドウを閉じる。GitHub に送っていない書きかけがあれば、
/// 捨てるかを確かめる。
fn close_without_files(editor: &Entity<EditorTabs>, window: &mut Window, cx: &mut App) {
    if editor.read(cx).has_drafts(cx) {
        unsaved_dialog::confirm_discard(|window, _| window.remove_window(), window, cx);
    } else {
        window.remove_window();
    }
}

/// 未保存の変更がなければ `true`（そのまま閉じてよい）。あれば `false` を返し、保存してから
/// ウィンドウを閉じる。自動では保存できない変更が残れば、保存するかを確かめる。
fn close_if_saved(editor: &Entity<EditorTabs>, window: &mut Window, cx: &mut App) -> bool {
    if editor.read(cx).unsaved_count() == 0 {
        if editor.read(cx).has_drafts(cx) {
            close_without_files(editor, window, cx);
            return false;
        }
        return true;
    }
    let flush = editor.update(cx, |editor, cx| editor.flush(window, cx));
    let editor = editor.clone();
    window
        .spawn(cx, async move |cx| {
            flush.await;
            cx.update(|window, cx| match editor.read(cx).unsaved_count() {
                0 => close_without_files(&editor, window, cx),
                unsaved => confirm_close(&editor, unsaved, window, cx),
            })
            .ok();
        })
        .detach();
    false
}

/// 未保存の変更を保存するかを確かめ、選ばれたとおりに保存・破棄してからウィンドウを閉じる。
fn confirm_close(editor: &Entity<EditorTabs>, unsaved: usize, window: &mut Window, cx: &mut App) {
    let discarded = editor.clone();
    let editor = editor.downgrade();
    let files = plural(unsaved, "file has", "files have");
    unsaved_dialog::confirm(
        tr_format!(
            "{unsaved} 件のファイルに未保存の変更があります",
            "{unsaved} {files} unsaved changes",
            "파일 {unsaved}개에 저장하지 않은 변경 사항이 있습니다"
        ),
        tr!(
            "保存しないで閉じると、変更は失われます。",
            "Your changes will be lost if you close without saving.",
            "저장하지 않고 닫으면 변경 사항이 사라집니다."
        ),
        move |window, cx| {
            let Ok(save) = editor.update(cx, |editor, cx| editor.save_all(window, cx)) else {
                return;
            };
            let editor = editor.clone();
            window
                .spawn(cx, async move |cx| {
                    if save.await {
                        cx.update(|window, cx| match editor.upgrade() {
                            Some(editor) => close_without_files(&editor, window, cx),
                            None => window.remove_window(),
                        })
                        .ok();
                    }
                })
                .detach();
        },
        move |window, cx| close_without_files(&discarded, window, cx),
        window,
        cx,
    );
}

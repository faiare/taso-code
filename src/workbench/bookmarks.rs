//! ブックマークとその一覧を、画面の骨組みにつなぐ。

use std::path::Path;

use gpui_kit::{AppContext as _, Context, Entity, Subscription, Window, actions};

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::bookmarks::Bookmarks;
use crate::bookmarks::panel::{BookmarkPanel, OpenBookmark};
use crate::editor_tabs::EditorTabs;

actions!(
    workbench,
    [
        /// ブックマークの一覧を開く。
        ShowBookmarks
    ]
);

/// ブックマークの一覧と、選んだ行へ移動するための購読。
pub(super) struct BookmarkList {
    pub panel: Entity<BookmarkPanel>,
    _open: Subscription,
}

impl Workbench {
    /// プロジェクトのブックマークを読み、一覧を作る。エディタの印も、ここから出す。
    pub(super) fn new_bookmark_list(
        root: &Path,
        editor: &Entity<EditorTabs>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> BookmarkList {
        let bookmarks = cx.new(|cx| Bookmarks::new(root.to_path_buf(), cx));
        editor.update(cx, |editor, cx| {
            editor.show_bookmarks(bookmarks.clone(), cx);
        });
        let panel = cx.new(|cx| BookmarkPanel::new(bookmarks, cx));
        let open = cx.subscribe_in(&panel, window, Self::open_bookmark);
        BookmarkList { panel, _open: open }
    }

    pub(super) fn show_bookmarks(
        &mut self,
        _: &ShowBookmarks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.layout.is_open(ToolWindow::Bookmarks) {
            self.toggle_tool(ToolWindow::Bookmarks, window, cx);
        }
    }

    fn open_bookmark(
        &mut self,
        _: &Entity<BookmarkPanel>,
        open: &OpenBookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (path, tenure, open) = (open.path.clone(), open.tenure, open.clone());
        self.editor.update(cx, |editor, cx| {
            let placement = Box::new(move |text: &_| open.position_in(text));
            editor.jump_to(path, placement, tenure, window, cx);
        });
    }
}

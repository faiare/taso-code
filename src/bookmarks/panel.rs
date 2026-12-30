//! ブックマークのツールウィンドウ。ファイルごとにまとめて並べ、選ぶとその行へ移動する。

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Position, Rope, RopeExt as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{IconName, Sizable as _};
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, UniformListScrollHandle, Window, div, uniform_list,
};

use super::{Bookmark, Bookmarks};
use crate::editor_tabs::Tenure;
use crate::grouped_rows::{self, file_row, line_row};
use crate::keymap;
use crate::localization::{tr, tr_format};

/// 選んだブックマークへ移動する。
#[derive(Clone)]
pub struct OpenBookmark {
    pub path: PathBuf,
    pub(super) bookmark: Bookmark,
    /// ダブルクリックで選んだら、タブを残す。
    pub tenure: Tenure,
}

impl OpenBookmark {
    /// `text` の中の、いまの位置。閉じている間に行がずれていても、同じ文の行の先頭を指す。
    pub fn position_in(&self, text: &Rope) -> Position {
        let row = self.bookmark.row_in(text);
        let row = row.min(text.lines_len().saturating_sub(1));
        let line = text.slice_line(row);
        let indent = line.chars().take_while(|ch| ch.is_whitespace()).count();
        Position::new(
            u32::try_from(row).unwrap_or(u32::MAX),
            u32::try_from(indent).unwrap_or(0),
        )
    }
}

impl EventEmitter<OpenBookmark> for BookmarkPanel {}

/// 一覧の 1 行。
enum Row {
    File(PathBuf, usize),
    Bookmark(PathBuf, Bookmark),
}

pub struct BookmarkPanel {
    bookmarks: Entity<Bookmarks>,
    scroll_handle: UniformListScrollHandle,
    _changes: Subscription,
}

impl BookmarkPanel {
    pub fn new(bookmarks: Entity<Bookmarks>, cx: &mut Context<Self>) -> Self {
        let changes = cx.observe(&bookmarks, |_, _, cx| cx.notify());
        Self {
            bookmarks,
            scroll_handle: UniformListScrollHandle::default(),
            _changes: changes,
        }
    }

    /// `range` の行。描く分だけを写す。
    fn rows(&self, range: Range<usize>, cx: &App) -> Vec<Row> {
        let files = self.bookmarks.read(cx).files();
        files
            .flat_map(|(path, items)| {
                let file = std::iter::once((path, items.len(), None));
                file.chain(items.iter().map(move |item| (path, 0, Some(item))))
            })
            .skip(range.start)
            .take(range.len())
            .map(|(path, count, item)| match item {
                Some(item) => Row::Bookmark(path.to_path_buf(), item.clone()),
                None => Row::File(path.to_path_buf(), count),
            })
            .collect()
    }

    fn render_rows(&self, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let root = self.bookmarks.read(cx).root();
        range
            .clone()
            .zip(self.rows(range, cx))
            .map(|(ix, row)| match row {
                Row::File(path, count) => file_row(row_id(ix), root, &path, count, cx),
                Row::Bookmark(path, bookmark) => self.render_bookmark(ix, &path, &bookmark, cx),
            })
            .collect()
    }

    fn render_bookmark(
        &self,
        ix: usize,
        path: &Path,
        bookmark: &Bookmark,
        cx: &Context<Self>,
    ) -> AnyElement {
        let remove = tr!("ブックマークを外す", "Remove bookmark", "북마크 제거");
        let removed = (self.bookmarks.clone(), path.to_path_buf(), bookmark.clone());
        let remove = Button::new(ElementId::Name(format!("remove-bookmark:{ix}").into()))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .accessibility_label(remove)
            .tooltip(remove)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let (bookmarks, path, bookmark) = &removed;
                bookmarks.update(cx, |bookmarks, cx| bookmarks.remove(path, bookmark, cx));
            })
            .into_any_element();
        let open = OpenBookmark {
            path: path.to_path_buf(),
            bookmark: bookmark.clone(),
            tenure: Tenure::Tentative,
        };
        let text = SharedString::from(bookmark.text.clone());
        line_row(
            row_id(ix),
            bookmark.line,
            &bookmark.text,
            text,
            Some(remove),
            cx,
        )
        .on_click(cx.listener(move |_, event, _, cx| {
            cx.emit(OpenBookmark {
                tenure: Tenure::of_click(event),
                ..open.clone()
            });
        }))
        .into_any_element()
    }
}

fn row_id(ix: usize) -> ElementId {
    ElementId::Name(format!("bookmark:{ix}").into())
}

fn hint(cx: &App) -> SharedString {
    match keymap::label("toggleBookmark", cx) {
        Some(key) => tr_format!(
            "エディタで {key} を押すと、カーソルの行をブックマークします",
            "Press {key} in the editor to bookmark the line at the caret",
            "편집기에서 {key} 키를 누르면 커서가 있는 줄이 북마크됩니다"
        )
        .into(),
        None => tr!(
            "エディタを右クリックして「ブックマークを切り替え」を選ぶと、カーソルの行をブックマークします",
            "Right-click in the editor and choose “Toggle bookmark” to bookmark the line at the \
             caret",
            "편집기를 마우스 오른쪽 버튼으로 클릭하고 ‘북마크 전환’을 선택하면 커서가 있는 줄이 \
             북마크됩니다"
        )
        .into(),
    }
}

impl Render for BookmarkPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.bookmarks.read(cx).files();
        let count: usize = files.map(|(_, items)| 1 + items.len()).sum();
        if count == 0 {
            return grouped_rows::message("bookmarks-message", hint(cx), cx);
        }
        div()
            .id("bookmarks-list")
            .role(Role::List)
            .aria_label(tr!("ブックマーク", "Bookmarks", "북마크"))
            .size_full()
            .child(
                uniform_list(
                    "bookmark-rows",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
                )
                .size_full()
                .track_scroll(&self.scroll_handle),
            )
            .vertical_scrollbar(&self.scroll_handle)
            .into_any_element()
    }
}

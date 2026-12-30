//! エディタの行の左の、ブックマークの印。

use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{
    EditorState, InputEditsEvent, LineDecoration, LineDecorationProvider,
};
use gpui_kit::{App, Context, Entity, Subscription, Window, actions};

use super::EditorTabs;
use super::gutter::{Layer, row_of};
use crate::assets;
use crate::bookmarks::Bookmarks;
use crate::line_anchor;

actions!(
    editor_tabs,
    [
        /// カーソルの行のブックマークを、付けるか外す。
        ToggleBookmark
    ]
);

/// ブックマークのあるファイル。部品が列の幅を決めるときは、`App` を読めないので、写しておく。
type MarkedFiles = Rc<RefCell<HashSet<PathBuf>>>;

/// 印を出す元。
pub(super) struct Source {
    bookmarks: Entity<Bookmarks>,
    marked: MarkedFiles,
    _changes: Subscription,
}

/// 1 つのファイルの印。描くたびに作る。
struct Marks {
    path: PathBuf,
    bookmarks: Entity<Bookmarks>,
    marked: MarkedFiles,
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let color = cx.theme().info;
        let bookmarks = self.bookmarks.read(cx).of(&self.path).iter();
        bookmarks
            .filter_map(|bookmark| row_of(bookmark.line))
            .filter(|row| rows.contains(row))
            .map(|row| {
                // ブレークポイントやテストのボタンに印を譲った行でも、背景で分かるようにする。
                LineDecoration::new(row)
                    .with_background(color.opacity(0.08))
                    .with_gutter_icon(assets::BOOKMARK, color)
            })
            .collect()
    }

    /// ブックマークのないファイルでは、列の幅を取らない。
    fn has_gutter_icons(&self) -> bool {
        self.marked.borrow().contains(&self.path)
    }
}

fn marked_files(bookmarks: &Entity<Bookmarks>, cx: &App) -> HashSet<PathBuf> {
    let files = bookmarks.read(cx).files();
    files.map(|(path, _)| path.to_path_buf()).collect()
}

impl EditorTabs {
    /// ブックマークの印を、`bookmarks` から出す。ファイルを開く前に呼ぶ。
    pub fn show_bookmarks(&mut self, bookmarks: Entity<Bookmarks>, cx: &mut Context<Self>) {
        let marked: MarkedFiles = Rc::new(RefCell::new(marked_files(&bookmarks, cx)));
        let changes = cx.observe(&bookmarks, {
            let marked = marked.clone();
            move |_, bookmarks, cx| {
                *marked.borrow_mut() = marked_files(&bookmarks, cx);
                cx.notify();
            }
        });
        self.bookmarks = Some(Source {
            bookmarks,
            marked,
            _changes: changes,
        });
    }

    /// 開いた（か、パスの変わった）`path` のファイルの印。閉じている間にずれた行は、ここで合わせる。
    pub(super) fn bookmark_layer(
        &self,
        path: &Path,
        state: &Entity<EditorState>,
        cx: &mut App,
    ) -> Option<Layer> {
        let Source {
            bookmarks, marked, ..
        } = self.bookmarks.as_ref()?;
        let text = state.read(cx).text().clone();
        bookmarks.update(cx, |bookmarks, cx| bookmarks.opened(path, &text, cx));
        Some(Rc::new(Marks {
            path: path.to_path_buf(),
            bookmarks: bookmarks.clone(),
            marked: marked.clone(),
        }))
    }

    /// 前面のエディタの、カーソルの行のブックマークを付けるか外す。
    pub(super) fn toggle_bookmark(
        &mut self,
        _: &ToggleBookmark,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.active_editor() else {
            return;
        };
        let (Some(path), Some(source)) = (self.path_of(state), &self.bookmarks) else {
            return;
        };
        let state = state.read(cx);
        let row = state.cursor_position().line;
        let text = line_anchor::text_at(state.text(), usize::try_from(row).unwrap_or(usize::MAX));
        let path = path.to_path_buf();
        source.bookmarks.clone().update(cx, |bookmarks, cx| {
            bookmarks.toggle(&path, row + 1, text, cx);
        });
    }

    /// `state` の編集に、ブックマークを付いていかせる。
    pub(super) fn move_bookmarks(
        &self,
        state: &Entity<EditorState>,
        event: &InputEditsEvent,
        cx: &mut Context<Self>,
    ) {
        if let (Some(path), Some(source)) = (self.path_of(state), &self.bookmarks) {
            let path = path.to_path_buf();
            source
                .bookmarks
                .update(cx, |bookmarks, cx| bookmarks.edited(&path, event, cx));
        }
    }

    /// `state` を、外で変わったディスクの中身に合わせ始めるか、合わせ終えた。
    pub(super) fn set_bookmarks_reloading(
        &self,
        state: &Entity<EditorState>,
        reloading: bool,
        cx: &mut Context<Self>,
    ) {
        if let (Some(path), Some(source)) = (self.path_of(state), &self.bookmarks) {
            let path = path.to_path_buf();
            source.bookmarks.update(cx, |bookmarks, _| {
                bookmarks.set_reloading(&path, reloading);
            });
        }
    }

    /// アプリの中での移動に、ブックマークを合わせる。
    pub(super) fn bookmarks_renamed(&self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        if let Some(source) = &self.bookmarks {
            source
                .bookmarks
                .update(cx, |bookmarks, cx| bookmarks.renamed(from, to, cx));
        }
    }

    /// アプリの中で消したファイルのものを忘れる。未保存の変更があって残したタブのものは、残す。
    pub(super) fn forget_bookmarks(&self, gone: &Path, cx: &mut Context<Self>) {
        if let Some(source) = &self.bookmarks {
            let is_gone = |path: &Path| {
                path.starts_with(gone)
                    && self.tabs.position(|tab| tab.path() == Some(path)).is_none()
            };
            source
                .bookmarks
                .update(cx, |bookmarks, cx| bookmarks.forget(is_gone, cx));
        }
    }
}

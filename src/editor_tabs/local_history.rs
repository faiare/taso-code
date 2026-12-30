//! ローカル履歴のタブを開き、保存と読み直しの直前の内容を残す。

use std::path::Path;

use gpui_kit::component::input::EditorState;
use gpui_kit::{AppContext as _, Context, Entity, Window};

use super::{EditorTabs, OpenTab, SaveMode};
use crate::document::{self, SaveOverError, fingerprint};
use crate::file_watcher::FileChanges;
use crate::local_history::view::{LocalHistoryView, Target};
use crate::local_history::{LocalHistory, Reason};

impl EditorTabs {
    /// 保存などの直前の内容を `history` に残す。
    pub fn keep_history(&mut self, history: LocalHistory) {
        self.local_history = Some(history);
    }

    pub fn local_history(&self) -> Option<&LocalHistory> {
        self.local_history.as_ref()
    }

    /// `target` の履歴のタブを開いて前面に出す。履歴を残していなければ何もしない。
    pub fn open_local_history(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = self.local_history.clone() else {
            return;
        };
        let open = self.tabs.position(
            |tab| matches!(tab, OpenTab::LocalHistory(view) if *view.read(cx).target() == target),
        );
        let at = open.unwrap_or_else(|| {
            let editor = cx.entity().downgrade();
            let view = cx.new(|cx| LocalHistoryView::new(target, history, editor, window, cx));
            self.tabs.insert(OpenTab::LocalHistory(view))
        });
        self.activate(at, window, cx);
    }

    /// 前面の、履歴のタブのファイル。
    pub fn active_local_history<'a>(&self, cx: &'a gpui_kit::App) -> Option<&'a Path> {
        match self.tabs.active_item()? {
            OpenTab::LocalHistory(view) => match view.read(cx).target() {
                Target::File(path) => Some(path),
                Target::Deleted => None,
            },
            _ => None,
        }
    }

    /// `path` を開いているエディタ。まだ読んでいなければ `None`。
    pub fn editor_of(&self, path: &Path) -> Option<Entity<EditorState>> {
        self.tabs
            .iter()
            .filter_map(OpenTab::file)
            .find(|file| *file.path == *path)
            .map(|file| file.state.clone())
    }

    pub(super) fn local_history_files_changed(
        &self,
        changes: &FileChanges,
        cx: &mut Context<Self>,
    ) {
        for view in self.local_history_views() {
            view.update(cx, |view, cx| view.files_changed(changes, cx));
        }
    }

    pub(super) fn local_history_renamed(&self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        for view in self.local_history_views() {
            view.update(cx, |view, cx| view.path_renamed(from, to, cx));
        }
    }

    fn local_history_views(&self) -> impl Iterator<Item = &Entity<LocalHistoryView>> {
        self.tabs.iter().filter_map(|tab| match tab {
            OpenTab::LocalHistory(view) => Some(view),
            _ => None,
        })
    }

    /// 開いているファイルが外で消えた。取り戻せるように、開いていた本文を残す。
    pub(super) fn keep_vanished(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let Some(history) = self.local_history.clone() else {
            return;
        };
        let text = state.read(cx).value().to_string();
        if let Some(file) = self.file_of(state) {
            history.keep_later(file.path.clone(), text, Reason::External, cx);
        }
    }
}

/// `path` に `text` を保存する。その直前の内容を `history` に残す。`on_disk` は、最後に見たディスクの
/// 中身の指紋。
pub(super) fn save(
    history: Option<&LocalHistory>,
    mode: SaveMode,
    path: &Path,
    text: &str,
    on_disk: u64,
) -> Result<(), SaveOverError> {
    match mode {
        SaveMode::Explicit => {
            if let Some(history) = history
                && let Ok(current) = document::load(path)
            {
                history.before_save(path, &current, fingerprint(&current) != on_disk);
            }
            document::save(path, text)
                .map_err(|error| SaveOverError::Failed(document::LoadError::Io(error)))
        }
        SaveMode::Auto => document::save_over(path, text, |current| {
            let is_expected = fingerprint(current) == on_disk;
            if is_expected && let Some(history) = history {
                history.before_save(path, current, false);
            }
            is_expected
        }),
    }
}

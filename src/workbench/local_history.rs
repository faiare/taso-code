//! ローカル履歴を、画面の骨組みにつなぐ。

use std::path::{Path, PathBuf};

use gpui_kit::{
    Context, Div, Entity, Focusable as _, InteractiveElement as _, Subscription, Window, actions,
};

use super::Workbench;
use crate::editor_tabs::EditorTabs;
use crate::exclusions::Exclusions;
use crate::file_tree::FileTree;
use crate::git_state::GitState;
use crate::local_history::LocalHistory;
use crate::local_history::view::Target;
use crate::localization::tr;
use crate::notifications::Notice;

actions!(
    workbench,
    [
        /// 対象のファイルの、残してある版を並べる。
        ShowLocalHistory,
        /// 削除したファイルを並べる。
        ShowDeletedFiles
    ]
);

/// プロジェクトのローカル履歴と、残すファイルを決めるための購読。
pub(super) struct Recording {
    history: LocalHistory,
    _exclusions: Subscription,
    git: Option<Subscription>,
}

impl Workbench {
    /// 内容が変わる直前に残すよう、エディタとファイルツリーにつなぐ。データを保存しないなら `None`。
    pub(super) fn record_history(
        root: &Path,
        editor: &Entity<EditorTabs>,
        file_tree: &Entity<FileTree>,
        exclusions: &Entity<Exclusions>,
        cx: &mut Context<Self>,
    ) -> Option<Recording> {
        let history = LocalHistory::new(root.to_path_buf(), cx)?;
        editor.update(cx, |editor, _| editor.keep_history(history.clone()));
        file_tree.update(cx, |tree, _| tree.keep_history(history.clone()));
        Some(Recording {
            _exclusions: history.follow_exclusions(exclusions, cx),
            history,
            git: None,
        })
    }

    /// Git の操作の直前にも残し、無視するファイルを除く。`None` なら Git を使わない。
    pub(super) fn record_git(&mut self, state: Option<&Entity<GitState>>, cx: &mut Context<Self>) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        let history = &recording.history;
        recording.git = state.map(|state| {
            state.update(cx, |state, _| state.keep_history(history.clone()));
            history.follow_git(state, cx)
        });
        if state.is_none() {
            history.forget_git();
        }
    }

    pub(super) fn on_history_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(Self::show_local_history))
            .on_action(cx.listener(|this, _: &ShowDeletedFiles, window, cx| {
                this.editor.update(cx, |editor, cx| {
                    editor.open_local_history(Target::Deleted, window, cx);
                });
            }))
    }

    fn show_local_history(
        &mut self,
        _: &ShowLocalHistory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.history_target(window, cx) else {
            let reason = tr!(
                "ローカル履歴を見るファイルを、エディタで開くか、ツリーで 1 つ選んでください。",
                "To see local history, open a file in the editor or select one file in the tree.",
                "로컬 기록을 보려면 편집기에서 파일을 열거나 트리에서 파일을 하나 선택하세요."
            );
            self.show_notice(Notice::info(reason), window, cx);
            return;
        };
        self.editor.update(cx, |editor, cx| {
            editor.open_local_history(Target::File(path), window, cx);
        });
    }

    /// フォーカスのあるツリーで選んでいるファイルか、前面のタブのファイル。
    fn history_target(&self, window: &Window, cx: &gpui_kit::App) -> Option<PathBuf> {
        if self.file_tree.focus_handle(cx).contains_focused(window, cx) {
            return self.file_tree.read(cx).selected_file();
        }
        let editor = self.editor.read(cx);
        let path = editor
            .active_path()
            .or_else(|| editor.active_local_history(cx))?;
        path.starts_with(&self.root).then(|| path.to_path_buf())
    }
}

//! プロジェクトを開かずに、ファイルだけを編集するウィンドウ。
//!
//! 中身はプロジェクトのウィンドウと同じエディタのタブ（[`EditorTabs`]）とステータスバーで、
//! ファイルツリー・Git・ターミナル・言語サーバーは持たない。プログラムを実行しないので、
//! 信頼するかも尋ねない。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div,
};

use crate::app_data::home_dir;
use crate::editor_tabs::{
    self, CloseTab, EditorTabs, EditorTabsEvent, GoBack, GoForward, GoToImplementation, GoToLine,
    GoToTypeDefinition, NextTab, PreviousTab, ShowStructure, SymbolServers,
};
use crate::file_ops::display_name;
use crate::file_watcher::{FileChanges, FileWatcher};
use crate::lost_focus;
use crate::lsp::Goto;
use crate::notifications::Notice;
use crate::status_bar::StatusBar;
use crate::welcome::display_path;
use crate::window_closing;
use crate::windows::{self, APP_NAME, CloseWindow};

/// 単体のファイルのウィンドウのキーの文脈。
pub const CONTEXT: &str = "FileWindow";

pub struct FileWindow {
    focus_handle: FocusHandle,
    editor: Entity<EditorTabs>,
    status_bar: Entity<StatusBar>,
    /// 開いているファイルの見張り。ディレクトリを見張ると、ホームディレクトリなどでは関係のない
    /// 変更で起こされ続けるので、ファイルを 1 つずつ見張る。
    watchers: HashMap<PathBuf, (Entity<FileWatcher>, Subscription)>,
    title: String,
    _subscriptions: [Subscription; 4],
}

impl FileWindow {
    /// `path` のファイルを開く。
    pub fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // ウィンドウのアクション（閉じるなど）は、フォーカスがこのビューの中にあるときに届く。
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let editor = cx.new(EditorTabs::new);
        let tabs_changed = cx.observe_in(&editor, window, |this, _, window, cx| {
            this.follow_tabs(window, cx);
        });
        let notices = cx.subscribe_in(&editor, window, |_, _, notice: &Notice, window, cx| {
            notice.show_toast(window, cx);
        });
        // ファイルツリーがないので、中のものも OS のファイルマネージャーで見せる。
        let shown_paths = cx.subscribe(&editor, |_, _, event: &EditorTabsEvent, cx| {
            if let EditorTabsEvent::ShowPath(location) = event {
                cx.reveal_path(location.path());
            }
        });
        window_closing::save_before_closing(&editor, window, cx);
        let status_bar = cx.new(|cx| StatusBar::new(&editor, cx));
        editor.update(cx, |editor, cx| editor.open(path, window, cx));
        let lost_focus = lost_focus::return_to_editor(&editor, &focus_handle, window, cx);
        windows::uncover_dialogs(&focus_handle, window, cx);
        Self {
            focus_handle,
            editor,
            status_bar,
            watchers: HashMap::new(),
            title: APP_NAME.to_owned(),
            _subscriptions: [tabs_changed, notices, shown_paths, lost_focus],
        }
    }

    pub fn editor(&self) -> &Entity<EditorTabs> {
        &self.editor
    }

    /// タブに合わせて、見張るファイルとウィンドウの題を替える。
    fn follow_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let title = title(editor.active_path(), home_dir().as_deref());
        let open: HashSet<PathBuf> = editor.paths().map(Path::to_path_buf).collect();
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
        }
        self.watchers.retain(|path, _| open.contains(path));
        for path in open {
            self.watchers.entry(path).or_insert_with_key(|path| {
                let watcher = cx.new(|cx| FileWatcher::new(path.clone(), cx));
                let changes = cx.subscribe_in(&watcher, window, Self::files_changed);
                (watcher, changes)
            });
        }
    }

    fn files_changed(
        &mut self,
        _: &Entity<FileWatcher>,
        changes: &FileChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor
            .update(cx, |editor, cx| editor.files_changed(changes, window, cx));
    }

    /// ⌘W。前面のタブを閉じ、タブがなければウィンドウを閉じる。
    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let closed = self.editor.update(cx, |editor, cx| {
            editor.close_structure(window, cx) || editor.close_active(window, cx)
        });
        if !closed {
            window_closing::close_window(&self.editor, window, cx);
        }
    }
}

/// ウィンドウの題。同じ名前のファイルを見分けられるよう、ディレクトリを添える。
fn title(path: Option<&Path>, home: Option<&Path>) -> String {
    match path.and_then(|path| Some((path, path.parent()?))) {
        Some((path, parent)) => format!("{} — {}", display_name(path), display_path(parent, home)),
        None => APP_NAME.to_owned(),
    }
}

impl Render for FileWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.editor
                    .update(cx, |editor, cx| editor.cycle(1, window, cx));
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.editor
                    .update(cx, |editor, cx| editor.cycle(-1, window, cx));
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                window_closing::close_window(&this.editor, window, cx);
            }))
            .on_action(cx.listener(|this, _: &GoToLine, window, cx| {
                editor_tabs::prompt_for_line(&this.editor, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowStructure, window, cx| {
                this.editor.update(cx, |editor, cx| {
                    editor.show_structure(SymbolServers::WithoutProject, window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &GoToImplementation, window, cx| {
                this.editor.update(cx, |editor, cx| {
                    let servers = SymbolServers::WithoutProject;
                    editor.go_to_place(Goto::Implementation, servers, window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &GoToTypeDefinition, window, cx| {
                this.editor.update(cx, |editor, cx| {
                    let servers = SymbolServers::WithoutProject;
                    editor.go_to_place(Goto::TypeDefinition, servers, window, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                this.editor
                    .update(cx, |editor, cx| editor.go_back(window, cx));
            }))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| {
                this.editor
                    .update(cx, |editor, cx| editor.go_forward(window, cx));
            }))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(div().flex_1().min_h_0().child(self.editor.clone()))
            .child(StatusBar::unless_changed(&self.status_bar))
            .children(self.editor.read(cx).structure())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::title;

    #[test]
    fn the_title_tells_files_of_the_same_name_apart() {
        let home = Some(Path::new("/Users/me"));
        assert_eq!(
            title(Some(Path::new("/Users/me/notes/a.md")), home),
            "a.md — ~/notes"
        );
        assert_eq!(title(None, home), "Taso Code");
    }
}

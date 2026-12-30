//! どこでも検索と最近のファイル、ファイルの構造を、画面に重ねて出す。

use std::path::Path;

use gpui_kit::component::input::Rope;
use gpui_kit::{
    Action, App, AppContext as _, Context, Entity, FocusHandle, Subscription, Task, Window,
};

use super::{GitIntegration, Workbench};
use crate::editor_tabs::{
    EditorTabs, GoToImplementation, GoToTypeDefinition, ShowStructure, SymbolServers, Tenure,
};
use crate::git::Repository;
use crate::lsp::{self, Goto};
use crate::quick_search::{QuickSearch, QuickSearchEvent, Scope, Sources, project_files};
use crate::windows::RecentFiles;

/// 開いている検索。
pub(super) struct OpenSearch {
    pub(super) view: Entity<QuickSearch>,
    /// 閉じたときにフォーカスを戻すところ。
    previous: Option<FocusHandle>,
    _events: Subscription,
}

impl Workbench {
    /// 検索を開く。開いていれば、開き直す。
    pub(super) fn open_search(
        &mut self,
        scope: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editor.update(cx, |tabs, cx| {
            tabs.close_structure(window, cx);
        });
        let previous = match self.search.take() {
            Some(open) => open.previous,
            None => window.focused(cx),
        };
        let excluded = self
            .exclusions
            .update(cx, |exclusions, cx| exclusions.settled(cx));
        let tabs = self.editor.read(cx);
        let sources = Sources {
            root: self.root.clone(),
            excluded,
            recent: tabs.recent_files(),
            repository: self.repository(cx),
            servers: self.servers(),
            editor: tabs.active_focus(cx),
        };
        let view = cx.new(|cx| QuickSearch::new(scope, sources, window, cx));
        let events = cx.subscribe_in(&view, window, Self::search_event);
        self.search = Some(OpenSearch {
            view,
            previous,
            _events: events,
        });
        cx.notify();
    }

    /// 使ってよいリポジトリ。制限モードでは `None`。
    fn repository(&self, cx: &App) -> Option<Repository> {
        match &self.git {
            GitIntegration::Repository { state, .. } => Some(state.read(cx).repository().clone()),
            _ => None,
        }
    }

    /// 中央のペイン。定義へ移動で型の宣言を探すときは、プロジェクトのファイルを調べる。
    pub(super) fn new_editor(root: &Path, cx: &mut Context<Self>) -> Entity<EditorTabs> {
        let this = cx.weak_entity();
        let list = move |cx: &mut App| {
            this.update(cx, |this, cx| this.list_files(cx))
                .unwrap_or_else(|_| Task::ready(Vec::new()))
        };
        cx.new(|cx| {
            let mut editor = EditorTabs::new(cx).with_root(root.to_path_buf(), cx);
            editor.find_types_in(Box::new(list));
            editor
        })
    }

    /// プロジェクトのファイルの、プロジェクトのディレクトリからのパス。
    fn list_files(&self, cx: &mut Context<Self>) -> Task<Vec<String>> {
        let excluded = self
            .exclusions
            .update(cx, |exclusions, cx| exclusions.settled(cx));
        let repository = self.repository(cx);
        let root = self.root.clone();
        cx.background_spawn(async move {
            project_files::list(&root, repository.as_ref(), &excluded.await)
        })
    }

    pub(super) fn recent_files(
        &mut self,
        _: &RecentFiles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_search(Scope::Recent, window, cx);
    }

    /// 前面のファイルの構造を出す。
    pub(super) fn show_structure(
        &mut self,
        _: &ShowStructure,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_search(window, cx);
        let servers = self
            .servers()
            .map_or(SymbolServers::Restricted, SymbolServers::Available);
        self.editor
            .update(cx, |tabs, cx| tabs.show_structure(servers, window, cx));
    }

    /// カーソルの位置の名前の、`goto` へ移動する。
    fn go_to_place(&self, goto: Goto, window: &mut Window, cx: &mut Context<Self>) {
        let servers = self
            .servers()
            .map_or(SymbolServers::Restricted, SymbolServers::Available);
        self.editor
            .update(cx, |tabs, cx| tabs.go_to_place(goto, servers, window, cx));
    }

    pub(super) fn go_to_implementation(
        &mut self,
        _: &GoToImplementation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_place(Goto::Implementation, window, cx);
    }

    pub(super) fn go_to_type_definition(
        &mut self,
        _: &GoToTypeDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_place(Goto::TypeDefinition, window, cx);
    }

    /// 検索かファイルの構造を閉じて、フォーカスを戻す。どちらも開いていなければ `false`。
    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let closed = self
            .editor
            .update(cx, |tabs, cx| tabs.close_structure(window, cx));
        let Some(open) = self.search.take() else {
            return closed;
        };
        open.previous
            .unwrap_or_else(|| self.focus_handle.clone())
            .focus(window, cx);
        cx.notify();
        true
    }

    fn search_event(
        &mut self,
        _: &Entity<QuickSearch>,
        event: &QuickSearchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_search(window, cx);
        match event {
            QuickSearchEvent::Dismiss => {}
            QuickSearchEvent::OpenFile(path, position) => {
                let position = *position;
                self.editor.update(cx, |tabs, cx| {
                    if let Some(position) = position {
                        let placement = Box::new(move |_: &Rope| position);
                        tabs.jump_to(path.clone(), placement, Tenure::Kept, window, cx);
                    } else {
                        tabs.open(path.clone(), window, cx);
                    }
                });
            }
            QuickSearchEvent::OpenSymbol(symbol) => {
                let (position, encoding) = (symbol.position, symbol.encoding);
                self.editor.update(cx, |tabs, cx| {
                    tabs.jump_to(
                        symbol.path.clone(),
                        Box::new(move |text| lsp::to_editor_position(text, position, encoding)),
                        Tenure::Kept,
                        window,
                        cx,
                    );
                });
            }
            QuickSearchEvent::Run(action) => self.run_command(action.as_ref(), window, cx),
        }
    }

    /// 前面のエディタかプレビュー（なければこのウィンドウ）に、`action` を送る。
    fn run_command(&mut self, action: &dyn Action, window: &mut Window, cx: &mut Context<Self>) {
        let target = self
            .editor
            .read(cx)
            .active_focus(cx)
            .unwrap_or_else(|| self.focus_handle.clone());
        target.focus(window, cx);
        let action = action.boxed_clone();
        // アクションはこのビューにも届くので、更新が終わってから送る。
        window.defer(cx, move |window, cx| {
            target.dispatch_action(action.as_ref(), window, cx);
        });
    }
}

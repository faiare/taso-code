//! TODO の一覧を、画面の骨組みにつなぐ。

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::{AppContext as _, Context, Entity, IntoElement, Subscription, Window, actions};

use super::Workbench;
use super::tool_window::ToolWindow;
use crate::editor_tabs::EditorTabs;
use crate::exclusions::Exclusions;
use crate::localization::tr;
use crate::todos::{OpenTodo, Todos};

actions!(
    workbench,
    [
        /// TODO の一覧を開く。
        ShowTodos
    ]
);

/// TODO の一覧と、選んだ行へ移動するための購読。
pub(super) struct TodoList {
    pub list: Entity<Todos>,
    _open: Subscription,
}

impl Workbench {
    pub(super) fn new_todo_list(
        root: &Path,
        editor: &Entity<EditorTabs>,
        exclusions: &Entity<Exclusions>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TodoList {
        let (root, editor, exclusions) = (root.to_path_buf(), editor.clone(), exclusions.clone());
        let list = cx.new(|_| Todos::new(root, editor, exclusions));
        let open = cx.subscribe_in(&list, window, Self::open_todo);
        TodoList { list, _open: open }
    }

    pub(super) fn show_todos(
        &mut self,
        _: &ShowTodos,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.layout.is_open(ToolWindow::Todo) {
            self.todos
                .list
                .update(cx, |todos, cx| todos.refresh(window, cx));
        } else {
            self.toggle_tool(ToolWindow::Todo, window, cx);
        }
    }

    /// 一覧が見えているかを伝える。開き方（アイコン・復元・信頼）によらず調べられるよう、描く前に呼ぶ。
    pub(super) fn prepare_todos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.trusted && self.layout.is_open(ToolWindow::Todo);
        if self.todos.list.read(cx).is_shown() != shown {
            self.todos
                .list
                .update(cx, |todos, cx| todos.set_shown(shown, window, cx));
        }
    }

    fn open_todo(
        &mut self,
        _: &Entity<Todos>,
        todo: &OpenTodo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (path, tenure) = (todo.path.clone(), todo.tenure);
        let todo = todo.clone();
        self.editor.update(cx, |editor, cx| {
            let placement = Box::new(move |text: &_| todo.position_in(text));
            editor.jump_to(path, placement, tenure, window, cx);
        });
    }

    /// 見出しの右の、調べ直すボタン。
    pub(super) fn render_todo_actions(cx: &Context<Self>) -> impl IntoElement + use<> {
        Button::new("refresh-todos")
            .ghost()
            .xsmall()
            .icon(IconName::RefreshCw)
            .tooltip(tr!("調べ直す", "Refresh", "새로 고침"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.todos
                    .list
                    .update(cx, |todos, cx| todos.refresh(window, cx));
            }))
    }
}

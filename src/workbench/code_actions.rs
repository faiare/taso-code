//! コードアクション（⌥Enter）と、そのうちのインポートの整理。候補を尋ねてメニューに出すのは、エディタの部品と `lsp` が行う。
//! ここは、選ばれたものを、名前の変更と同じくファイルツリーの操作としてディスクに行う。

use std::path::PathBuf;
use std::rc::Rc;

use anyhow::{Context as _, Result};
use futures::future::join_all;
use gpui_kit::component::input::{EditorState, ToggleCodeActions};
use gpui_kit::{AsyncWindowContext, Context, Entity, Focusable as _, WeakEntity, Window};

use super::Workbench;
use super::refactoring::{first_line, rewritten, undo_hint};
use crate::editor_tabs::OrganizeImports;
use crate::file_ops::{Done, FileOperation};
use crate::file_tree::FileTree;
use crate::file_watcher::FileChanges;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{LanguageServers, OfferedAction, ProjectEdit};
use crate::notifications::Notice;

impl Workbench {
    /// 候補を尋ねるアクションを、エディタの部品より先に受ける。尋ねる先がなければ、部品は何も
    /// 言わないので、ここで知らせる。
    pub(super) fn before_code_actions(
        &mut self,
        _: &ToggleCodeActions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.read(cx).active_editor().cloned() else {
            return;
        };
        // エディタの中の検索欄で打ったキー。
        if !editor.focus_handle(cx).is_focused(window) {
            cx.stop_propagation();
            return;
        }
        if editor
            .read(cx)
            .context_menu_capabilities()
            .has_code_actions()
        {
            // 補完の候補が出たままだと、キーがそちらに届く。
            editor.update(cx, EditorState::dismiss_lsp_overlays);
            return;
        }
        cx.stop_propagation();
        let message = if self.language_servers.is_some() {
            tr!(
                "このファイルに使える言語サーバーがないため、修正や変換の候補を出せません。",
                "Code actions are unavailable because no language server is available for this file.",
                "이 파일에 사용할 수 있는 언어 서버가 없어 코드 작업을 사용할 수 없습니다."
            )
        } else {
            tr!(
                "修正や変換の候補には言語サーバーを使うため、制限モードでは使えません。",
                "Code actions need a language server, so they are unavailable in restricted mode.",
                "코드 작업에는 언어 서버가 필요하므로 제한 모드에서는 사용할 수 없습니다."
            )
        };
        self.notify_user(Notice::info(message), window, cx);
    }

    /// 前面のファイルのインポートを、メニューを出さずに整理する。
    pub(super) fn organize_imports(
        &mut self,
        _: &OrganizeImports,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.editor.read(cx);
        if tabs.is_active_readonly() {
            return;
        }
        let Some(editor) = tabs.active_editor().cloned() else {
            return;
        };
        let Some(servers) = self.servers() else {
            self.notify_user(
                Notice::info(tr!(
                    "インポートの整理には言語サーバーを使うため、制限モードでは使えません。",
                    "Organizing imports needs a language server, so it's unavailable in \
                     restricted mode.",
                    "import 정리에는 언어 서버가 필요하므로 제한 모드에서는 사용할 수 없습니다."
                )),
                window,
                cx,
            );
            return;
        };
        let waiting = Self::tell_when_slow(
            tr!(
                "インポートを整理しています…",
                "Organizing imports…",
                "import를 정리하는 중…"
            ),
            window,
            cx,
        );
        let asked = servers.update(cx, |servers, cx| servers.organize_imports(&editor, cx));
        cx.spawn_in(window, async move |this, cx| {
            let action = asked.await;
            drop(waiting);
            if let Some(action) = action {
                this.update_in(cx, |this, window, cx| {
                    this.apply_code_action(action, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// `action`（メニューで選ばれたものか、インポートの整理）を適用する。
    pub(super) fn apply_code_action(
        &mut self,
        action: Rc<OfferedAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(servers) = self.servers() else {
            return;
        };
        let saved = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        let tree = self.file_tree.clone();
        tree.update(cx, |tree, _| tree.begin_step());
        let waiting = Self::tell_when_slow(
            tr!(
                "選んだ操作を行っています…",
                "Applying the action…",
                "선택한 작업을 적용하는 중…"
            ),
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            let title = action.title().to_owned();
            let mut done = Done::new();
            let result = Self::perform(&this, &servers, &tree, &action, &mut done, cx).await;
            drop(waiting);
            tree.update(cx, |tree, _| {
                tree.end_step(tr_format!("「{title}」", "“{title}”", "‘{title}’"), &done);
            });
            this.update_in(cx, |this, window, cx| {
                let count = rewritten(&done);
                if let Err(error) = result {
                    this.notify_user(
                        Notice::error(first_line(&error)).title(tr_format!(
                            "「{title}」を行えません",
                            "Couldn't apply “{title}”",
                            "‘{title}’을(를) 적용할 수 없습니다"
                        )),
                        window,
                        cx,
                    );
                } else if count > 1 {
                    let (hint, files) = (undo_hint(cx), plural(count, "file", "files"));
                    this.notify_user(
                        Notice::success(tr_format!(
                            "{count} 個のファイルを書き換えました。{hint}",
                            "Updated {count} {files}. {hint}",
                            "파일 {count}개를 변경했습니다. {hint}"
                        )),
                        window,
                        cx,
                    );
                }
            })
            .ok();
        })
        .detach();
    }

    /// `action` の編集を行い、続けてコマンドを実行する。済んだ操作は、途中で失敗しても `done` に足す。
    async fn perform(
        this: &WeakEntity<Self>,
        servers: &Entity<LanguageServers>,
        tree: &Entity<FileTree>,
        action: &Rc<OfferedAction>,
        done: &mut Done,
        cx: &mut AsyncWindowContext,
    ) -> Result<()> {
        let plan = servers
            .update(cx, |_, cx| LanguageServers::plan_action(action.clone(), cx))
            .await?;
        if let Some(edit) = plan.edit
            && !Self::apply_edit(this, tree, edit, done, cx).await?
        {
            return Ok(());
        }
        let Some(command) = plan.command else {
            return Ok(());
        };
        let mut running = servers.update(cx, |servers, _| servers.run_command(action, command))?;
        while let Some(mut request) = running.next_edit(cx).await? {
            let applied = async {
                let edit = request.take_edit().context(tr!(
                    "言語サーバーの答えを読めません",
                    "Couldn't read the language server's response",
                    "언어 서버의 응답을 읽을 수 없습니다"
                ))?;
                let edit =
                    servers.update(cx, |servers, _| servers.requested_edit(&running, edit))?;
                Self::apply_edit(this, tree, edit, done, cx).await
            }
            .await;
            match applied {
                Ok(true) => {
                    servers.update(cx, |servers, _| servers.edit_applied(&mut running));
                    request.accept();
                }
                Ok(false) => {
                    request.refuse(tr!(
                        "ファイルを書き換えられませんでした",
                        "The files couldn't be changed",
                        "파일을 변경하지 못했습니다"
                    ));
                    return Ok(());
                }
                Err(error) => {
                    request.refuse(&first_line(&error));
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// `edit` をディスクに行い、開いているエディタに反映し終えるまで待つ。失敗してファイルツリーが
    /// 知らせたら `false`。
    async fn apply_edit(
        this: &WeakEntity<Self>,
        tree: &Entity<FileTree>,
        edit: ProjectEdit,
        done: &mut Done,
        cx: &mut AsyncWindowContext,
    ) -> Result<bool> {
        let operations = Self::operations(this, edit, cx).await?;
        let wanted = operations.len();
        let step = tree
            .update(cx, |_, cx| FileTree::run_step(operations, cx))
            .await;
        let complete = step.len() == wanted;
        let paths: Vec<PathBuf> = step
            .iter()
            .filter(|(operation, _)| matches!(operation, FileOperation::Rewrite(_)))
            .filter_map(|(_, path)| path.clone())
            .collect();
        done.extend(step);
        let reloads = this.update_in(cx, |this, window, cx| {
            this.editor.update(cx, |editor, cx| {
                editor.reload(&FileChanges::of(paths), window, cx)
            })
        })?;
        join_all(reloads).await;
        Ok(complete)
    }
}

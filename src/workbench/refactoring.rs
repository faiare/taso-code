//! 名前の変更と、ファイルを移したときの参照の書き換え。
//!
//! 言語サーバーに編集を尋ね、ファイルツリーの操作としてディスクに行う（ツリーで取り消せる）。
//! 開いているファイルには、ディスクの変更として反映する。そのため、尋ねる前に未保存の変更を
//! 保存しておく。

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use gpui_kit::{AppContext as _, AsyncWindowContext, Context, Entity, Task, WeakEntity, Window};

use super::Workbench;
use crate::editor_tabs::RenameSymbol;
use crate::file_ops::{Done, FileOperation, display_name};
use crate::file_tree::FileTree;
use crate::lsp::{LanguageServers, Move, ProjectEdit, Symbol};
use crate::name_dialog::{self, NamePrompt};
use crate::notifications::Notice;

/// 調べ終わらないときに、待っていることを知らせるまでの時間。
const PATIENCE: Duration = Duration::from_secs(2);

/// 参照を書き換えられなかった理由を並べる数。
const MAX_WARNINGS: usize = 5;

const UNDO_HINT: &str = if cfg!(target_os = "macos") {
    "プロジェクトのツリーで ⌘Z を押すと、まとめて取り消せます。"
} else {
    "プロジェクトのツリーで Ctrl+Z を押すと、まとめて取り消せます。"
};

impl Workbench {
    fn notify_user(&self, notice: Notice, window: &mut Window, cx: &mut Context<Self>) {
        self.notifications.update(cx, |notifications, cx| {
            notifications.push(notice, window, cx);
        });
    }

    /// 前面のエディタのカーソルの位置にある名前を変える。新しい名前はダイアログで尋ねる。
    pub(super) fn rename_symbol(
        &mut self,
        _: &RenameSymbol,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.editor.read(cx).active_editor().cloned() else {
            return;
        };
        let Some(language) = &self.language_servers else {
            self.notify_user(
                Notice::info("名前の変更には言語サーバーを使うため、制限モードでは使えません。"),
                window,
                cx,
            );
            return;
        };
        let Some(symbol) = language.servers.read(cx).symbol_at_cursor(&editor, cx) else {
            self.notify_user(
                Notice::info(
                    "カーソルの位置に、名前を変えられるものがありません\
                     （Rust・TypeScript・JavaScript・PHP・HTML・CSS で使えます）。",
                ),
                window,
                cx,
            );
            return;
        };
        let name = symbol.name.clone();
        let this = cx.entity().downgrade();
        name_dialog::open(
            NamePrompt {
                title: format!("「{name}」の名前を変える").into(),
                selected: Some(0..name.len()),
                initial: name.clone(),
                ok_label: "名前を変更",
                checkbox: None,
            },
            move |new_name, _, window, cx| {
                if new_name != name {
                    this.update(cx, |this, cx| {
                        this.apply_symbol_rename(symbol.clone(), new_name.to_owned(), window, cx);
                    })
                    .ok();
                }
                Ok(())
            },
            window,
            cx,
        );
    }

    fn apply_symbol_rename(
        &mut self,
        symbol: Symbol,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(servers) = self.servers() else {
            return;
        };
        let old_name = symbol.name.clone();
        let label = format!("「{old_name}」から「{new_name}」への名前の変更");
        let saved = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        let tree = self.file_tree.clone();
        tree.update(cx, |tree, _| tree.begin_step());
        let waiting = Self::tell_when_slow("名前を使っている所を調べています…", window, cx);
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            let operations = async {
                let edit = servers
                    .update(cx, |_, cx| {
                        LanguageServers::rename_symbol(symbol, &new_name, cx)
                    })
                    .await?;
                let operations = Self::operations(&this, edit, cx).await?;
                if operations.is_empty() {
                    bail!("変えられるものが見つかりませんでした");
                }
                anyhow::Ok(operations)
            }
            .await;
            drop(waiting);
            let (done, error) = match operations {
                Ok(operations) => {
                    let run = tree.update(cx, |_, cx| FileTree::run_step(operations, cx));
                    (run.await, None)
                }
                Err(error) => (Done::new(), Some(error)),
            };
            tree.update(cx, |tree, _| tree.end_step(label, &done));
            this.update_in(cx, |this, window, cx| {
                let count = rewritten(&done);
                if let Some(error) = error {
                    this.notify_user(
                        Notice::error(first_line(&error))
                            .title(format!("「{old_name}」の名前を変えられません")),
                        window,
                        cx,
                    );
                } else if count > 1 {
                    // 開いていないファイルも変わったことが分かるようにする。
                    this.notify_user(
                        Notice::success(format!(
                            "{count} 個のファイルを書き換えました。{UNDO_HINT}"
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

    /// 名前の変更と移動 `operations` を、参照の書き換えと一緒に行う。書き換えられない参照が
    /// あっても移し、そのことを知らせる。
    pub(super) fn move_with_references(
        &mut self,
        operations: Vec<FileOperation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = FileOperation::label(&operations);
        let moves: Vec<Move> = operations
            .iter()
            .filter_map(|operation| match operation {
                FileOperation::Rename { from, to } => Some(Move {
                    from: from.clone(),
                    to: to.clone(),
                }),
                _ => None,
            })
            .collect();
        let servers = self.servers();
        let saved = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        let tree = self.file_tree.clone();
        tree.update(cx, |tree, _| tree.begin_step());
        let waiting = Self::tell_when_slow(
            "移すファイルへの参照を調べています。終わってから移します。",
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            let mut warnings = Vec::new();
            let mut php = Vec::new();
            let mut planned = operations;
            if let Some(servers) = &servers {
                let plan = servers
                    .update(cx, |servers, cx| servers.plan_move(moves, cx))
                    .await;
                warnings = plan.warnings;
                php = plan.php;
                match Self::operations(&this, plan.edit, cx).await {
                    Ok(operations) => planned = operations,
                    Err(error) => warnings.push(first_line(&error)),
                }
            }
            let mut done = tree
                .update(cx, |_, cx| FileTree::run_step(planned, cx))
                .await;
            // 移せなかったものの参照は書き換えない。
            php.retain(|step| was_moved(&done, &step.from));
            if let Some(servers) = &servers {
                // 一緒に移したファイルの中の参照は、書き換えた後でないと見つからない。
                let rounds = php.len().min(2);
                for round in 0..rounds {
                    let (edit, failed) = servers
                        .update(cx, |servers, cx| {
                            servers.references_after_move(php.clone(), round > 0, cx)
                        })
                        .await;
                    for warning in failed {
                        if !warnings.contains(&warning) {
                            warnings.push(warning);
                        }
                    }
                    match Self::operations(&this, edit, cx).await {
                        Ok(operations) => {
                            let run = tree.update(cx, |_, cx| FileTree::run_step(operations, cx));
                            done.extend(run.await);
                        }
                        Err(error) => {
                            warnings.push(first_line(&error));
                            break;
                        }
                    }
                }
            }
            drop(waiting);
            tree.update(cx, |tree, _| tree.end_step(label, &done));
            this.update_in(cx, |this, window, cx| {
                this.report_move(&done, &warnings, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn report_move(
        &self,
        done: &Done,
        warnings: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = rewritten(done);
        if count > 0 {
            self.notify_user(
                Notice::success(format!(
                    "{count} 個のファイルの参照を書き換えました。{UNDO_HINT}"
                )),
                window,
                cx,
            );
        }
        if !warnings.is_empty() && !done.is_empty() {
            let mut lines: Vec<String> = warnings.iter().take(MAX_WARNINGS).cloned().collect();
            if warnings.len() > MAX_WARNINGS {
                lines.push(format!("ほか {} 件", warnings.len() - MAX_WARNINGS));
            }
            self.notify_user(
                Notice::warning(lines.join("\n")).title("書き換えていない参照があります"),
                window,
                cx,
            );
        }
    }

    fn servers(&self) -> Option<Entity<LanguageServers>> {
        self.language_servers
            .as_ref()
            .map(|language| language.servers.clone())
    }

    /// `PATIENCE` が過ぎても捨てられなければ、`message` を知らせる。
    fn tell_when_slow(
        message: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            this.update_in(cx, |this, window, cx| {
                this.notify_user(Notice::info(message), window, cx);
            })
            .ok();
        })
    }

    /// `edit` を、ディスクへの操作にする。自動では保存できなかった変更のあるファイルは
    /// 書き換えられないので、断る。
    async fn operations(
        this: &WeakEntity<Self>,
        edit: ProjectEdit,
        cx: &mut AsyncWindowContext,
    ) -> Result<Vec<FileOperation>> {
        let unsaved = this.update(cx, |this, cx| {
            let editor = this.editor.read(cx);
            edit.paths()
                .find(|path| editor.is_unsaved(path))
                .map(Path::to_path_buf)
        })?;
        if let Some(path) = unsaved {
            bail!(
                "{} に保存できていない変更があるため、書き換えられません",
                display_name(&path)
            );
        }
        cx.background_spawn(async move { edit.into_operations() })
            .await
    }
}

fn rewritten(done: &Done) -> usize {
    let paths: std::collections::BTreeSet<&PathBuf> = done
        .iter()
        .filter_map(|(operation, path)| match operation {
            FileOperation::Rewrite(_) => path.as_ref(),
            _ => None,
        })
        .collect();
    paths.len()
}

fn was_moved(done: &Done, path: &Path) -> bool {
    done.iter().any(|(operation, _)| {
        matches!(operation, FileOperation::Rename { from, .. } if path.starts_with(from))
    })
}

/// エラーの文の 1 行目。サーバーによっては、内部の詳細が続く。
fn first_line(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    text.lines().next().unwrap_or_default().to_owned()
}

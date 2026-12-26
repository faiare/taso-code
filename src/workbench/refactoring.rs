//! 名前の変更と、ファイルを移したときの参照の書き換え。
//!
//! 言語サーバーに編集を尋ね、ファイルツリーの操作としてディスクに行う（ツリーで取り消せる）。
//! 開いているファイルには、ディスクの変更として反映する。そのため、尋ねる前に未保存の変更を
//! 保存しておく。

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    App, AppContext as _, AsyncWindowContext, Context, Entity, Task, WeakEntity, Window,
};

use super::Workbench;
use crate::editor_tabs::RenameSymbol;
use crate::file_ops::{Done, FileOperation, display_name};
use crate::file_tree::FileTree;
use crate::keymap;
use crate::localization::{plural, tr, tr_format};
use crate::lsp::{LanguageServers, Move, ProjectEdit, Symbol};
use crate::name_dialog::{self, NamePrompt};
use crate::notifications::Notice;

/// 調べ終わらないときに、待っていることを知らせるまでの時間。
const PATIENCE: Duration = Duration::from_secs(2);

/// 参照を書き換えられなかった理由を並べる数。
const MAX_WARNINGS: usize = 5;

pub(super) fn undo_hint(cx: &App) -> String {
    match keymap::label("treeUndo", cx) {
        Some(key) => tr_format!(
            "プロジェクトのツリーで{key} を押すと、まとめて取り消せます。",
            "Press {key} in the project tree to undo everything at once.",
            "프로젝트 트리에서 {key} 키를 누르면 한 번에 실행 취소할 수 있습니다."
        ),
        None => tr!(
            "プロジェクトのツリーで右クリックのメニューから取り消すと、まとめて取り消せます。",
            "Right-click the project tree and choose undo to undo everything at once.",
            "프로젝트 트리의 오른쪽 클릭 메뉴에서 한 번에 실행 취소할 수 있습니다."
        )
        .to_owned(),
    }
}

impl Workbench {
    pub(super) fn notify_user(&self, notice: Notice, window: &mut Window, cx: &mut Context<Self>) {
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
                Notice::info(tr!(
                    "名前の変更には言語サーバーを使うため、制限モードでは使えません。",
                    "Rename needs a language server, so it is unavailable in restricted mode.",
                    "이름 바꾸기에는 언어 서버가 필요하므로 제한 모드에서는 사용할 수 없습니다."
                )),
                window,
                cx,
            );
            return;
        };
        let Some(symbol) = language.servers.read(cx).symbol_at_cursor(&editor, cx) else {
            self.notify_user(
                Notice::info(tr!(
                    "カーソルの位置に、名前を変えられるものがありません\
                     （Rust・TypeScript・JavaScript・PHP・HTML・CSS で使えます）。",
                    "There is nothing to rename at the caret \
                     (rename works in Rust, TypeScript, JavaScript, PHP, HTML, and CSS).",
                    "커서 위치에 이름을 바꿀 수 있는 항목이 없습니다\
                     (Rust, TypeScript, JavaScript, PHP, HTML, CSS에서 사용할 수 있습니다)."
                )),
                window,
                cx,
            );
            return;
        };
        // 前に尋ねた答えは、もう要らない。
        self.rename_check = None;
        let Some(answer) = language.servers.read(cx).prepare_rename(&symbol, cx) else {
            Self::ask_new_name(symbol, window, cx);
            return;
        };
        let waiting = Self::tell_when_slow(
            tr!(
                "名前を変えられるかを調べています…",
                "Checking whether the name can be changed…",
                "이름을 바꿀 수 있는지 확인하는 중…"
            ),
            window,
            cx,
        );
        self.rename_check = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            drop(waiting);
            this.update_in(cx, |this, window, cx| {
                // 待っている間にほかのことを始めていたら、割り込まない。
                if this.editor.read(cx).active_editor() != Some(&editor)
                    || window.has_active_dialog(cx)
                {
                    return;
                }
                match answer {
                    Ok(()) => Self::ask_new_name(symbol, window, cx),
                    Err(error) => {
                        this.notify_user(rename_failed(&symbol.name, &error), window, cx);
                    }
                }
            })
            .ok();
        }));
    }

    /// `symbol` の新しい名前をダイアログで尋ねて、変える。
    fn ask_new_name(symbol: Symbol, window: &mut Window, cx: &mut Context<Self>) {
        let name = symbol.name.clone();
        let this = cx.entity().downgrade();
        name_dialog::open(
            NamePrompt {
                title: tr_format!(
                    "「{name}」の名前を変える",
                    "Rename “{name}”",
                    "‘{name}’ 이름 바꾸기"
                )
                .into(),
                selected: Some(0..name.len()),
                initial: name.clone(),
                ok_label: tr!("名前を変更", "Rename", "이름 바꾸기"),
                checkbox: None,
                blank: None,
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
        let label = tr_format!(
            "「{old_name}」から「{new_name}」への名前の変更",
            "rename of “{old_name}” to “{new_name}”",
            "‘{old_name}’에서 ‘{new_name}’(으)로 이름 바꾸기"
        );
        let saved = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        let tree = self.file_tree.clone();
        tree.update(cx, |tree, _| tree.begin_step());
        let waiting = Self::tell_when_slow(
            tr!(
                "名前を使っている所を調べています…",
                "Finding usages of the name…",
                "이름이 사용된 위치를 찾는 중…"
            ),
            window,
            cx,
        );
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
                    bail!(tr!(
                        "変えられるものが見つかりませんでした",
                        "Nothing to rename was found",
                        "변경할 항목을 찾지 못했습니다"
                    ));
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
                    this.notify_user(rename_failed(&old_name, &error), window, cx);
                } else if count > 1 {
                    // 開いていないファイルも変わったことが分かるようにする。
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
            tr!(
                "移すファイルへの参照を調べています。終わってから移します。",
                "Finding references to the files. They will be moved when this is done.",
                "이동할 파일의 참조를 찾고 있습니다. 완료되면 이동합니다."
            ),
            window,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            let mut warnings = Vec::new();
            let mut planned = operations;
            if let Some(servers) = &servers {
                let plan = servers
                    .update(cx, |servers, cx| servers.plan_move(moves, cx))
                    .await;
                warnings = plan.warnings;
                match Self::operations(&this, plan.edit, cx).await {
                    Ok(operations) => planned = operations,
                    Err(error) => warnings.push(first_line(&error)),
                }
            }
            let done = tree
                .update(cx, |_, cx| FileTree::run_step(planned, cx))
                .await;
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
            let (hint, files) = (undo_hint(cx), plural(count, "file", "files"));
            self.notify_user(
                Notice::success(tr_format!(
                    "{count} 個のファイルの参照を書き換えました。{hint}",
                    "Updated references in {count} {files}. {hint}",
                    "파일 {count}개의 참조를 업데이트했습니다. {hint}"
                )),
                window,
                cx,
            );
        }
        if !warnings.is_empty() && !done.is_empty() {
            let mut lines: Vec<String> = warnings.iter().take(MAX_WARNINGS).cloned().collect();
            if warnings.len() > MAX_WARNINGS {
                let rest = warnings.len() - MAX_WARNINGS;
                lines.push(tr_format!(
                    "ほか {rest} 件",
                    "and {rest} more",
                    "외 {rest}건"
                ));
            }
            self.notify_user(
                Notice::warning(lines.join("\n")).title(tr!(
                    "書き換えていない参照があります",
                    "Some references were not updated",
                    "업데이트하지 않은 참조가 있습니다"
                )),
                window,
                cx,
            );
        }
    }

    pub fn servers(&self) -> Option<Entity<LanguageServers>> {
        self.language_servers
            .as_ref()
            .map(|language| language.servers.clone())
    }

    /// `PATIENCE` が過ぎても捨てられなければ、`message` を知らせる。
    pub(super) fn tell_when_slow(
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
    pub(super) async fn operations(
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
            let name = display_name(&path);
            bail!(tr_format!(
                "{name} に保存できていない変更があるため、書き換えられません",
                "{name} has unsaved changes, so it can't be modified",
                "{name}에 저장하지 못한 변경 사항이 있어 변경할 수 없습니다"
            ));
        }
        cx.background_spawn(async move { edit.into_operations() })
            .await
    }
}

pub(super) fn rewritten(done: &Done) -> usize {
    let paths: std::collections::BTreeSet<&PathBuf> = done
        .iter()
        .filter_map(|(operation, path)| match operation {
            FileOperation::Rewrite(_) => path.as_ref(),
            _ => None,
        })
        .collect();
    paths.len()
}

fn rename_failed(name: &str, error: &anyhow::Error) -> Notice {
    Notice::error(first_line(error)).title(tr_format!(
        "「{name}」の名前を変えられません",
        "Couldn't rename “{name}”",
        "‘{name}’의 이름을 바꿀 수 없습니다"
    ))
}

/// エラーの文の 1 行目。サーバーによっては、内部の詳細が続く。
pub(super) fn first_line(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    text.lines().next().unwrap_or_default().to_owned()
}

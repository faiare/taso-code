//! プロジェクトの TypeScript の版が変わったら、それに合うサーバーを起動し直す。
//!
//! TypeScript 7 以降はその `tsc`、6 以前は vtsls を使う（`servers.rs`）ので、`npm install` などで
//! 版が変わると、使うサーバーも変わる。同じサーバーでも、動いているものは前の版を読み込んだまま
//! なので、起動し直す。

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext as _, Context, Entity, Task};

use super::content_mappers;
use super::servers::{self, ProjectTypeScript};
use super::{EditorState, LanguageServers, RESTART_DELAY, Server, ServerKind};
use crate::file_types;
use crate::file_watcher::FileChanges;

/// プロジェクトの TypeScript を使うサーバー。
pub const KINDS: [ServerKind; 2] = [ServerKind::TypeScript, ServerKind::VueTypeScript];

#[derive(Default)]
pub struct TypeScriptSwitch {
    /// それぞれのサーバーを、最後に起動したときのもの。
    pub decided: HashMap<ServerKind, Decision>,
    /// 変更が落ち着くのを待って、調べ直している。
    check: Option<Task<()>>,
}

/// `file` から探して見つけた TypeScript。
#[derive(Clone, PartialEq, Eq)]
pub struct Decision {
    file: PathBuf,
    typescript: Option<ProjectTypeScript>,
}

impl Decision {
    /// ディスクを読むので、バックグラウンドで呼ぶ。
    pub fn new(file: PathBuf, root: &Path) -> Self {
        let typescript = servers::project_typescript(&file, root);
        Self { file, typescript }
    }
}

/// 開いている TypeScript・JavaScript・Astro・Svelte のファイル。
struct Shown {
    editor: Entity<EditorState>,
    path: PathBuf,
    /// content mapper で読む言語（`content_mappers.rs`）なら、その名前。
    mapped: Option<&'static str>,
    /// content mapper で読むファイルは、TypeScript の版によっては、どのサーバーにも見せない。
    kind: Option<ServerKind>,
}

impl LanguageServers {
    /// `changes` で TypeScript が入れ替わったかもしれなければ、落ち着いてから調べ直す。
    pub(super) fn check_typescript(&mut self, changes: &FileChanges, cx: &mut Context<Self>) {
        if !may_replace(changes)
            || !(KINDS.iter().any(|kind| self.servers.contains_key(kind))
                || self
                    .shown_typescript(cx)
                    .iter()
                    .any(|shown| shown.mapped.is_some()))
        {
            return;
        }
        self.typescript.check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RESTART_DELAY).await;
            // 起動の途中のものは、入れ替わる前の TypeScript で決めたかもしれない。
            loop {
                let Ok(preparing) = this.update(cx, |this, _| {
                    this.is_preparing_typescript()
                        .then(|| this.wait_for_readiness())
                }) else {
                    return;
                };
                let Some(preparing) = preparing else {
                    break;
                };
                preparing.await.ok();
            }
            let Ok((root, decided, shown)) = this.update(cx, |this, cx| {
                (
                    this.root.clone(),
                    this.typescript.decided.clone(),
                    this.shown_typescript(cx),
                )
            }) else {
                return;
            };
            let paths: Vec<_> = shown
                .iter()
                .map(|shown| (shown.path.clone(), shown.mapped))
                .collect();
            let (kinds, found) = cx
                .background_spawn({
                    let decided = decided.clone();
                    async move {
                        let kinds: Vec<_> = paths
                            .iter()
                            .map(|(path, mapped)| {
                                let installed = servers::installed_typescript_kind(path, &root)?;
                                Some(match mapped {
                                    Some(language) => {
                                        servers::language_server(language, path, &root)
                                    }
                                    None => Some(installed),
                                })
                            })
                            .collect();
                        let found: Vec<_> = decided
                            .into_iter()
                            .map(|(kind, decided)| (kind, Decision::new(decided.file, &root)))
                            .collect();
                        (kinds, found)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                // 調べている間に始まった起動は、落ち着いた後の TypeScript で決めている。
                if this.is_preparing_typescript() {
                    return;
                }
                let moved = shown
                    .into_iter()
                    .zip(kinds)
                    .filter(|(shown, kind)| kind.is_some_and(|kind| kind != shown.kind))
                    .map(|(shown, _)| shown)
                    .collect();
                this.show_again(moved, cx);
                for (kind, found) in found {
                    if this.typescript.decided.get(&kind) == decided.get(&kind) {
                        this.switch_typescript(kind, found, cx);
                    }
                }
            })
            .ok();
        }));
    }

    fn is_preparing_typescript(&self) -> bool {
        KINDS
            .iter()
            .any(|kind| self.servers.get(kind).is_some_and(Server::is_preparing))
    }

    /// `.vue` のファイルは、TypeScript の版によらず同じサーバーに見せるので含めない。
    fn shown_typescript(&self, cx: &App) -> Vec<Shown> {
        self.documents
            .iter()
            .filter(|document| !document.is_shown_to(ServerKind::Vue))
            .filter_map(|document| {
                let kind = KINDS.into_iter().find(|kind| document.is_shown_to(*kind));
                let language = file_types::language_of(Some(&self.root), &document.path, cx);
                let mapped = content_mappers::is_mapped(language).then_some(language);
                (kind.is_some() || mapped.is_some()).then(|| Shown {
                    editor: document.editor.clone(),
                    path: document.path.clone(),
                    mapped,
                    kind,
                })
            })
            .collect()
    }

    /// `moved` のファイルを、いまの TypeScript に合うサーバーに見せ直す。見せるファイルの
    /// なくなったサーバーは止める。
    fn show_again(&mut self, moved: Vec<Shown>, cx: &mut Context<Self>) {
        let mut left = Vec::new();
        for Shown {
            editor, path, kind, ..
        } in moved
        {
            // 調べている間に閉じたか、名前を変えたもの。
            if !self.documents.iter().any(|document| {
                document.editor == editor
                    && document.path == path
                    && kind.is_none_or(|kind| document.is_shown_to(kind))
            }) {
                continue;
            }
            self.rename_document(path, &editor, cx);
            if let Some(kind) = kind
                && !left.contains(&kind)
            {
                left.push(kind);
            }
        }
        for kind in left {
            if self.file_shown_to(kind).is_none() {
                self.relaunch(kind, None, cx);
            }
        }
    }

    /// `kind` のサーバーの使う TypeScript が `found` に変わっていたら、起動し直す。
    fn switch_typescript(&mut self, kind: ServerKind, found: Decision, cx: &mut Context<Self>) {
        // 見つからないのは、インストールの途中で一時的に消えているだけのことがある。
        if found.typescript.is_none()
            || self.typescript.decided.get(&kind) == Some(&found)
            || self.servers.get(&kind).is_none_or(Server::is_preparing)
        {
            return;
        }
        let file = self.file_shown_to(kind).map(|_| found.file);
        self.relaunch(kind, file, cx);
    }
}

/// `changes` で、プロジェクトの TypeScript が入れ替わったかもしれないか。
fn may_replace(changes: &FileChanges) -> bool {
    changes.needs_rescan() || changes.paths().iter().any(|path| is_typescript(path))
}

/// `path` が `node_modules` そのものか、その中の TypeScript（7 以降の OS ごとのパッケージを含む）か。
fn is_typescript(path: &Path) -> bool {
    let mut names = path.iter();
    while let Some(name) = names.next() {
        if name == "node_modules"
            && names.clone().next().is_none_or(|package| {
                ["typescript", "@typescript"]
                    .map(OsStr::new)
                    .contains(&package)
            })
        {
            return true;
        }
    }
    false
}

//! 言語サーバーをまとめて止め、起動し直して索引を作り直させる。

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use futures::FutureExt as _;
use futures::future::join_all;
use gpui_kit::{AppContext as _, Context};

use super::index_dirs::is_reached_without_links;
use super::{LanguageServers, Server, ServerKind};
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;

impl LanguageServers {
    /// このプロジェクトのサーバーを起動し直して、索引を作り直させる。
    ///
    /// 索引をプロジェクトに残すサーバー（[`ServerKind::project_index`]）のものは、止めている間に消す。
    pub fn rebuild_indexes(&mut self, cx: &mut Context<Self>) {
        if self.pauses > 0 {
            cx.emit(Notice::info(tr!(
                "索引は、いま作り直しているところです。",
                "The indexes are already being rebuilt.",
                "색인을 이미 다시 만들고 있습니다."
            )));
            return;
        }
        let indexes: Vec<_> = self
            .restartable()
            .filter_map(|kind| Some((kind, kind.project_index()?, self.files_shown_to(kind))))
            .collect();
        let mut names: Vec<_> = self.restartable().map(ServerKind::name).collect();
        names.sort_unstable();
        if names.is_empty() {
            cx.emit(Notice::info(tr!(
                "動いている言語サーバーはありません。索引は、次に起動したときに作ります。",
                "No language servers are running. The indexes will be built the next \
                     time one starts.",
                "실행 중인 언어 서버가 없습니다. 색인은 다음에 시작할 때 만듭니다."
            )));
            return;
        }
        let stopped = self.pause(cx);
        let names = names.join(tr!("・", ", ", ", "));
        cx.emit(
            Notice::info(tr_format!(
                "{names} を起動し直しています。",
                "Restarting {names}.",
                "{names}을(를) 다시 시작하고 있습니다."
            ))
            .title(tr!(
                "索引を作り直します",
                "Rebuilding indexes",
                "색인을 다시 만듭니다"
            )),
        );
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            stopped.await;
            let unremoved = cx
                .background_spawn(async move {
                    let mut unremoved = Vec::new();
                    for (kind, index, files) in indexes {
                        let failed = remove_indexes(index, &files, &root);
                        unremoved.extend(failed.into_iter().map(|(dir, error)| (kind, dir, error)));
                    }
                    unremoved
                })
                .await;
            this.update(cx, |this, cx| {
                for (kind, dir, error) in unremoved {
                    cx.emit(unremoved_notice(kind, &dir, &error));
                }
                this.resume(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `kind` のサーバーに見せるファイル。
    fn files_shown_to(&self, kind: ServerKind) -> Vec<PathBuf> {
        self.documents
            .iter()
            .filter(|document| document.views.iter().any(|view| view.kind == kind))
            .map(|document| document.path.clone())
            .collect()
    }

    /// 止めて起動し直すサーバー。ダウンロードの途中と、ダウンロードを断られたものは含めない。
    fn restartable(&self) -> impl Iterator<Item = ServerKind> {
        self.servers
            .iter()
            .filter(|(_, server)| {
                matches!(
                    server,
                    Server::Starting | Server::Running(_) | Server::Unavailable
                )
            })
            .map(|(kind, _)| *kind)
    }

    /// サーバーをすべて止め、[`Self::resume`] を同じ回数だけ呼ぶまで起動しない。返す Future は、
    /// 止まり終えると終わる。
    pub fn pause(&mut self, cx: &mut Context<Self>) -> impl Future<Output = ()> + use<> {
        self.pauses += 1;
        // 探している・初期化している最中のものに、続きをさせない。
        self.generation += 1;
        self.restarts.clear();
        let kinds: Vec<_> = self.restartable().collect();
        let stopped: Vec<_> = self
            .processes
            .drain()
            .filter_map(|(_, process)| process.0.stop())
            .collect();
        for kind in kinds {
            self.pulls.remove(&kind);
            // 起動し直すまで、準備中として扱う（表示を出し、定義へ移動などを待たせる）。
            self.servers.insert(kind, Server::Starting);
            self.disconnect(kind, cx);
        }
        self.readiness_changed(cx);
        join_all(stopped).map(drop)
    }

    /// [`Self::pause`] で止めたサーバーと、その間に要るようになったサーバーを起動する。
    /// 見せるファイルがなければ、次に開いたときに起動する。
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.pauses = self.pauses.saturating_sub(1);
        if self.pauses > 0 {
            return;
        }
        let waiting: Vec<_> = self
            .servers
            .iter()
            .filter(|(_, server)| matches!(server, Server::Starting))
            .map(|(kind, _)| *kind)
            .collect();
        // 一緒に使うサーバーは、ダウンロードの確認が 1 つになるよう、まとめて始める。
        let mut starts: HashMap<PathBuf, Vec<ServerKind>> = HashMap::new();
        for kind in waiting {
            if let Some(file) = self.file_shown_to(kind) {
                starts.entry(file).or_default().push(kind);
            } else {
                self.servers.remove(&kind);
            }
        }
        self.readiness_changed(cx);
        for (file, kinds) in starts {
            self.start(kinds, file, cx);
        }
    }
}

fn unremoved_notice(kind: ServerKind, dir: &Path, error: &io::Error) -> Notice {
    let dir = dir.display();
    let name = kind.name();
    Notice::warning(format!("{dir}: {error}")).title(tr_format!(
        "{name} の索引を消せません",
        "Couldn't clear the {name} index",
        "{name} 색인을 지울 수 없습니다"
    ))
}

/// `root` と、`files` のディレクトリから `root` までにある `index` を消し、消せなかったものを返す。
/// サーバーを止めてから、バックグラウンドで呼ぶ。
///
/// プロジェクトの外の索引（`compile_commands.json` のない C のファイルのものなど）は、ほかの
/// エディタと分け合うので消さない。
fn remove_indexes(index: &str, files: &[PathBuf], root: &Path) -> Vec<(PathBuf, io::Error)> {
    let dirs: BTreeSet<&Path> = files
        .iter()
        .flat_map(|file| file.ancestors().skip(1))
        .filter(|dir| dir.starts_with(root))
        .chain([root])
        .collect();
    dirs.into_iter()
        .map(|dir| dir.join(index))
        .filter(|index| is_reached_without_links(root, index))
        .filter_map(|index| {
            let error = std::fs::remove_dir_all(&index).err()?;
            Some((index, error))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use super::remove_indexes;
    use crate::lsp::{clangd, swift};

    #[test]
    fn only_indexes_in_the_project_are_removed() {
        for name in [clangd::INDEX, swift::INDEX] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("project");
            let index = |dir: &Path| {
                let index = dir.join(name);
                fs::create_dir_all(&index).unwrap();
                fs::write(index.join("a.idx"), "").unwrap();
                index
            };
            let removed = [index(&root), index(&root.join("lib"))];
            let kept = [index(dir.path()), index(&root.join("other"))];
            // リンクの先は、ほかの所のもの。
            let elsewhere = index(&dir.path().join("elsewhere"));
            fs::create_dir_all(root.join("lib/src")).unwrap();
            let first = Path::new(name).iter().next().unwrap();
            symlink(
                dir.path().join("elsewhere").join(first),
                root.join("lib/src").join(first),
            )
            .unwrap();

            let unremoved = remove_indexes(name, &[root.join("lib/src/a.c")], &root);

            assert!(unremoved.is_empty());
            for index in removed {
                assert!(!index.exists(), "{}", index.display());
                assert!(index.parent().unwrap().exists());
            }
            for index in kept.into_iter().chain([elsewhere]) {
                assert!(index.join("a.idx").exists(), "{}", index.display());
            }
        }
    }
}

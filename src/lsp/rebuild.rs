//! 言語サーバーをまとめて止め、起動し直して索引を作り直させる。

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;

use futures::FutureExt as _;
use futures::future::join_all;
use gpui_kit::{AppContext as _, Context};

use super::{LanguageServers, Server, ServerKind, clangd};
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;

impl LanguageServers {
    /// このプロジェクトのサーバーを起動し直して、索引を作り直させる。
    ///
    /// 索引をディスクに残すのは clangd だけなので、ほかは起動し直すだけでよい。
    pub fn rebuild_indexes(&mut self, cx: &mut Context<Self>) {
        if self.pauses > 0 {
            cx.emit(Notice::info(tr!(
                "索引は、いま作り直しているところです。",
                "The indexes are already being rebuilt.",
                "색인을 이미 다시 만들고 있습니다."
            )));
            return;
        }
        let clangd_files = self
            .restartable()
            .any(|kind| kind == ServerKind::Clangd)
            .then(|| self.files_shown_to(ServerKind::Clangd));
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
            let unremoved = match clangd_files {
                Some(files) => {
                    cx.background_spawn(async move { clangd::remove_indexes(&files, &root) })
                        .await
                }
                None => Vec::new(),
            };
            this.update(cx, |this, cx| {
                for (dir, error) in unremoved {
                    cx.emit(clangd::unremoved_notice(&dir, &error));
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

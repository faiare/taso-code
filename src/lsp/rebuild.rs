//! 言語サーバーをまとめて止め、起動し直して索引を作り直させる。

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;

use futures::FutureExt as _;
use futures::future::join_all;
use gpui_kit::Context;

use super::{LanguageServers, Server, ServerKind};
use crate::notifications::Notice;

impl LanguageServers {
    /// このプロジェクトのサーバーを起動し直して、索引を作り直させる。
    ///
    /// いま使っているサーバーは、どれも索引をディスクに残さないので、消すファイルはない。
    pub fn rebuild_indexes(&mut self, cx: &mut Context<Self>) {
        if self.pauses > 0 {
            cx.emit(Notice::info("索引は、いま作り直しているところです。"));
            return;
        }
        let mut names: Vec<_> = self.restartable().map(ServerKind::name).collect();
        names.sort_unstable();
        if names.is_empty() {
            cx.emit(Notice::info(
                "動いている言語サーバーはありません。索引は、次に起動したときに作ります。",
            ));
            return;
        }
        let stopped = self.pause(cx);
        cx.emit(
            Notice::info(format!("{} を起動し直しています。", names.join("・")))
                .title("索引を作り直します"),
        );
        cx.spawn(async move |this, cx| {
            stopped.await;
            this.update(cx, Self::resume).ok();
        })
        .detach();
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

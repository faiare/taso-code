//! 言語サーバーに尋ねたことを、エディタの本文に重ねて出す機能の、共通の口。
//!
//! どれも利用者が頼まなくても動くので、見えているファイルだけを、カーソルや編集が落ち着いてから尋ね、
//! 待つ間に古くなった問い合わせは捨てる。得られなければ、知らせずに何も出さない。

use std::time::Duration;

use gpui_kit::component::Theme;
use gpui_kit::component::input::EditorState;
use gpui_kit::{Context, Entity, Subscription};

use super::{EditorTabs, OpenTab};
use crate::lsp::LanguageServers;

/// カーソルか編集が止まってから、尋ねるまでの時間。
pub(super) const SETTLE_DELAY: Duration = Duration::from_millis(200);

/// 尋ねる言語サーバー。
pub(super) struct Source {
    pub(super) servers: Entity<LanguageServers>,
    _changes: [Subscription; 2],
}

impl EditorTabs {
    /// 本文に重ねるものを `servers` に尋ねる。`None` なら（制限モードなど）、出しているものも消す。
    pub fn set_language_servers(
        &mut self,
        servers: Option<Entity<LanguageServers>>,
        cx: &mut Context<Self>,
    ) {
        self.servers = servers.map(|servers| Source {
            _changes: [
                // 準備が終わると、尋ねられるようになる。
                cx.observe(&servers, |this, _, cx| this.consult_servers(cx)),
                cx.observe_global::<Theme>(|this, cx| {
                    this.forget_answers(cx);
                    this.consult_servers(cx);
                }),
            ],
            servers,
        });
        if self.servers.is_none() {
            self.forget_answers(cx);
        }
        self.consult_servers(cx);
    }

    /// すべてのファイルの、尋ねて出したものを消す。
    fn forget_answers(&mut self, cx: &mut Context<Self>) {
        for file in self.tabs.iter_mut().filter_map(OpenTab::file_mut) {
            file.occurrences.clear(cx);
        }
    }

    /// 見えているファイルのうち、まだ答えのないものを尋ねる。
    pub(super) fn consult_servers(&mut self, cx: &mut Context<Self>) {
        if self.servers.is_none() {
            return;
        }
        let fronts: Vec<_> = self
            .tabs
            .fronts()
            .filter_map(|at| Some(self.file(at)?.state.clone()))
            .collect();
        for state in fronts {
            self.retry_occurrences(&state, cx);
        }
    }

    /// `state` の本文が変わった。
    pub(super) fn answers_outdated(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if let Some(file) = self.file_of(state) {
            file.occurrences.clear(cx);
        }
    }

    /// `state` のカーソルかスクロールが動いたかもしれない（ほかの変化でも呼ばれる）。
    pub(super) fn answers_moved(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        if self.servers.is_some() {
            self.follow_cursor(state, cx);
        }
    }

    pub(super) fn is_front(&self, state: &Entity<EditorState>) -> bool {
        self.tabs
            .fronts()
            .any(|at| self.file(at).is_some_and(|file| file.state == *state))
    }
}

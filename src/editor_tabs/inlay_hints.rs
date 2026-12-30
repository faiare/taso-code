//! 推論した型や引数の名前（インレイヒント）を、本文の間に出す。設定で入にしたときだけ使う。
//!
//! 部品は、本文が変わるたびに、少し待ってからファイル全体のヒントを受け口に求め、スクロールでは
//! 求め直さない。ここでは見えている所の前後だけを尋ね、尋ねていない所まで動いたら、部品に求め
//! 直させる。

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::input::{EditorState, InlayHintProvider, Rope};
use gpui_kit::{App, Context, Entity, Subscription, Task, WeakEntity, Window};
use lsp_types::InlayHint;

use super::servers::{SETTLE_DELAY, is_covered, rows_around};
use super::{EditorTabs, OpenTab};
use crate::lsp::LanguageServers;
use crate::settings::Settings;

/// 尋ねた行と、その結果。
#[derive(Default)]
struct Asked {
    rows: Option<Range<usize>>,
    /// 尋ねられなかったか。サーバーの準備が進んだら、尋ね直す。
    failed: bool,
}

/// 1 つのファイルのヒント。
pub(super) struct Hints {
    asked: Rc<RefCell<Asked>>,
    /// 尋ねていない所が見えたので、スクロールが落ち着くのを待っている。その行と、待つ処理。
    scrolling: Option<(Range<usize>, Task<()>)>,
}

/// 部品の受け口。
struct Provider {
    /// `None` なら、出ているものを消す（部品は、受け口を外しても消さない）。
    servers: Option<WeakEntity<LanguageServers>>,
    editor: WeakEntity<EditorState>,
    asked: Rc<RefCell<Asked>>,
}

impl InlayHintProvider for Provider {
    fn inlay_hints(
        &self,
        text: &Rope,
        _: Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<InlayHint>>> {
        let source = self.servers.as_ref().and_then(WeakEntity::upgrade);
        let (Some(servers), Some(editor)) = (source, self.editor.upgrade()) else {
            return Task::ready(Ok(Vec::new()));
        };
        let rows = rows_around(editor.read(cx).visible_row_range(), text);
        *self.asked.borrow_mut() = Asked {
            rows: Some(rows.clone()),
            failed: false,
        };
        let hints = servers.update(cx, |_, cx| LanguageServers::inlay_hints(editor, rows, cx));
        let asked = self.asked.clone();
        cx.spawn(async move |_| {
            let hints = hints.await;
            asked.borrow_mut().failed = hints.is_err();
            // 失敗したら、部品は前のものを残す。
            hints
        })
    }
}

impl EditorTabs {
    /// 設定の入切に合わせる。
    pub(super) fn watch_hint_setting(cx: &mut Context<Self>) -> Subscription {
        cx.observe_global::<Settings>(Self::connect_all_hints)
    }

    /// すべてのファイルの受け口を、設定とサーバーに合わせて付け外しする。
    pub(super) fn connect_all_hints(&mut self, cx: &mut Context<Self>) {
        let files: Vec<_> = self
            .tabs
            .iter()
            .filter_map(OpenTab::file)
            .map(|file| file.state.clone())
            .collect();
        for state in files {
            self.connect_hints(&state, cx);
        }
    }

    pub(super) fn connect_hints(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        let servers = self
            .servers
            .as_ref()
            .filter(|_| Settings::shows_inlay_hints(cx))
            .map(|source| source.servers.downgrade());
        let Some(file) = self.file_of(state) else {
            return;
        };
        if file.answers.hints.is_some() == servers.is_some() {
            return;
        }
        let asked = Rc::default();
        file.answers.hints = servers.is_some().then(|| Hints {
            asked: Rc::clone(&asked),
            scrolling: None,
        });
        let provider = Provider {
            servers,
            editor: state.downgrade(),
            asked,
        };
        state.update(cx, |state, cx| {
            state.lsp_mut().inlay_hint_provider = Some(Rc::new(provider));
            state.refresh(cx);
        });
    }

    /// サーバーの準備が進んだ。尋ねられなかったファイルを、尋ね直す。
    pub(super) fn retry_hints(&mut self, state: &Entity<EditorState>, cx: &mut Context<Self>) {
        self.connect_hints(state, cx);
        if self
            .file_of(state)
            .and_then(|file| file.answers.hints.as_ref())
            .is_some_and(|hints| std::mem::take(&mut hints.asked.borrow_mut().failed))
        {
            state.update(cx, EditorState::refresh);
        }
    }

    /// サーバーが、前の答えはもう古いと知らせてきた。
    pub(super) fn hints_outdated(&mut self, cx: &mut Context<Self>) {
        for file in self.tabs.iter().filter_map(OpenTab::file) {
            if file.answers.hints.is_some() {
                file.state.update(cx, EditorState::refresh);
            }
        }
    }

    /// 尋ねていない所が見えていれば、スクロールが落ち着いてから尋ねる。
    pub(super) fn follow_scroll_of_hints(
        &mut self,
        state: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let visible = state.read(cx).visible_row_range();
        let Some(hints) = self
            .file_of(state)
            .and_then(|file| file.answers.hints.as_mut())
        else {
            return;
        };
        let Some(visible) = visible.filter(|visible| {
            // まだ部品が求めていなければ、描いた後に求めてくる。
            let asked = hints.asked.borrow();
            asked
                .rows
                .as_ref()
                .is_some_and(|rows| !is_covered(rows, visible))
        }) else {
            hints.scrolling = None;
            return;
        };
        if hints
            .scrolling
            .as_ref()
            .is_some_and(|(rows, _)| *rows == visible)
        {
            return;
        }
        let editor = state.clone();
        let settled = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(SETTLE_DELAY).await;
            editor.update(cx, EditorState::refresh);
        });
        hints.scrolling = Some((visible, settled));
    }
}

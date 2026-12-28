//! 書きかけのコメント。
//!
//! ウィンドウの外で持ち、送信もここで行う。送っている途中で閉じても結果が残り、開き直した画面から
//! 二重に送ることもない。閉じる前の確認は画面の外で行うので、見せている画面がなくなれば捨てる。

use std::collections::HashMap;

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global};
use serde_json::json;

use super::data::ADD_COMMENT;
use crate::github::ItemId;
use crate::github::client::{self, Failure, Request};
use crate::trust::Trust;

#[derive(Default)]
struct Drafts(HashMap<ItemId, Entity<Draft>>);

impl Global for Drafts {}

pub struct Draft {
    id: ItemId,
    text: String,
    /// 見せている画面の数。
    pages: usize,
    sending: bool,
    failure: Option<Failure>,
}

/// 投稿できた。
pub struct Sent;

impl EventEmitter<Sent> for Draft {}

impl Draft {
    /// `id` への書きかけ。
    pub fn of(id: &ItemId, cx: &mut App) -> Entity<Self> {
        if let Some(draft) = cx.default_global::<Drafts>().0.get(id) {
            return draft.clone();
        }
        let draft = cx.new(|_| Self {
            id: id.clone(),
            text: String::new(),
            pages: 0,
            sending: false,
            failure: None,
        });
        cx.default_global::<Drafts>()
            .0
            .insert(id.clone(), draft.clone());
        draft
    }

    /// 持っている書きかけの数。
    #[cfg(test)]
    pub fn count(cx: &mut App) -> usize {
        cx.default_global::<Drafts>().0.len()
    }

    /// 画面に出した。
    pub fn shown(&mut self) {
        self.pages += 1;
    }

    /// 画面を閉じた。送っている文は、失敗したときのために残す。
    pub fn closed(&mut self, cx: &mut App) {
        self.pages -= 1;
        if !self.sending {
            self.forget_unless_shown(cx);
        }
    }

    fn forget_unless_shown(&self, cx: &mut App) {
        if self.pages == 0 {
            cx.default_global::<Drafts>().0.remove(&self.id);
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_sending(&self) -> bool {
        self.sending
    }

    pub fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }

    pub fn can_send(&self) -> bool {
        !self.sending && !self.text.trim().is_empty()
    }

    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        // 送っている文を、送り終えるまで変えない。
        if !self.sending && self.text != text {
            self.text = text;
            cx.notify();
        }
    }

    /// 読み直して、投稿できたかを確かめられるようになった。
    pub fn forget_failure(&mut self, cx: &mut Context<Self>) {
        if self.failure.take().is_some() {
            cx.notify();
        }
    }

    /// `subject`（issue かプルリクエストの ID）に投稿する。
    pub fn send(&mut self, subject: &str, trust: &Trust, cx: &mut Context<Self>) {
        if !self.can_send() {
            return;
        }
        self.sending = true;
        self.failure = None;
        cx.notify();
        let answer = client::send(
            Request::GraphQl {
                query: ADD_COMMENT,
                variables: json!({ "subject": subject, "body": self.text }),
            },
            trust,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            this.update(cx, |this, cx| {
                this.sending = false;
                match answer {
                    Ok(_) => {
                        this.text.clear();
                        this.forget_unless_shown(cx);
                        cx.emit(Sent);
                    }
                    Err(failure) => this.failure = Some(failure),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

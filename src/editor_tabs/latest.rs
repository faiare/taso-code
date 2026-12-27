//! 最後に尋ねたことの答え。

use std::cell::RefCell;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::Shared;
use gpui_kit::Task;

pub(super) type Answer<T> = Shared<Task<Arc<T>>>;

/// 最後に尋ねたことと、その答え。マウスが動くたびに尋ねられるので、同じことの間は使い回す。
pub(super) struct Latest<K, T: 'static>(RefCell<Option<(K, Answer<T>)>>);

impl<K, T: 'static> Default for Latest<K, T> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<K: PartialEq, T: 'static> Latest<K, T> {
    /// `asked` への答え。前と違うことなら `find` で調べ、前の答えは捨てる。
    pub(super) fn get(&self, asked: K, find: impl FnOnce() -> Task<Arc<T>>) -> Answer<T> {
        let mut latest = self.0.borrow_mut();
        if let Some((known, answer)) = latest.as_ref()
            && *known == asked
        {
            return answer.clone();
        }
        let answer = find().shared();
        *latest = Some((asked, answer.clone()));
        answer
    }

    /// 答えを捨てる。ほかに待つものがなければ、調べるのもやめる。
    pub(super) fn forget(&self) {
        self.0.take();
    }
}

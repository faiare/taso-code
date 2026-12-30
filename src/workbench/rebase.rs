//! 対話的なリベースのダイアログを開き、決めたとおりに実行する。

use gpui_kit::component::WindowExt as _;
use gpui_kit::{Context, Window, actions};

use super::{GitIntegration, Workbench};
use crate::git::Operation;
use crate::localization::tr;
use crate::notifications::Notice;
use crate::{commit_panel, rebase_dialog};

actions!(
    git_actions,
    [
        /// Git のログで選んでいるコミットから HEAD までを、対話的にリベースする。
        RebaseInteractively
    ]
);

fn title() -> &'static str {
    tr!(
        "対話的なリベースを始められません",
        "Couldn't start an interactive rebase",
        "대화형 리베이스를 시작할 수 없습니다"
    )
}

impl Workbench {
    /// Git のログで選んでいるコミット。
    pub(super) fn selected_commit(&self, cx: &Context<Self>) -> Option<String> {
        match &self.git {
            GitIntegration::Repository { log, .. } => log.read(cx).selected().map(str::to_owned),
            _ => None,
        }
    }

    pub(super) fn rebase_interactively(
        &mut self,
        _: &RebaseInteractively,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usable_git(window, cx).is_none() {
            return;
        }
        let Some(oid) = self.selected_commit(cx) else {
            let reason = tr!(
                "Git のログで、書き換えるいちばん古いコミットを選んでください。",
                "Select the oldest commit to rewrite in the Git log.",
                "Git 로그에서 다시 쓸 가장 오래된 커밋을 선택하세요."
            );
            self.show_notice(Notice::info(reason), window, cx);
            return;
        };
        self.rebase_from(oid, window, cx);
    }

    /// コミット `oid` から HEAD までの並べ替えなどを決めるダイアログを開く。
    pub(super) fn rebase_from(&mut self, oid: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        // 未保存の変更も、始める前に「コミットしていない変更」として分かるようにする。
        let saved = self
            .editor
            .update(cx, |editor, cx| editor.flush(window, cx));
        cx.spawn_in(window, async move |this, cx| {
            saved.await;
            let range = cx.update(|_, cx| state.read(cx).rebase_range(oid, cx));
            let Ok(range) = range else {
                return;
            };
            let range = range.await;
            this.update_in(cx, |this, window, cx| {
                let range = match range {
                    Ok(range) => range,
                    Err(error) => {
                        let notice = Notice::warning(error.to_string()).title(title());
                        this.show_notice(notice, window, cx);
                        return;
                    }
                };
                // 読む間に、信頼を取り消したか、ほかのダイアログを開いた。
                if this.git_state() != Some(&state) || window.has_active_dialog(cx) {
                    return;
                }
                let editor = this.editor.clone();
                let this = cx.entity().downgrade();
                rebase_dialog::open(
                    range,
                    move |plan, window, cx| {
                        // 開いている間に信頼を取り消していれば、もう `git` を動かさない。
                        let is_usable = this
                            .read_with(cx, |this, _| this.git_state() == Some(&state))
                            .unwrap_or(false);
                        if !is_usable {
                            return;
                        }
                        let operation = Operation::InteractiveRebase(plan);
                        commit_panel::save_then_run(&editor, &state, operation, None, window, cx)
                            .detach();
                    },
                    window,
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }
}

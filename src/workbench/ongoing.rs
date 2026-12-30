//! 途中の操作（マージ・リベースなど）の帯と、続行・中止・競合の解決。

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex,
};
use gpui_kit::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, actions, div,
};

use super::Workbench;
use crate::commit_panel;
use crate::git::{ChangeKind, Comparison, Ongoing, OngoingKind, Operation, Revisions, short_rev};
use crate::git_dialogs::{self, Confirmation};
use crate::localization::{plural, tr, tr_format};
use crate::notifications::Notice;

actions!(
    git_actions,
    [
        /// 競合しているファイルを解決するタブを開く。
        ResolveConflicts,
        /// 途中の操作を続ける。
        ContinueOperation,
        /// 途中の操作をやめて、始める前に戻すかを確かめる。
        AbortOperation
    ]
);

/// 途中の操作の、帯に出す文。
fn describe(ongoing: &Ongoing) -> String {
    let name = ongoing.kind.name();
    let commit = ongoing.incoming.as_deref().map(short_rev);
    match (ongoing.kind, &ongoing.branch, ongoing.step, commit) {
        (OngoingKind::Rebase, Some(branch), Some((step, all)), _) => tr_format!(
            "「{branch}」のリベースの途中です（{step} / {all}）",
            "Rebasing “{branch}” ({step} of {all})",
            "‘{branch}’ 리베이스 진행 중({step} / {all})"
        ),
        (OngoingKind::Rebase, None, Some((step, all)), _) => tr_format!(
            "リベースの途中です（{step} / {all}）",
            "Rebasing ({step} of {all})",
            "리베이스 진행 중({step} / {all})"
        ),
        (OngoingKind::CherryPick | OngoingKind::Revert, _, _, Some(commit)) => tr_format!(
            "{commit} の{name}の途中です",
            "A {name} of {commit} is in progress",
            "{commit} {name} 진행 중"
        ),
        _ => tr_format!(
            "{name}の途中です",
            "A {name} is in progress",
            "{name} 진행 중"
        ),
    }
}

fn nothing_ongoing() -> &'static str {
    tr!(
        "途中のマージやリベースなどはありません。",
        "No merge, rebase, or similar operation is in progress.",
        "진행 중인 병합이나 리베이스 등이 없습니다."
    )
}

impl Workbench {
    pub(super) fn on_ongoing_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(Self::resolve_conflicts))
            .on_action(cx.listener(Self::continue_operation))
            .on_action(cx.listener(Self::abort_operation))
    }

    fn ongoing_kind(&self, cx: &Context<Self>) -> Option<OngoingKind> {
        let changes = self.git_state()?.read(cx).loaded().snapshot().changes();
        Some(changes.ongoing()?.kind)
    }

    pub(super) fn has_conflicts(&self, cx: &Context<Self>) -> bool {
        self.git_state()
            .is_some_and(|state| state.read(cx).loaded().snapshot().changes().has_conflicts())
    }

    /// 続けられるか。
    pub(super) fn can_continue(&self, cx: &Context<Self>) -> bool {
        self.ongoing_kind(cx).is_some() && !self.has_conflicts(cx)
    }

    pub(super) fn can_abort(&self, cx: &Context<Self>) -> bool {
        self.ongoing_kind(cx).is_some()
    }

    /// `comparison` の比較を開く。競合しているファイルなら、解決するタブを開く。
    pub(super) fn open_comparison(
        &mut self,
        comparison: Comparison,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.git_state().cloned() else {
            return;
        };
        self.editor.update(cx, |editor, cx| {
            let file = comparison.file();
            if *comparison.revisions() == Revisions::Unstaged && file.kind() == ChangeKind::Unmerged
            {
                editor.open_conflict(file.path().to_owned(), &state, window, cx);
            } else {
                editor.open_diff(comparison, &state, window, cx);
            }
        });
    }

    /// 対象のファイルが競合していればそれを、していなければ最初の競合しているファイルを開く。
    fn resolve_conflicts(
        &mut self,
        _: &ResolveConflicts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.usable_git(window, cx) else {
            return;
        };
        let targets = self.target_paths(window, cx);
        let changes = state.read(cx).loaded().snapshot().changes();
        let path = changes
            .conflicts()
            .find(|file| file.is_in(&targets))
            .or_else(|| changes.conflicts().next())
            .map(|file| file.path().to_owned());
        let Some(path) = path else {
            let reason = tr!(
                "競合しているファイルはありません。",
                "No files have conflicts.",
                "충돌하는 파일이 없습니다."
            );
            self.show_notice(Notice::info(reason), window, cx);
            return;
        };
        self.editor.update(cx, |editor, cx| {
            editor.open_conflict(path, &state, window, cx);
        });
    }

    fn continue_operation(
        &mut self,
        _: &ContinueOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        let Some(kind) = self.ongoing_kind(cx) else {
            self.show_notice(Notice::info(nothing_ongoing()), window, cx);
            return;
        };
        if self.has_conflicts(cx) {
            let reason = tr!(
                "競合しているファイルが残っています。すべて解決してから続けてください。",
                "Some files still have conflicts. Resolve all of them, then continue.",
                "충돌하는 파일이 남아 있습니다. 모두 해결한 뒤 계속하세요."
            );
            self.show_notice(Notice::warning(reason), window, cx);
            return;
        }
        commit_panel::save_then_run(
            &self.editor,
            &state,
            Operation::Continue(kind),
            None,
            window,
            cx,
        )
        .detach();
    }

    fn abort_operation(&mut self, _: &AbortOperation, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.idle_git(window, cx) else {
            return;
        };
        let Some(kind) = self.ongoing_kind(cx) else {
            self.show_notice(Notice::info(nothing_ongoing()), window, cx);
            return;
        };
        // 待っている自動保存が、中止した後のファイルとぶつからないようにする。
        self.editor
            .update(cx, |editor, cx| editor.flush(window, cx))
            .detach();
        let text = move || {
            let name = kind.name();
            Confirmation {
                title: tr_format!(
                    "{name}を中止しますか？",
                    "Abort the {name}?",
                    "{name} 작업을 중단하시겠습니까?"
                ),
                description: tr!(
                    "始める前の状態に戻します。途中で解決した競合と、取り込んだファイルに加えた変更は\
                     失われ、元に戻せません。",
                    "This returns to the state before it started. Conflicts you have resolved and \
                     edits to the files being applied will be lost and can't be recovered.",
                    "시작 전 상태로 되돌립니다. 도중에 해결한 충돌과 적용 중인 파일에 가한 변경 \
                     사항은 사라지며 복구할 수 없습니다."
                )
                .to_owned(),
                ok_label: tr!("中止する", "Abort", "중단"),
            }
        };
        git_dialogs::confirm(state, text, Operation::Abort(kind), window, cx);
    }

    /// 途中の操作か、競合しているファイルがあることを知らせる帯。
    pub(super) fn render_ongoing_banner(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let git = self.git_state()?.read(cx);
        let changes = git.loaded().snapshot().changes();
        let ongoing = changes.ongoing();
        let count = changes.conflicts().count();
        if ongoing.is_none() && count == 0 {
            return None;
        }
        let is_running = git.running().is_some();
        let files = plural(count, "file", "files");
        let conflicts = (count > 0).then(|| {
            tr_format!(
                "競合しているファイル: 残り {count} 個",
                "{count} conflicting {files} left",
                "충돌하는 파일: {count}개 남음"
            )
        });
        let ready = (ongoing.is_some() && count == 0).then(|| {
            tr!(
                "競合はありません。続けられます。",
                "No conflicts are left. You can continue.",
                "충돌이 없습니다. 계속할 수 있습니다."
            )
            .to_owned()
        });
        let progress = conflicts.or(ready);
        let label = ongoing
            .map(describe)
            .into_iter()
            .chain(progress.clone())
            .collect::<Vec<_>>()
            .join(" ");
        Some(
            h_flex()
                .id("ongoing-banner")
                .role(Role::Status)
                .aria_label(label)
                .test_support()
                .flex_none()
                .w_full()
                .gap_2()
                .px_3()
                .py_1()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().warning.opacity(0.12))
                .text_sm()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .small()
                        .text_color(cx.theme().warning),
                )
                .children(
                    ongoing.map(|ongoing| div().min_w_0().truncate().child(describe(ongoing))),
                )
                .child(div().flex_1().min_w_0().truncate().children(progress))
                .children((count > 0).then(|| {
                    Button::new("resolve-conflicts")
                        .small()
                        .label(tr!("競合を解決…", "Resolve conflicts…", "충돌 해결…"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.resolve_conflicts(&ResolveConflicts, window, cx);
                        }))
                }))
                .children(ongoing.is_some().then(|| {
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(
                            Button::new("continue-operation")
                                .small()
                                .primary()
                                .label(tr!("続ける", "Continue", "계속"))
                                .disabled(is_running || count > 0)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.continue_operation(&ContinueOperation, window, cx);
                                })),
                        )
                        .child(
                            Button::new("abort-operation")
                                .small()
                                .label(tr!("中止…", "Abort…", "중단…"))
                                .disabled(is_running)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.abort_operation(&AbortOperation, window, cx);
                                })),
                        )
                }))
                .into_any_element(),
        )
    }
}

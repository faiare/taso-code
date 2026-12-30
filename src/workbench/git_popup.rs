//! Git の操作を並べたポップアップと、そこから開くブランチと作業ツリーのメニュー。
//!
//! 画面に重ねて描く。選んだ操作は、元の所にフォーカスを戻してからアクションとして送るので、
//! キーで行ったときと同じものに効く。

use gpui_kit::assets::IconName;
use gpui_kit::base::actions::SelectDown;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Action, AnyElement, Context, DismissEvent, Div, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, SharedString,
    Styled as _, Subscription, TestSupportExt as _, Window, div, px,
};

use super::git_actions::{
    CommitFile, CompareChanges, CopyBranchName, OpenGitPopup, PushBranch, RollBackChanges,
    ShowBranches, ShowFileHistory, ShowWorktrees, ToggleBlame,
};
use super::ongoing::{AbortOperation, ContinueOperation, ResolveConflicts};
use super::rebase::RebaseInteractively;
use super::{OpenCommitPanel, ShowStashes, StashChanges, Workbench};
use crate::app_data::home_dir;
use crate::git::Snapshot;
use crate::keymap;
use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use crate::{git_menus, welcome, windows};

/// 開いているメニュー。
pub(super) struct GitPopup {
    menu: Entity<PopupMenu>,
    /// 数字のキーで選べる操作。
    digits: Vec<(&'static str, Box<dyn Action>)>,
    /// 閉じたときにフォーカスを戻すところ。
    previous: FocusHandle,
    _dismissed: Subscription,
}

/// ポップアップの 1 行。
struct Item {
    digit: Option<&'static str>,
    /// `keymap/operations.rs` での名前。右にキーを出す。
    operation: &'static str,
    icon: IconName,
    label: &'static str,
    action: Box<dyn Action>,
    is_enabled: bool,
}

impl Item {
    fn new(
        digit: Option<&'static str>,
        operation: &'static str,
        icon: IconName,
        label: &'static str,
        action: impl Action,
        is_enabled: bool,
    ) -> Self {
        Self {
            digit,
            operation,
            icon,
            label,
            action: Box::new(action),
            is_enabled,
        }
    }
}

impl Workbench {
    pub(super) fn open_git_popup(
        &mut self,
        _: &OpenGitPopup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.usable_git(window, cx).is_none() {
            return;
        }
        let groups = self.git_popup_items(window, cx);
        let digits = groups
            .iter()
            .flatten()
            .filter_map(|item| Some((item.digit?, item.action.boxed_clone())))
            .collect();
        let this = cx.entity().downgrade();
        self.open_git_menu(digits, window, cx, move |menu, _, cx| {
            let mut menu =
                menu.min_w(px(360.))
                    .label(tr!("Git 操作", "Git operations", "Git 작업"));
            for group in groups {
                menu = menu.separator();
                for item in group {
                    let this = this.clone();
                    let action = item.action.boxed_clone();
                    let (digit, label) = (item.digit.unwrap_or_default(), item.label);
                    let key = keymap::label(item.operation, cx);
                    let is_enabled = item.is_enabled;
                    let icon = Icon::new(item.icon);
                    let (icon, name) = if is_enabled {
                        (icon, SharedString::from(label))
                    } else {
                        let name = tr_format!(
                            "{label}（使用できません）",
                            "{label} (unavailable)",
                            "{label} (사용할 수 없음)"
                        );
                        (icon.text_color(cx.theme().muted_foreground), name.into())
                    };
                    // 部品の `disabled` にすると、矢印キーが飛ばすので、使わない。
                    menu = menu.item(
                        PopupMenuItem::element(move |_, cx| {
                            let muted = cx.theme().muted_foreground;
                            row(digit, label, key.clone(), muted)
                                .when(!is_enabled, |this| this.text_color(muted))
                        })
                        .icon(icon)
                        .accessibility_label(name)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |this, cx| {
                                this.choose_git_action(action.as_ref(), window, cx);
                            })
                            .ok();
                        }),
                    );
                }
            }
            menu
        });
    }

    /// 並べる操作。いまできないものは薄くするが、選べる（操作が、できない理由を知らせる）。
    #[expect(clippy::too_many_lines, reason = "項目を並べた表")]
    fn git_popup_items(&self, window: &Window, cx: &Context<Self>) -> [Vec<Item>; 4] {
        let Some(state) = self.git_state() else {
            return Default::default();
        };
        let git = state.read(cx);
        let snapshot = git.loaded().snapshot();
        let is_idle = git.running().is_none();
        let is_annotated = self.editor.read(cx).is_annotated();
        [
            vec![
                Item::new(
                    Some("1"),
                    "gitCommit",
                    IconName::GitCommitHorizontal,
                    tr!("コミット…", "Commit…", "커밋…"),
                    OpenCommitPanel,
                    true,
                ),
                Item::new(
                    Some("2"),
                    "gitCommitFile",
                    IconName::FileCode,
                    tr!("ファイルのコミット…", "Commit file…", "파일 커밋…"),
                    CommitFile,
                    self.commit_targets(window, cx).is_some(),
                ),
                Item::new(
                    Some("3"),
                    "gitRollback",
                    IconName::Undo2,
                    tr!("ロールバック…", "Roll back…", "롤백…"),
                    RollBackChanges,
                    is_idle && self.rollback_plan(window, cx).is_some(),
                ),
                Item::new(
                    Some("4"),
                    "gitHistory",
                    IconName::RotateCcwClock,
                    tr!("履歴を表示", "Show history", "기록 보기"),
                    ShowFileHistory,
                    self.target_history(window, cx).is_some(),
                ),
                Item::new(
                    Some("5"),
                    "gitBlame",
                    IconName::User,
                    if is_annotated {
                        tr!(
                            "Git Blame の注釈を閉じる",
                            "Close Git blame annotations",
                            "Git Blame 주석 닫기"
                        )
                    } else {
                        tr!(
                            "Git Blame で注釈を付ける",
                            "Annotate with Git blame",
                            "Git Blame으로 주석 달기"
                        )
                    },
                    ToggleBlame,
                    is_annotated || self.blame_target(cx).is_some(),
                ),
                Item::new(
                    Some("6"),
                    "gitDiff",
                    IconName::Replace,
                    tr!("差分を表示", "Show diff", "차이 보기"),
                    CompareChanges,
                    self.target_comparison(window, cx).is_some(),
                ),
            ],
            vec![
                Item::new(
                    Some("7"),
                    "gitBranches",
                    IconName::GitBranch,
                    tr!("ブランチ…", "Branches…", "브랜치…"),
                    ShowBranches,
                    true,
                ),
                Item::new(
                    Some("8"),
                    "gitPush",
                    IconName::ArrowUp,
                    tr!("プッシュ…", "Push…", "푸시…"),
                    PushBranch,
                    is_idle && git_menus::push_head(snapshot).is_some(),
                ),
                Item::new(
                    Some("9"),
                    "gitStash",
                    IconName::Inbox,
                    tr!("変更のスタッシュ…", "Stash changes…", "변경 사항 스태시…"),
                    StashChanges,
                    is_idle && can_stash(snapshot),
                ),
                Item::new(
                    Some("0"),
                    "gitUnstash",
                    IconName::Undo2,
                    tr!(
                        "変更のスタッシュ解除…",
                        "Unstash changes…",
                        "변경 사항 스태시 해제…"
                    ),
                    ShowStashes,
                    true,
                ),
            ],
            vec![
                Item::new(
                    None,
                    "gitResolveConflicts",
                    IconName::GitMerge,
                    tr!("競合を解決…", "Resolve conflicts…", "충돌 해결…"),
                    ResolveConflicts,
                    self.has_conflicts(cx),
                ),
                Item::new(
                    None,
                    "gitContinue",
                    IconName::StepForward,
                    tr!(
                        "マージやリベースなどを続ける",
                        "Continue merge, rebase, etc.",
                        "병합·리베이스 등 계속"
                    ),
                    ContinueOperation,
                    is_idle && self.can_continue(cx),
                ),
                Item::new(
                    None,
                    "gitAbort",
                    IconName::CircleX,
                    tr!(
                        "マージやリベースなどを中止…",
                        "Abort merge, rebase, etc.…",
                        "병합·리베이스 등 중단…"
                    ),
                    AbortOperation,
                    is_idle && self.can_abort(cx),
                ),
            ],
            vec![
                Item::new(
                    None,
                    "gitInteractiveRebase",
                    IconName::ListTree,
                    tr!(
                        "選んだコミットから対話的にリベース…",
                        "Interactive rebase from selected commit…",
                        "선택한 커밋부터 대화형 리베이스…"
                    ),
                    RebaseInteractively,
                    is_idle && self.selected_commit(cx).is_some() && !self.can_abort(cx),
                ),
                Item::new(
                    None,
                    "gitWorktrees",
                    IconName::Folder,
                    tr!("ワークツリー…", "Worktrees…", "워크트리…"),
                    ShowWorktrees,
                    true,
                ),
                Item::new(
                    None,
                    "gitCopyBranchName",
                    IconName::Copy,
                    tr!("ブランチ名をコピー", "Copy branch name", "브랜치 이름 복사"),
                    CopyBranchName,
                    snapshot
                        .head()
                        .branch()
                        .is_some_and(|name| !name.is_empty()),
                ),
            ],
        ]
    }

    pub(super) fn show_branches(
        &mut self,
        _: &ShowBranches,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.usable_git(window, cx) {
            self.open_git_menu(Vec::new(), window, cx, move |menu, window, cx| {
                git_menus::branch_popup(menu, &state, window, cx)
            });
        }
    }

    /// 作業ツリーを並べ、選んだものをプロジェクトとして開く。
    pub(super) fn show_worktrees(
        &mut self,
        _: &ShowWorktrees,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.usable_git(window, cx) else {
            return;
        };
        let current = state.read(cx).repository().workdir().to_path_buf();
        let worktrees = state.update(cx, |state, cx| state.worktrees(cx));
        cx.spawn_in(window, async move |this, cx| {
            let worktrees = worktrees.await;
            this.update_in(cx, |this, window, cx| {
                let worktrees = match worktrees {
                    // 読んでいる間に、信頼を取り消していたら出さない。
                    _ if this.git_state().is_none() => return,
                    Ok(worktrees) => worktrees,
                    Err(error) => {
                        let title = tr!(
                            "ワークツリーを読めません",
                            "Couldn't list worktrees",
                            "워크트리를 읽을 수 없습니다"
                        );
                        let notice = Notice::error(error.to_string()).title(title);
                        this.show_notice(notice, window, cx);
                        return;
                    }
                };
                let workbench = cx.entity().downgrade();
                this.open_git_menu(Vec::new(), window, cx, move |menu, _, _| {
                    let menu =
                        menu.scrollable(true)
                            .label(tr!("ワークツリー", "Worktrees", "워크트리"));
                    worktrees.into_iter().fold(menu, |menu, worktree| {
                        let path = worktree.path;
                        let shown = welcome::display_path(&path, home_dir().as_deref());
                        let label = match worktree.branch {
                            Some(branch) => format!("{branch} — {shown}"),
                            None => shown,
                        };
                        let is_current = path == current;
                        let workbench = workbench.clone();
                        menu.item(
                            PopupMenuItem::new(label)
                                .checked(is_current)
                                .disabled(is_current)
                                .on_click(move |_, window, cx| {
                                    let Err(error) = windows::open_project(&path, cx) else {
                                        return;
                                    };
                                    let notice = Notice::error(error.to_string()).title(tr!(
                                        "ワークツリーを開けません",
                                        "Couldn't open the worktree",
                                        "워크트리를 열 수 없습니다"
                                    ));
                                    workbench
                                        .update(cx, |this, cx| {
                                            this.show_notice(notice, window, cx);
                                        })
                                        .ok();
                                }),
                        )
                    })
                });
            })
            .ok();
        })
        .detach();
    }

    /// メニューを重ねて出す。開いていれば、出し直す。
    fn open_git_menu(
        &mut self,
        digits: Vec<(&'static str, Box<dyn Action>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
        build: impl FnOnce(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu,
    ) {
        self.close_search(window, cx);
        let previous = match self.git_popup.take() {
            Some(open) => open.previous,
            None => window
                .focused(cx)
                .unwrap_or_else(|| self.focus_handle.clone()),
        };
        let menu = PopupMenu::build(window, cx, |menu, window, cx| {
            // `build` が高さを決めなければ、画面の高さまで伸ばす。
            let menu = menu
                .action_context(previous.clone())
                .max_h(window.viewport_size().height - px(120.));
            build(menu, window, cx)
        });
        let focus = menu.focus_handle(cx);
        focus.focus(window, cx);
        // 最初の項目を選んでおく。アクションは、メニューを描いた後でなければ届かない。
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| focus.dispatch_action(&SelectDown, window, cx));
        });
        // フォーカスは、メニューが自分で戻す（項目がダイアログなどに移していれば、そのままにする）。
        let dismissed = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
            this.git_popup = None;
            cx.notify();
        });
        self.git_popup = Some(GitPopup {
            menu,
            digits,
            previous,
            _dismissed: dismissed,
        });
        cx.notify();
    }

    /// ポップアップを閉じてフォーカスを戻し、`action` を送る。
    fn choose_git_action(
        &mut self,
        action: &dyn Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.git_popup.take() else {
            return;
        };
        let target = open.previous;
        target.focus(window, cx);
        cx.notify();
        let action = action.boxed_clone();
        // アクションはこのビューに届くので、更新が終わってから送る。
        window.defer(cx, move |window, cx| {
            target.dispatch_action(action.as_ref(), window, cx);
        });
    }

    pub(super) fn render_git_popup(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let open = self.git_popup.as_ref()?;
        // 下の画面に、クリックもスクロールも届かないようにする。
        Some(
            div()
                .id("git-popup")
                .test_support()
                .absolute()
                .inset_0()
                .occlude()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let stroke = &event.keystroke;
                    let Some(open) = this
                        .git_popup
                        .as_ref()
                        .filter(|_| !stroke.modifiers.modified())
                    else {
                        return;
                    };
                    let chosen = open.digits.iter().find(|(digit, _)| *digit == stroke.key);
                    if let Some((_, action)) = chosen {
                        let action = action.boxed_clone();
                        cx.stop_propagation();
                        this.choose_git_action(action.as_ref(), window, cx);
                    }
                }))
                .child(
                    h_flex()
                        .pt(px(80.))
                        .items_start()
                        .justify_center()
                        .child(open.menu.clone()),
                )
                .into_any_element(),
        )
    }
}

/// スタッシュできる変更があるか。
pub(super) fn can_stash(snapshot: &Snapshot) -> bool {
    let changes = snapshot.changes();
    snapshot.head().oid().is_some()
        && !changes.has_conflicts()
        && !(changes.staged().is_empty() && changes.unstaged().is_empty())
}

/// 数字・名前・キーの順に並べた行。
fn row(
    digit: &'static str,
    label: &'static str,
    key: Option<String>,
    muted: gpui_kit::Hsla,
) -> Div {
    h_flex()
        .flex_1()
        .gap_2()
        .child(div().w(px(12.)).text_color(muted).child(digit))
        .child(div().flex_1().child(label))
        .children(key.map(|key| div().text_color(muted).child(SharedString::from(key))))
}

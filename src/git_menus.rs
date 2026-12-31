//! Git の操作を並べたメニュー。タイトルバーのブランチのメニューと、
//! Git のツールウィンドウの右クリックメニューが同じ項目を使う。

use std::fmt::Write as _;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex};
use gpui_kit::{
    App, ClipboardItem, Context, Entity, IntoElement, ParentElement as _, Styled as _, Window,
};

use crate::git::{
    ChangeKind, Comparison, Operation, Ref, RefKind, ResetMode, Revisions, Snapshot, Stage,
    WorkingChanges,
};
use crate::git_dialogs::{self, Confirmation};
use crate::git_state::{GitState, Loaded};
use crate::localization::{tr, tr_format};

/// メニューの項目が操作を始めるのに要るもの。
#[derive(Clone)]
struct Target {
    state: Entity<GitState>,
    /// 操作の実行中は、どの項目も選べない。
    busy: bool,
}

impl Target {
    fn new(state: &Entity<GitState>, cx: &App) -> Self {
        Self {
            state: state.clone(),
            busy: state.read(cx).running().is_some(),
        }
    }

    /// 選ぶと `operation` を実行する項目。
    fn run(&self, label: impl Into<gpui_kit::SharedString>, operation: Operation) -> PopupMenuItem {
        let state = self.state.clone();
        PopupMenuItem::new(label)
            .disabled(self.busy)
            .on_click(move |_, _, cx| {
                let operation = operation.clone();
                state.update(cx, |state, cx| state.run(operation, cx));
            })
    }

    /// 選ぶとダイアログなどを開く項目。
    fn open(
        &self,
        label: impl Into<gpui_kit::SharedString>,
        open: impl Fn(Entity<GitState>, &mut Window, &mut App) + 'static,
    ) -> PopupMenuItem {
        let state = self.state.clone();
        PopupMenuItem::new(label)
            .disabled(self.busy)
            .on_click(move |_, window, cx| open(state.clone(), window, cx))
    }
}

/// タイトルバーのブランチのメニュー。全体の操作の後に、ブランチごとのサブメニューを並べる。
pub fn branch_popup(
    menu: PopupMenu,
    state: &Entity<GitState>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let target = Target::new(state, cx);
    let loaded = state.read(cx).loaded().clone();
    let snapshot = loaded.snapshot();
    let current = snapshot.head().branch().map(str::to_owned);
    let head = snapshot.head().oid().map(str::to_owned);

    let mut menu = menu
        .scrollable(true)
        .max_h(gpui_kit::px(560.))
        .item(
            target
                .run(tr!("プル", "Pull", "풀"), Operation::Pull)
                .icon(IconName::ArrowDown)
                .disabled(target.busy || current.is_none()),
        )
        .item(push_current(&target, snapshot).icon(IconName::ArrowUp))
        .item(
            target
                .run(tr!("フェッチ", "Fetch", "페치"), Operation::Fetch)
                .icon(IconName::RefreshCw)
                .disabled(target.busy || snapshot.remotes().is_empty()),
        )
        .item({
            let start = current.clone().or(head.clone()).unwrap_or_default();
            target
                .open(
                    tr!("新しいブランチ…", "New branch…", "새 브랜치…"),
                    move |state, window, cx| {
                        git_dialogs::new_branch(state, start.clone(), window, cx);
                    },
                )
                .icon(IconName::Plus)
                .disabled(target.busy || head.is_none())
        });

    for (kind, heading) in [
        (RefKind::LocalBranch, tr!("ローカル", "Local", "로컬")),
        (RefKind::RemoteBranch, tr!("リモート", "Remote", "원격")),
    ] {
        let branches: Vec<&Ref> = snapshot
            .refs()
            .iter()
            .filter(|r| r.kind() == kind)
            .collect();
        if branches.is_empty() {
            continue;
        }
        menu = menu.separator().label(heading);
        for branch in branches {
            let branch = branch.clone();
            let is_current = current.as_deref() == Some(branch.name());
            let label = branch_label(&branch);
            let snapshot_for_menu = loaded.clone();
            let target = target.clone();
            menu = menu.submenu_with_icon(
                Some(if is_current {
                    IconName::Check.into()
                } else {
                    IconName::GitBranch.into()
                }),
                label,
                window,
                cx,
                move |menu, _, _| ref_actions(menu, &target, &branch, snapshot_for_menu.snapshot()),
            );
        }
    }
    menu
}

/// 一覧に出すブランチの名前。上流との差があれば添える。
fn branch_label(branch: &Ref) -> String {
    let mut label = branch.name().to_owned();
    if branch.ahead() > 0 {
        let _ = write!(label, " ↑{}", branch.ahead());
    }
    if branch.behind() > 0 {
        let _ = write!(label, " ↓{}", branch.behind());
    }
    label
}

/// 今のブランチ。離れているか、まだコミットがなければ `None`。
pub fn current_branch(snapshot: &Snapshot) -> Option<&Ref> {
    snapshot
        .head()
        .branch()
        .and_then(|name| snapshot.local_branch(name))
}

/// Git のツールウィンドウの見出しに並べる、リモートとやり取りするボタン。
/// 取り込む・送るコミットがあれば、その数を添える。
pub fn sync_buttons(state: &Entity<GitState>, cx: &App) -> impl IntoElement {
    let git = state.read(cx);
    let busy = git.running().is_some();
    let snapshot = git.loaded().snapshot();
    let branch = current_branch(snapshot);
    let counted = |label: &str, count: usize| {
        if count == 0 {
            label.to_owned()
        } else {
            format!("{label} {count}")
        }
    };
    let button = |id: &'static str, icon: IconName, label: String, operation: Option<Operation>| {
        let state = state.clone();
        Button::new(id)
            .ghost()
            .xsmall()
            .icon(icon)
            .label(label)
            .disabled(busy || operation.is_none())
            .on_click(move |_, _, cx| {
                if let Some(operation) = operation.clone() {
                    state.update(cx, |state, cx| state.run(operation, cx));
                }
            })
    };
    h_flex()
        .gap_1()
        .child(button(
            "fetch",
            IconName::CloudDownload,
            tr!("フェッチ", "Fetch", "페치").to_owned(),
            fetch(snapshot),
        ))
        .child(button(
            "pull",
            IconName::ArrowDown,
            counted(tr!("プル", "Pull", "풀"), branch.map_or(0, Ref::behind)),
            pull(snapshot),
        ))
        .child(button(
            "push",
            IconName::ArrowUp,
            counted(
                tr!("プッシュ", "Push", "푸시"),
                branch.map_or(0, Ref::ahead),
            ),
            push_head(snapshot),
        ))
}

/// リモートから取ってくる操作。リモートがなければ `None`。
pub fn fetch(snapshot: &Snapshot) -> Option<Operation> {
    (!snapshot.remotes().is_empty()).then_some(Operation::Fetch)
}

/// 今のブランチに上流の変更を取り込む操作。上流がなければ `None`。
pub fn pull(snapshot: &Snapshot) -> Option<Operation> {
    current_branch(snapshot)?.upstream()?;
    Some(Operation::Pull)
}

/// 今のブランチをプッシュする操作。ブランチを離れているか、リモートがなければ `None`。
pub fn push_head(snapshot: &Snapshot) -> Option<Operation> {
    push_operation(current_branch(snapshot)?, snapshot)
}

/// 今のブランチをプッシュする項目。
fn push_current(target: &Target, snapshot: &Snapshot) -> PopupMenuItem {
    match push_head(snapshot) {
        Some(operation) => target.run(tr!("プッシュ", "Push", "푸시"), operation),
        None => PopupMenuItem::new(tr!("プッシュ", "Push", "푸시")).disabled(true),
    }
}

/// 次のコミットの後に、今のブランチをプッシュする操作。最初のコミットの前で、ブランチがまだ
/// なくても決められる。ブランチを離れているか、リモートがなければ `None`。
pub fn push_after_commit(snapshot: &Snapshot) -> Option<Operation> {
    if let Some(branch) = current_branch(snapshot) {
        return push_operation(branch, snapshot);
    }
    Some(Operation::Push {
        branch: snapshot.head().branch()?.to_owned(),
        remote: snapshot.default_remote()?.to_owned(),
        set_upstream: true,
    })
}

/// ブランチの上流の、リモートの名前とリモートでのブランチの名前。上流がなければ `None`。
fn remote_upstream<'a>(branch: &'a Ref, snapshot: &'a Snapshot) -> Option<(&'a str, &'a str)> {
    let upstream = branch.upstream()?;
    snapshot.remotes().iter().find_map(|remote| {
        let name = upstream.strip_prefix(remote.as_str())?.strip_prefix('/')?;
        Some((remote.as_str(), name))
    })
}

/// 上流より遅れているローカルブランチを更新する操作。遅れていなければ `None`。
///
/// 今のブランチにはプルする。ほかのブランチはチェックアウトせずに早送りするので、できないときは
/// `Err` で、理由を添えた項目の名前を返す。
fn update_operation(r: &Ref, snapshot: &Snapshot) -> Option<Result<Operation, &'static str>> {
    if r.kind() != RefKind::LocalBranch || r.behind() == 0 {
        return None;
    }
    if snapshot.head().branch() == Some(r.name()) {
        return Some(Ok(Operation::Pull));
    }
    if r.checked_out() {
        return Some(Err(tr!(
            "更新（別のワークツリーで使用中）",
            "Update (in use by another worktree)",
            "업데이트(다른 워크트리에서 사용 중)"
        )));
    }
    if r.ahead() > 0 {
        return Some(Err(tr!(
            "更新（上流と分岐しているため、チェックアウトしてプル）",
            "Update (diverged from upstream; check out and pull)",
            "업데이트(업스트림과 갈라져 체크아웃 후 풀 필요)"
        )));
    }
    let (remote, upstream) = remote_upstream(r, snapshot).or_else(|| {
        // 上流には、ローカルのブランチも選べる。
        let local = snapshot.local_branch(r.upstream()?)?;
        Some((".", local.name()))
    })?;
    Some(Ok(Operation::UpdateBranch {
        branch: r.name().to_owned(),
        remote: remote.to_owned(),
        upstream: upstream.to_owned(),
    }))
}

/// ローカルブランチをプッシュする操作。上流があればそのリモートへ、なければ既定のリモートへ送って上流にする。
fn push_operation(branch: &Ref, snapshot: &Snapshot) -> Option<Operation> {
    let upstream_remote = remote_upstream(branch, snapshot).map(|(remote, _)| remote.to_owned());
    let set_upstream = upstream_remote.is_none();
    let remote = upstream_remote.or_else(|| snapshot.default_remote().map(str::to_owned))?;
    Some(Operation::Push {
        branch: branch.name().to_owned(),
        remote,
        set_upstream,
    })
}

/// ブランチかタグをチェックアウトする操作。今いるブランチなら `None`。リモートブランチは、
/// 同じ名前のローカルブランチがあればそれに切り替え、なければ作って追う。
fn checkout_operation(r: &Ref, snapshot: &Snapshot) -> Option<Operation> {
    let name = r.name().to_owned();
    match r.kind() {
        RefKind::LocalBranch if snapshot.head().branch() == Some(r.name()) => None,
        RefKind::LocalBranch => Some(Operation::Checkout { branch: name }),
        RefKind::RemoteBranch => {
            let local = r.split_remote().map_or(r.name(), |(_, branch)| branch);
            Some(if snapshot.local_branch(local).is_some() {
                Operation::Checkout {
                    branch: local.to_owned(),
                }
            } else {
                Operation::CheckoutRemote {
                    remote_branch: name,
                    local: local.to_owned(),
                }
            })
        }
        // 同じ名前のブランチがあると、短い名前ではそちらが選ばれる。
        RefKind::Tag => Some(Operation::CheckoutRevision {
            rev: format!("refs/tags/{name}"),
        }),
    }
}

/// コミット `oid` をチェックアウトする操作。すでにそこにいれば `None`。
///
/// ブランチを離れずに済むよう、そのコミットを指すブランチが 1 つに決まればそれに切り替える。
fn commit_checkout_operation(loaded: &Loaded, oid: &str) -> Option<Operation> {
    let snapshot = loaded.snapshot();
    let head = snapshot.head();
    let is_head = head.oid() == Some(oid);
    if is_head && head.branch().is_some() {
        return None;
    }
    let of_kind = |kind| loaded.refs_at(oid).filter(move |r| r.kind() == kind);
    let locals: Vec<&Ref> = of_kind(RefKind::LocalBranch).collect();
    let mut branches: Vec<Operation> = if locals.is_empty() {
        of_kind(RefKind::RemoteBranch)
            .filter_map(|r| checkout_operation(r, snapshot))
            // 同じ名前のローカルブランチは、別のコミットを指している。
            .filter(|operation| matches!(operation, Operation::CheckoutRemote { .. }))
            .collect()
    } else {
        locals
            .into_iter()
            .filter_map(|r| checkout_operation(r, snapshot))
            .collect()
    };
    if branches.len() == 1 {
        return branches.pop();
    }
    (!is_head).then(|| Operation::CheckoutRevision {
        rev: oid.to_owned(),
    })
}

/// ダブルクリックなどで選んだブランチかタグをチェックアウトする。
pub fn check_out_ref(state: &Entity<GitState>, r: &Ref, window: &mut Window, cx: &mut App) {
    let loaded = state.read(cx).loaded().clone();
    if let Some(operation) = checkout_operation(r, loaded.snapshot()) {
        git_dialogs::check_out(state.clone(), operation, window, cx);
    }
}

/// ダブルクリックなどで選んだコミットをチェックアウトする。
pub fn check_out_commit(state: &Entity<GitState>, oid: &str, window: &mut Window, cx: &mut App) {
    let loaded = state.read(cx).loaded().clone();
    if let Some(operation) = commit_checkout_operation(&loaded, oid) {
        git_dialogs::check_out(state.clone(), operation, window, cx);
    }
}

/// GitHub のページ `url` を既定のブラウザで開く項目。
fn github_item(url: String) -> PopupMenuItem {
    PopupMenuItem::new(tr!("GitHub で開く", "Open on GitHub", "GitHub에서 열기"))
        .on_click(move |_, _, cx| cx.open_url(&url))
}

/// ブランチかタグの操作を `menu` に足す。
fn ref_actions(menu: PopupMenu, target: &Target, r: &Ref, snapshot: &Snapshot) -> PopupMenu {
    let current = snapshot.head().branch();
    let name = r.name().to_owned();
    let is_current = current == Some(r.name()) && r.kind() == RefKind::LocalBranch;
    let mut menu = menu;

    if let Some(operation) = checkout_operation(r, snapshot) {
        menu = menu.item(target.run(tr!("チェックアウト", "Check out", "체크아웃"), operation));
    }
    menu = match update_operation(r, snapshot) {
        Some(Ok(operation)) => menu.item(target.run(tr!("更新", "Update", "업데이트"), operation)),
        Some(Err(label)) => menu.item(PopupMenuItem::new(label).disabled(true)),
        None => menu,
    };
    menu = menu.item({
        let start = name.clone();
        target.open(
            tr_format!(
                "「{name}」から新しいブランチ…",
                "New branch from “{name}”…",
                "‘{name}’에서 새 브랜치…"
            ),
            move |state, window, cx| {
                git_dialogs::new_branch(state, start.clone(), window, cx);
            },
        )
    });
    if let Some(current) = current.filter(|_| !is_current) {
        menu = menu
            .item(target.run(
                tr_format!(
                    "「{name}」を「{current}」にマージ",
                    "Merge “{name}” into “{current}”",
                    "‘{name}’을(를) ‘{current}’에 병합"
                ),
                Operation::Merge { rev: name.clone() },
            ))
            .item(target.run(
                tr_format!(
                    "「{current}」を「{name}」にリベース",
                    "Rebase “{current}” onto “{name}”",
                    "‘{current}’을(를) ‘{name}’(으)로 리베이스"
                ),
                Operation::Rebase { onto: name.clone() },
            ));
    }
    if let Some(url) = snapshot.github_branch_url(r) {
        menu = menu.item(github_item(url));
    }

    kind_actions(menu, target, r, snapshot, is_current)
}

/// リモートブランチ `remote` と一緒に削除できるローカルブランチ。同じ名前でも、別のブランチを
/// 上流にしているものは対応するとみなさない。
fn deletable_local_branch<'a>(remote: &Ref, snapshot: &'a Snapshot) -> Option<&'a Ref> {
    let (_, name) = remote.split_remote()?;
    snapshot.local_branch(name).filter(|local| {
        !local.checked_out()
            && local
                .upstream()
                .is_none_or(|upstream| upstream == remote.name())
    })
}

/// ブランチ・タグの種類ごとの操作（プッシュ・名前の変更・削除）を `menu` に足す。
fn kind_actions(
    menu: PopupMenu,
    target: &Target,
    r: &Ref,
    snapshot: &Snapshot,
    is_current: bool,
) -> PopupMenu {
    let name = r.name().to_owned();
    let mut menu = menu;
    match r.kind() {
        RefKind::LocalBranch => {
            if let Some(operation) = push_operation(r, snapshot) {
                menu = menu.item(target.run(tr!("プッシュ", "Push", "푸시"), operation));
            }
            menu = menu.item({
                let from = name.clone();
                target.open(
                    tr!("名前を変更…", "Rename…", "이름 바꾸기…"),
                    move |state, window, cx| {
                        git_dialogs::rename_branch(state, from.clone(), window, cx);
                    },
                )
            });
            if !is_current {
                let operation = Operation::DeleteBranch {
                    name: name.clone(),
                    force: false,
                };
                menu = menu.separator().item(
                    target
                        .open(
                            tr!("削除", "Delete", "삭제"),
                            move |state, window, cx| {
                                let name = name.clone();
                                git_dialogs::confirm(
                                    state,
                                    move || delete_confirmation(&name),
                                    operation.clone(),
                                    window,
                                    cx,
                                );
                            },
                        )
                        .danger(),
                );
            }
        }
        RefKind::RemoteBranch => {
            if let Some((remote, branch)) = r.split_remote() {
                let remote = remote.to_owned();
                let branch = branch.to_owned();
                let local = deletable_local_branch(r, snapshot).map(|r| r.name().to_owned());
                menu = menu.separator().item(
                    target
                        .open(
                            tr!("リモートから削除", "Delete from remote", "원격에서 삭제"),
                            move |state, window, cx| {
                                git_dialogs::delete_remote_branch(
                                    state,
                                    remote.clone(),
                                    branch.clone(),
                                    local.clone(),
                                    window,
                                    cx,
                                );
                            },
                        )
                        .danger(),
                );
            }
        }
        RefKind::Tag => {}
    }
    menu
}

fn delete_confirmation(name: &str) -> Confirmation {
    Confirmation {
        title: tr_format!(
            "ブランチ「{name}」を削除しますか？",
            "Delete the branch “{name}”?",
            "브랜치 ‘{name}’을(를) 삭제하시겠습니까?"
        ),
        description: tr!(
            "マージされていないときは、もう一度確かめます。",
            "If it is not merged, you will be asked again.",
            "병합되지 않은 경우 다시 확인합니다."
        )
        .to_owned(),
        ok_label: tr!("削除", "Delete", "삭제"),
    }
}

/// ブランチかタグの右クリックメニュー。
pub fn ref_menu(menu: PopupMenu, state: &Entity<GitState>, r: &Ref, cx: &App) -> PopupMenu {
    let target = Target::new(state, cx);
    let loaded = state.read(cx).loaded().clone();
    ref_actions(menu, &target, r, loaded.snapshot())
}

/// コミットの右クリックメニュー。コミットを指すブランチがあれば、その操作をサブメニューに出す。
pub fn commit_menu(
    menu: PopupMenu,
    state: &Entity<GitState>,
    oid: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let target = Target::new(state, cx);
    let loaded = state.read(cx).loaded().clone();
    let has_branch = loaded.snapshot().head().branch().is_some();
    let rev = oid.to_owned();
    let mut menu = menu
        .item({
            let start = rev.clone();
            target
                .open(
                    tr!("新しいブランチ…", "New branch…", "새 브랜치…"),
                    move |state, window, cx| {
                        git_dialogs::new_branch(state, start.clone(), window, cx);
                    },
                )
                .icon(IconName::GitBranch)
        })
        .item({
            let rev = rev.clone();
            target
                .open(
                    tr!("新しいタグ…", "New tag…", "새 태그…"),
                    move |state, window, cx| {
                        git_dialogs::new_tag(state, rev.clone(), window, cx);
                    },
                )
                .icon(IconName::Tag)
        })
        .item(target.run(
            tr!(
                "リビジョンをチェックアウト",
                "Check out revision",
                "리비전 체크아웃"
            ),
            Operation::CheckoutRevision { rev: rev.clone() },
        ))
        .separator()
        .item(target.run(
            tr!("チェリーピック", "Cherry-pick", "체리픽"),
            Operation::CherryPick { rev: rev.clone() },
        ))
        .item(target.run(
            tr!("コミットを元に戻す", "Revert commit", "커밋 되돌리기"),
            Operation::Revert { rev: rev.clone() },
        ));
    if has_branch {
        let target = target.clone();
        let rev = rev.clone();
        menu = menu.submenu(
            tr!(
                "現在のブランチをここにリセット",
                "Reset current branch to here",
                "현재 브랜치를 여기로 재설정"
            ),
            window,
            cx,
            move |menu, _, _| reset_items(menu, &target, &rev),
        );
    }
    menu = menu.separator().item({
        let oid = rev.clone();
        PopupMenuItem::new(tr!("ハッシュをコピー", "Copy hash", "해시 복사"))
            .icon(IconName::Copy)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()));
            })
    });
    if let Some(url) = loaded.snapshot().github_commit_url(oid) {
        menu = menu.item(github_item(url).icon(IconName::ExternalLink));
    }

    let refs: Vec<Ref> = loaded.refs_at(oid).cloned().collect();
    if !refs.is_empty() {
        menu = menu.separator();
        for r in refs {
            let target = target.clone();
            let loaded = loaded.clone();
            let icon = match r.kind() {
                RefKind::Tag => IconName::Tag,
                RefKind::LocalBranch | RefKind::RemoteBranch => IconName::GitBranch,
            };
            menu = menu.submenu_with_icon(
                Some(icon.into()),
                r.name().to_owned(),
                window,
                cx,
                move |menu, _, _| ref_actions(menu, &target, &r, loaded.snapshot()),
            );
        }
    }
    menu
}

/// 現在のブランチを `rev` にリセットする項目。
fn reset_items(menu: PopupMenu, target: &Target, rev: &str) -> PopupMenu {
    [
        (
            ResetMode::Soft,
            tr!(
                "ソフト（変更をインデックスに残す）",
                "Soft (keep changes staged)",
                "소프트(변경 사항을 스테이지에 유지)"
            ),
        ),
        (
            ResetMode::Mixed,
            tr!(
                "混合（変更を作業ツリーに残す）",
                "Mixed (keep changes in working tree)",
                "혼합(변경 사항을 작업 트리에 유지)"
            ),
        ),
        (
            ResetMode::Hard,
            tr!(
                "ハード（変更を捨てる）…",
                "Hard (discard changes)…",
                "하드(변경 사항 버리기)…"
            ),
        ),
    ]
    .into_iter()
    .fold(menu, |menu, (mode, label)| {
        let rev = rev.to_owned();
        menu.item(target.open(label, move |state, window, cx| {
            git_dialogs::reset(state, &rev, mode, window, cx);
        }))
    })
}

/// ファイルツリーの右クリックメニューに足す、`paths`（リポジトリの最上位からの相対パスと、
/// ディレクトリか）の操作。変更のないものと無視しているものは対象にしない。
/// `compare` は、選んだ比較を開く。
pub fn file_items(
    menu: PopupMenu,
    state: &Entity<GitState>,
    paths: &[(String, bool)],
    compare: impl Fn(Comparison, &mut App) + Clone + 'static,
    cx: &App,
) -> PopupMenu {
    let target = Target::new(state, cx);
    let loaded = state.read(cx).loaded().clone();
    let changes = loaded.snapshot().changes();
    let targets: Vec<(&(String, bool), Stage)> = paths
        .iter()
        .filter_map(|entry| Some((entry, loaded.tree_status().get(&entry.0)?.stage())))
        .filter(|(_, stage)| *stage != Stage::Ignored)
        .collect();
    let paths_in = |stages: &[Stage]| -> Vec<String> {
        targets
            .iter()
            .filter(|(_, stage)| stages.contains(stage))
            .map(|((path, _), _)| path.clone())
            .collect()
    };
    let mut menu = menu;
    if let [(path, _)] = paths {
        for (label, revisions, file) in [
            (
                tr!(
                    "作業ツリーの変更を比較",
                    "Show unstaged diff",
                    "작업 트리 차이 보기"
                ),
                Revisions::Unstaged,
                changes.unstaged_file(path),
            ),
            (
                tr!(
                    "ステージ済みの変更を比較",
                    "Show staged diff",
                    "스테이지된 차이 보기"
                ),
                Revisions::Staged,
                changes.staged_file(path),
            ),
        ] {
            if let Some(file) = file {
                let comparison = Comparison::new(revisions, file.clone());
                let compare = compare.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .on_click(move |_, _, cx| compare(comparison.clone(), cx)),
                );
            }
        }
    }
    let conflicted = paths_in(&[Stage::Conflicted]);
    let stageable = paths_in(&[
        Stage::Partial,
        Stage::Unstaged,
        Stage::Untracked,
        Stage::Conflicted,
    ]);
    if !stageable.is_empty() {
        let label = stage_label(conflicted.len(), stageable.len());
        menu = menu.item(target.run(label, Operation::Stage { paths: stageable }));
    }
    let staged = paths_in(&[Stage::Staged, Stage::Partial]);
    if !staged.is_empty() {
        let paths = with_old_paths(staged, changes);
        menu = menu.item(target.run(
            tr!("アンステージ", "Unstage", "스테이지 해제"),
            Operation::Unstage { paths },
        ));
    }
    let discardable = paths_in(&[Stage::Unstaged, Stage::Partial]);
    if !discardable.is_empty() {
        menu = menu.item(discard_item(&target, discardable));
    }
    let untracked: Vec<(String, bool)> = targets
        .iter()
        .filter(|(_, stage)| *stage == Stage::Untracked)
        .map(|(entry, _)| (*entry).clone())
        .collect();
    if !untracked.is_empty() {
        menu = menu.item(target.open(
            tr!(
                ".gitignore に追加",
                "Add to .gitignore",
                ".gitignore에 추가"
            ),
            move |state, _, cx| {
                state.update(cx, |state, cx| state.ignore(untracked.clone(), cx));
            },
        ));
    }
    menu
}

/// 競合しているファイルをステージする項目の名前。
pub fn resolved_label() -> &'static str {
    tr!(
        "解決済みとしてステージ",
        "Stage as resolved",
        "해결됨으로 스테이지"
    )
}

/// `all` 件のうち `conflicted` 件が競合しているファイルを、ステージする項目の名前。
fn stage_label(conflicted: usize, all: usize) -> &'static str {
    if conflicted == 0 {
        tr!("ステージ", "Stage", "스테이지")
    } else if conflicted == all {
        resolved_label()
    } else {
        tr!(
            "ステージ（競合は解決済みにする）",
            "Stage (mark conflicts as resolved)",
            "스테이지(충돌은 해결됨으로 표시)"
        )
    }
}

/// 同じ見出しの下の `comparisons` を、ステージするかステージを取り消す。コミットの変更には何もしない。
pub fn toggle_staged(state: &Entity<GitState>, comparisons: &[Comparison], cx: &mut App) {
    let comparisons = without_partly_staged(comparisons, state, cx);
    if let Some(operation) = toggle_staged_operation(&comparisons) {
        state.update(cx, |state, cx| state.run(operation, cx));
    }
}

/// まとめてステージする `comparisons` のうち、一部だけをステージしたファイルを除いたもの。ほかの
/// ファイルと一緒に、選ばなかった残りまでコミットに入れないようにする。それだけを選んだときは、
/// 残りを入れるつもりなので除かない。
pub fn without_partly_staged(
    comparisons: &[Comparison],
    state: &Entity<GitState>,
    cx: &App,
) -> Vec<Comparison> {
    let changes = state.read(cx).loaded().snapshot().changes();
    let rest: Vec<Comparison> = comparisons
        .iter()
        .filter(|comparison| {
            *comparison.revisions() != Revisions::Unstaged
                || changes.staged_file(comparison.file().path()).is_none()
        })
        .cloned()
        .collect();
    if rest.is_empty() {
        comparisons.to_vec()
    } else {
        rest
    }
}

/// 競合しているファイルをステージすると解決済みになるので、ほかのファイルとまとめて選んだときは
/// 残す。
fn toggle_staged_operation(comparisons: &[Comparison]) -> Option<Operation> {
    let files = || comparisons.iter().map(Comparison::file);
    match comparisons.first()?.revisions() {
        Revisions::Unstaged => {
            let paths: Vec<String> = files()
                .filter(|file| comparisons.len() == 1 || file.kind() != ChangeKind::Unmerged)
                .map(|file| file.path().to_owned())
                .collect();
            (!paths.is_empty()).then_some(Operation::Stage { paths })
        }
        Revisions::Staged => Some(Operation::Unstage {
            // 名前の変更は、元のパスの削除も一緒に取り消す。
            paths: files()
                .flat_map(|file| [Some(file.path()), file.old_path()])
                .flatten()
                .map(str::to_owned)
                .collect(),
        }),
        Revisions::Commit { .. } => None,
    }
}

/// 変更の一覧の右クリックメニューに足す、コミットしていない変更 `comparison` の操作。
pub fn change_items(
    menu: PopupMenu,
    state: &Entity<GitState>,
    comparison: &Comparison,
    cx: &App,
) -> PopupMenu {
    let Some(operation) = toggle_staged_operation(std::slice::from_ref(comparison)) else {
        return menu;
    };
    let target = Target::new(state, cx);
    let file = comparison.file();
    let path = file.path().to_owned();
    let menu = menu.separator();
    if *comparison.revisions() == Revisions::Staged {
        return menu.item(target.run(tr!("アンステージ", "Unstage", "스테이지 해제"), operation));
    }
    match file.kind() {
        ChangeKind::Unmerged => menu.item(target.run(resolved_label(), operation)),
        ChangeKind::Untracked => {
            menu.item(target.run(tr!("ステージ", "Stage", "스테이지"), operation))
                .item(target.open(
                    tr!(
                        ".gitignore に追加",
                        "Add to .gitignore",
                        ".gitignore에 추가"
                    ),
                    move |state, _, cx| {
                        // 入れ子のリポジトリは `/` で終わる。
                        let is_dir = path.ends_with('/');
                        let path = path.trim_end_matches('/').to_owned();
                        state.update(cx, |state, cx| state.ignore(vec![(path, is_dir)], cx));
                    },
                ))
        }
        _ => menu
            .item(target.run(tr!("ステージ", "Stage", "스테이지"), operation))
            .item(discard_item(&target, vec![path])),
    }
}

/// 名前の変更は、元のパスの削除も一緒に取り消す。ディレクトリなら、中のファイルの分も。
fn with_old_paths(mut paths: Vec<String>, changes: &WorkingChanges) -> Vec<String> {
    let old: Vec<String> = changes
        .staged()
        .iter()
        .filter(|file| {
            paths.iter().any(|path| {
                file.path()
                    .strip_prefix(path.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        })
        .filter_map(|file| file.old_path().map(str::to_owned))
        .collect();
    paths.extend(old);
    paths
}

fn discard_confirmation(paths: &[String]) -> Confirmation {
    let title = if let [path] = paths {
        // 元に戻せないので、同じ名前のファイルと取り違えないようにパスで出す。
        tr_format!(
            "「{path}」の変更を破棄しますか？",
            "Discard changes to “{path}”?",
            "‘{path}’의 변경 사항을 버리시겠습니까?"
        )
    } else {
        let count = paths.len();
        tr_format!(
            "{count} 個の項目の変更を破棄しますか？",
            "Discard changes to {count} items?",
            "항목 {count}개의 변경 사항을 버리시겠습니까?"
        )
    };
    Confirmation {
        title,
        description: tr!(
            "ステージしていない変更は失われ、元に戻せません。ステージ済みの変更と、\
             追跡していないファイルは残ります。",
            "Unstaged changes will be lost and can't be recovered. Staged changes and \
             untracked files are kept.",
            "스테이지되지 않은 변경 사항은 사라지며 복구할 수 없습니다. 스테이지된 변경 사항과 \
             추적되지 않는 파일은 유지됩니다."
        )
        .to_owned(),
        ok_label: tr!("破棄", "Discard", "버리기"),
    }
}

fn discard_item(target: &Target, paths: Vec<String>) -> PopupMenuItem {
    target
        .open(
            tr!("変更を破棄…", "Discard changes…", "변경 사항 버리기…"),
            move |state, window, cx| {
                let operation = Operation::Discard {
                    paths: paths.clone(),
                };
                let paths = paths.clone();
                git_dialogs::confirm(
                    state,
                    move || discard_confirmation(&paths),
                    operation,
                    window,
                    cx,
                );
            },
        )
        .danger()
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::menu::ContextMenuExt as _;
    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Context, ElementId, Entity, InteractiveElement as _,
        IntoElement, MouseButton, ParentElement as _, Render, Styled as _, TestAppContext, Window,
        WindowOptions, div, point, px,
    };

    use super::{
        checkout_operation, commit_checkout_operation, deletable_local_branch, file_items,
        push_operation, ref_menu, toggle_staged_operation, update_operation,
    };
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{Comparison, Operation, Ref, RefKind, Repository, Revisions, Stage};
    use crate::git_state::{GitState, Loaded};

    #[test]
    fn push_sets_the_upstream_only_when_there_is_none() {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
        let dir = init();
        git(
            dir.path(),
            &["remote", "add", "upstream", remote.path().to_str().unwrap()],
        );
        let repo = Repository::discover(dir.path()).unwrap();

        let snapshot = repo.snapshot(10).unwrap();
        let main = snapshot.local_branch("main").unwrap();
        assert_eq!(
            push_operation(main, &snapshot),
            Some(Operation::Push {
                branch: "main".into(),
                remote: "upstream".into(),
                set_upstream: true,
            })
        );

        git(dir.path(), &["push", "-q", "-u", "upstream", "main"]);
        let snapshot = repo.snapshot(10).unwrap();
        let main = snapshot.local_branch("main").unwrap();
        assert_eq!(
            push_operation(main, &snapshot),
            Some(Operation::Push {
                branch: "main".into(),
                remote: "upstream".into(),
                set_upstream: false,
            })
        );
    }

    #[test]
    fn push_needs_a_remote() {
        let dir = init();
        let repo = Repository::discover(dir.path()).unwrap();
        let snapshot = repo.snapshot(10).unwrap();
        let main = snapshot.local_branch("main").unwrap();
        assert_eq!(push_operation(main, &snapshot), None);
    }

    /// `paths` の `file_items` を右クリックで出すだけのビュー。
    struct FileMenu {
        state: Entity<GitState>,
        paths: Vec<(String, bool)>,
    }

    impl Render for FileMenu {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let state = self.state.clone();
            let paths = self.paths.clone();
            div()
                .id("target")
                .size_full()
                .child("target")
                .context_menu(move |menu, _, cx| file_items(menu, &state, &paths, |_, _| {}, cx))
        }
    }

    const ALL: [&str; 6] = [
        "staged.txt",
        "partial.txt",
        "unstaged.txt",
        "untracked.txt",
        "ignored.log",
        "clean.txt",
    ];

    /// `ALL` の名前どおりの状態のファイルがあるリポジトリ。
    fn mixed_repo() -> tempfile::TempDir {
        let dir = init();
        let write = |file: &str, text: &str| std::fs::write(dir.path().join(file), text).unwrap();
        write(".gitignore", "*.log\n");
        git(dir.path(), &["add", ".gitignore"]);
        for file in ["staged.txt", "partial.txt", "unstaged.txt", "clean.txt"] {
            commit(dir.path(), file, file);
        }
        write("staged.txt", "staged\n");
        write("partial.txt", "staged\n");
        git(dir.path(), &["add", "staged.txt", "partial.txt"]);
        write("partial.txt", "work\n");
        write("unstaged.txt", "work\n");
        write("untracked.txt", "new\n");
        write("ignored.log", "log\n");
        dir
    }

    /// `paths` のメニューを開いたウィンドウ。
    async fn open_menu(
        cx: &mut TestAppContext,
        dir: &Path,
        paths: &[&str],
    ) -> (AnyWindowHandle, Entity<GitState>) {
        cx.update(gpui_kit::init);
        let repository = Repository::discover(dir).unwrap();
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();
        let paths = paths
            .iter()
            .map(|path| ((*path).to_owned(), false))
            .collect();
        let view = FileMenu {
            state: state.clone(),
            paths,
        };
        (open_context_menu(cx, view).await, state)
    }

    /// `view` を開いて右クリックし、メニューを出したウィンドウ。
    async fn open_context_menu(cx: &mut TestAppContext, view: impl Render) -> AnyWindowHandle {
        let (handle, _view) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| view))
            })
            .await
            .expect("open test window");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let position = point(px(10.), px(10.));
            window.pointer_down(position, MouseButton::Right, cx);
            window.pointer_up(position, MouseButton::Right, cx);
        })
        .unwrap();
        cx.run_until_parked();
        handle
    }

    fn labels(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Vec<String> {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (0..20_usize)
                .filter_map(|ix| {
                    let item = window.try_find(ElementId::from(ix))?;
                    item.label().map(str::to_owned)
                })
                .collect()
        })
        .unwrap()
    }

    fn click_label(cx: &mut TestAppContext, handle: AnyWindowHandle, label: &str) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let item = window.find_by_label(label).bounds().center();
            window.pointer_down(item, MouseButton::Left, cx);
            window.pointer_up(item, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// `ALL` のそれぞれの状態。
    fn stages(cx: &mut TestAppContext, state: &Entity<GitState>) -> Vec<Option<Stage>> {
        cx.read(|cx| {
            let status = state.read(cx).loaded().tree_status();
            ALL.iter()
                .map(|path| status.get(path).map(crate::git::PathStatus::stage))
                .collect()
        })
    }

    #[gpui_kit::test]
    async fn several_paths_offer_only_the_operations_that_some_of_them_allow(
        cx: &mut TestAppContext,
    ) {
        let dir = mixed_repo();
        let (handle, _state) = open_menu(cx, dir.path(), &ALL).await;

        // 比較は 1 つを選んだときだけ。
        assert_eq!(
            labels(cx, handle),
            [
                "ステージ",
                "アンステージ",
                "変更を破棄…",
                ".gitignore に追加"
            ]
        );
    }

    #[gpui_kit::test]
    async fn unchanged_and_ignored_paths_offer_nothing(cx: &mut TestAppContext) {
        let dir = mixed_repo();
        let (handle, _state) = open_menu(cx, dir.path(), &["clean.txt", "ignored.log"]).await;

        assert_eq!(labels(cx, handle), Vec::<String>::new());
    }

    #[gpui_kit::test]
    async fn staging_several_paths_stages_every_unstaged_and_untracked_one(
        cx: &mut TestAppContext,
    ) {
        let dir = mixed_repo();
        let (handle, state) = open_menu(cx, dir.path(), &ALL).await;

        click_label(cx, handle, "ステージ");

        let staged = Some(Stage::Staged);
        assert_eq!(
            stages(cx, &state),
            [staged, staged, staged, staged, Some(Stage::Ignored), None]
        );
    }

    #[gpui_kit::test]
    async fn unstaging_several_paths_unstages_only_the_staged_ones(cx: &mut TestAppContext) {
        let dir = mixed_repo();
        let (handle, state) = open_menu(cx, dir.path(), &ALL).await;

        click_label(cx, handle, "アンステージ");

        let unstaged = Some(Stage::Unstaged);
        assert_eq!(
            stages(cx, &state),
            [
                unstaged,
                unstaged,
                unstaged,
                Some(Stage::Untracked),
                Some(Stage::Ignored),
                None
            ]
        );
    }

    #[gpui_kit::test]
    async fn discarding_several_paths_asks_first_and_keeps_staged_and_untracked(
        cx: &mut TestAppContext,
    ) {
        let dir = mixed_repo();
        let (handle, state) = open_menu(cx, dir.path(), &ALL).await;
        let before = stages(cx, &state);

        click_label(cx, handle, "変更を破棄…");
        assert!(
            cx.update_window(handle, |_, window, cx| window.has_active_dialog(cx))
                .unwrap()
        );
        assert_eq!(stages(cx, &state), before);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("ok", cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(
            stages(cx, &state),
            [
                Some(Stage::Staged),
                Some(Stage::Staged),
                None,
                Some(Stage::Untracked),
                Some(Stage::Ignored),
                None
            ]
        );
    }

    #[gpui_kit::test]
    async fn ignoring_from_several_paths_adds_only_the_untracked_ones(cx: &mut TestAppContext) {
        let dir = mixed_repo();
        let (handle, _state) = open_menu(cx, dir.path(), &ALL).await;

        click_label(cx, handle, ".gitignore に追加");

        let ignore = std::fs::read_to_string(dir.path().join(".gitignore")).unwrap();
        assert_eq!(ignore, "*.log\n/untracked.txt\n");
    }

    /// `README.md` が競合し、追跡していないファイルもあるリポジトリ。
    fn conflicted_repo() -> tempfile::TempDir {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "other"]);
        commit(dir.path(), "README.md", "theirs");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "README.md", "ours");
        let repo = Repository::discover(dir.path()).unwrap();
        assert!(
            repo.run_operation(&Operation::Merge {
                rev: "other".into()
            })
            .is_err()
        );
        std::fs::write(dir.path().join("new.txt"), "new\n").unwrap();
        dir
    }

    #[gpui_kit::test]
    async fn the_stage_label_tells_that_conflicts_will_be_marked_resolved(cx: &mut TestAppContext) {
        let dir = conflicted_repo();

        let (handle, _state) = open_menu(cx, dir.path(), &["README.md", "new.txt"]).await;
        let mixed = labels(cx, handle);
        assert_eq!(mixed[0], "ステージ（競合は解決済みにする）");
        // 競合しているファイルの変更は、破棄できない。
        assert!(
            !mixed.iter().any(|label| label == "変更を破棄…"),
            "{mixed:?}"
        );

        let (handle, _state) = open_menu(cx, dir.path(), &["README.md"]).await;
        assert!(
            labels(cx, handle)
                .iter()
                .any(|label| label == "解決済みとしてステージ")
        );
    }

    /// `dir` を読み込んだ結果。
    fn loaded(cx: &mut TestAppContext, dir: &Path) -> Arc<Loaded> {
        let repository = Repository::discover(dir).unwrap();
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();
        cx.read(|cx| state.read(cx).loaded().clone())
    }

    fn rev(dir: &Path, name: &str) -> String {
        git(dir, &["rev-parse", name]).trim().to_owned()
    }

    fn find<'a>(loaded: &'a Loaded, kind: RefKind, name: &str) -> &'a Ref {
        loaded
            .snapshot()
            .refs()
            .iter()
            .find(|r| r.kind() == kind && r.name() == name)
            .expect("ref")
    }

    fn checkout(branch: &str) -> Operation {
        Operation::Checkout {
            branch: branch.into(),
        }
    }

    fn checkout_remote(remote_branch: &str, local: &str) -> Operation {
        Operation::CheckoutRemote {
            remote_branch: remote_branch.into(),
            local: local.into(),
        }
    }

    fn checkout_revision(rev: &str) -> Operation {
        Operation::CheckoutRevision { rev: rev.into() }
    }

    /// `main` の先頭を指す `refs/remotes/` の下のブランチを作る。
    fn remote_branch(dir: &Path, name: &str, start: &str) {
        git(dir, &["update-ref", &format!("refs/remotes/{name}"), start]);
    }

    #[gpui_kit::test]
    fn a_remote_branch_is_deleted_with_its_own_local_branch_only(cx: &mut TestAppContext) {
        let dir = init();
        let path = dir.path();
        for remote in ["origin", "fork"] {
            git(path, &["remote", "add", remote, "."]);
        }
        for name in ["main", "tracked", "untracked", "forked", "remote-only"] {
            remote_branch(path, &format!("origin/{name}"), "main");
        }
        remote_branch(path, "fork/forked", "main");
        for name in ["tracked", "untracked", "forked"] {
            git(path, &["branch", name]);
        }
        for (upstream, name) in [("origin/tracked", "tracked"), ("fork/forked", "forked")] {
            let upstream = format!("--set-upstream-to={upstream}");
            git(path, &["branch", "-q", &upstream, name]);
        }
        let loaded = loaded(cx, path);
        let local = |name| {
            let remote = find(&loaded, RefKind::RemoteBranch, name);
            deletable_local_branch(remote, loaded.snapshot()).map(Ref::name)
        };

        assert_eq!(local("origin/tracked"), Some("tracked"));
        assert_eq!(local("origin/untracked"), Some("untracked"));
        assert_eq!(local("origin/forked"), None);
        assert_eq!(local("fork/forked"), Some("forked"));
        assert_eq!(local("origin/remote-only"), None);
        // チェックアウト中。
        assert_eq!(local("origin/main"), None);
    }

    #[gpui_kit::test]
    fn checking_out_a_ref_switches_to_its_branch(cx: &mut TestAppContext) {
        let dir = init();
        git(dir.path(), &["branch", "topic"]);
        git(dir.path(), &["tag", "v1"]);
        remote_branch(dir.path(), "origin/topic", "main");
        remote_branch(dir.path(), "origin/feature/new", "main");
        let loaded = loaded(cx, dir.path());
        let operation =
            |kind, name| checkout_operation(find(&loaded, kind, name), loaded.snapshot());

        assert_eq!(operation(RefKind::LocalBranch, "main"), None);
        assert_eq!(
            operation(RefKind::LocalBranch, "topic"),
            Some(checkout("topic"))
        );
        assert_eq!(
            operation(RefKind::RemoteBranch, "origin/topic"),
            Some(checkout("topic"))
        );
        assert_eq!(
            operation(RefKind::RemoteBranch, "origin/feature/new"),
            Some(checkout_remote("origin/feature/new", "feature/new"))
        );
        assert_eq!(
            operation(RefKind::Tag, "v1"),
            Some(checkout_revision("refs/tags/v1"))
        );
    }

    #[gpui_kit::test]
    fn checking_out_the_head_commit_does_nothing(cx: &mut TestAppContext) {
        let dir = init();
        git(dir.path(), &["branch", "topic"]);
        let head = rev(dir.path(), "HEAD");

        assert_eq!(
            commit_checkout_operation(&loaded(cx, dir.path()), &head),
            None
        );

        // ブランチを離れていて、そのコミットを指すブランチもないとき。
        git(dir.path(), &["switch", "-q", "--detach"]);
        commit(dir.path(), "a.txt", "Detached");
        let head = rev(dir.path(), "HEAD");
        assert_eq!(
            commit_checkout_operation(&loaded(cx, dir.path()), &head),
            None
        );
    }

    #[gpui_kit::test]
    fn checking_out_a_commit_prefers_its_only_branch(cx: &mut TestAppContext) {
        let dir = init();
        let first = rev(dir.path(), "HEAD");
        git(dir.path(), &["branch", "topic"]);
        // 同じコミットのタグとリモートブランチは、数えない。
        git(dir.path(), &["tag", "v1"]);
        remote_branch(dir.path(), "origin/other", &first);
        commit(dir.path(), "a.txt", "Second");

        assert_eq!(
            commit_checkout_operation(&loaded(cx, dir.path()), &first),
            Some(checkout("topic"))
        );
    }

    #[gpui_kit::test]
    fn checking_out_a_commit_with_only_a_remote_branch_tracks_it(cx: &mut TestAppContext) {
        let dir = init();
        let first = rev(dir.path(), "HEAD");
        remote_branch(dir.path(), "origin/topic", &first);
        commit(dir.path(), "a.txt", "Second");

        assert_eq!(
            commit_checkout_operation(&loaded(cx, dir.path()), &first),
            Some(checkout_remote("origin/topic", "topic"))
        );
    }

    #[gpui_kit::test]
    fn checking_out_a_commit_without_one_clear_branch_leaves_the_branch(cx: &mut TestAppContext) {
        let dir = init();
        let plain = rev(dir.path(), "HEAD");
        commit(dir.path(), "a.txt", "Two locals");
        let locals = rev(dir.path(), "HEAD");
        git(dir.path(), &["branch", "one"]);
        git(dir.path(), &["branch", "two"]);
        commit(dir.path(), "b.txt", "Two remotes");
        let remotes = rev(dir.path(), "HEAD");
        remote_branch(dir.path(), "origin/x", &remotes);
        remote_branch(dir.path(), "origin/y", &remotes);
        commit(dir.path(), "c.txt", "Outdated local");
        // 同じ名前のローカルブランチ `one` は、別のコミットを指している。
        let diverged = rev(dir.path(), "HEAD");
        remote_branch(dir.path(), "origin/one", &diverged);
        commit(dir.path(), "d.txt", "Head");
        let loaded = loaded(cx, dir.path());

        for oid in [plain, locals, remotes, diverged] {
            assert_eq!(
                commit_checkout_operation(&loaded, &oid),
                Some(checkout_revision(&oid))
            );
        }
    }

    #[gpui_kit::test]
    fn the_current_branch_stays_current_when_a_tag_shares_its_name(cx: &mut TestAppContext) {
        let dir = init();
        git(dir.path(), &["tag", "main"]);
        let loaded = loaded(cx, dir.path());

        let main = find(&loaded, RefKind::LocalBranch, "main");

        assert_eq!(loaded.snapshot().head().branch(), Some("main"));
        assert_eq!(checkout_operation(main, loaded.snapshot()), None);
    }

    #[gpui_kit::test]
    fn checking_out_a_tag_goes_to_the_tag_even_if_a_branch_shares_its_name(
        cx: &mut TestAppContext,
    ) {
        let dir = init();
        git(dir.path(), &["tag", "same"]);
        let tagged = rev(dir.path(), "HEAD");
        git(dir.path(), &["switch", "-q", "-c", "same"]);
        commit(dir.path(), "a.txt", "On the branch");
        git(dir.path(), &["switch", "-q", "main"]);
        let loaded = loaded(cx, dir.path());

        let tag = find(&loaded, RefKind::Tag, "same");
        let operation = checkout_operation(tag, loaded.snapshot()).expect("operation");
        let repository = Repository::discover(dir.path()).unwrap();
        repository.run_operation(&operation).unwrap();

        assert_eq!(rev(dir.path(), "HEAD"), tagged);
    }

    /// ローカルブランチ `branch` の `ref_menu` を右クリックで出すだけのビュー。
    struct BranchMenu {
        state: Entity<GitState>,
        branch: &'static str,
    }

    impl Render for BranchMenu {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let state = self.state.clone();
            let branch = self.branch;
            div()
                .id("target")
                .size_full()
                .child("target")
                .context_menu(move |menu, _, cx| {
                    let loaded = state.read(cx).loaded().clone();
                    let r = find(&loaded, RefKind::LocalBranch, branch);
                    ref_menu(menu, &state, r, cx)
                })
        }
    }

    /// `name` の上流を `upstream` にする。
    fn track(dir: &Path, name: &str, upstream: &str) {
        let upstream = format!("--set-upstream-to={upstream}");
        git(dir, &["branch", "-q", &upstream, name]);
    }

    fn update(branch: &str, remote: &str, upstream: &str) -> Operation {
        Operation::UpdateBranch {
            branch: branch.into(),
            remote: remote.into(),
            upstream: upstream.into(),
        }
    }

    #[gpui_kit::test]
    fn updating_is_offered_only_for_local_branches_behind_their_upstream(cx: &mut TestAppContext) {
        let dir = init();
        let path = dir.path();
        let work = tempfile::tempdir().unwrap();
        let work = work.path().join("work");
        git(path, &["remote", "add", "origin", "."]);
        git(path, &["switch", "-q", "-c", "next"]);
        commit(path, "a.txt", "Next");
        git(path, &["switch", "-q", "main"]);
        for name in ["other", "diverged", "in-use", "renamed", "on-local"] {
            git(path, &["branch", name]);
        }
        git(path, &["branch", "even", "next"]);
        git(path, &["switch", "-q", "diverged"]);
        commit(path, "b.txt", "Only here");
        git(path, &["switch", "-q", "main"]);
        for (name, upstream) in [
            ("main", "main"),
            ("other", "other"),
            ("diverged", "diverged"),
            ("in-use", "in-use"),
            ("even", "even"),
            ("renamed", "feature/elsewhere"),
        ] {
            remote_branch(path, &format!("origin/{upstream}"), "next");
            track(path, name, &format!("origin/{upstream}"));
        }
        track(path, "on-local", "next");
        git(
            path,
            &["worktree", "add", "-q", work.to_str().unwrap(), "in-use"],
        );
        let loaded = loaded(cx, path);
        let operation = |kind, name| update_operation(find(&loaded, kind, name), loaded.snapshot());
        let local = |name| operation(RefKind::LocalBranch, name);

        assert_eq!(local("main"), Some(Ok(Operation::Pull)));
        assert_eq!(local("other"), Some(Ok(update("other", "origin", "other"))));
        assert_eq!(
            local("renamed"),
            Some(Ok(update("renamed", "origin", "feature/elsewhere")))
        );
        assert_eq!(local("on-local"), Some(Ok(update("on-local", ".", "next"))));
        assert_eq!(
            local("diverged"),
            Some(Err(
                "更新（上流と分岐しているため、チェックアウトしてプル）"
            ))
        );
        assert_eq!(
            local("in-use"),
            Some(Err("更新（別のワークツリーで使用中）"))
        );
        assert_eq!(local("even"), None);
        assert_eq!(local("next"), None);
        assert_eq!(operation(RefKind::RemoteBranch, "origin/other"), None);
    }

    #[gpui_kit::test]
    async fn choosing_update_in_the_menu_advances_the_branch_to_its_upstream(
        cx: &mut TestAppContext,
    ) {
        let dir = init();
        let path = dir.path();
        git(path, &["branch", "topic"]);
        commit(path, "a.txt", "Second");
        track(path, "topic", "main");
        cx.update(gpui_kit::init);
        let repository = Repository::discover(path).unwrap();
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();
        let menu = |branch| BranchMenu {
            state: state.clone(),
            branch,
        };

        // 遅れのないブランチには出ない。
        let handle = open_context_menu(cx, menu("main")).await;
        let items = labels(cx, handle);
        assert!(
            items.iter().any(|label| label.contains("新しいブランチ")),
            "{items:?}"
        );
        assert!(
            !items.iter().any(|label| label.starts_with("更新")),
            "{items:?}"
        );

        let handle = open_context_menu(cx, menu("topic")).await;
        click_label(cx, handle, "更新");

        assert_eq!(rev(path, "topic"), rev(path, "main"));
    }

    /// 同じ見出しの下の比較。
    fn working(dir: &Path, revisions: &Revisions) -> Vec<Comparison> {
        let repository = Repository::discover(dir).unwrap();
        let changes = repository.changes().unwrap();
        let files = match revisions {
            Revisions::Staged => changes.staged(),
            Revisions::Unstaged => changes.unstaged(),
            Revisions::Commit { .. } => panic!("not a working change"),
        };
        files
            .iter()
            .map(|file| Comparison::new(revisions.clone(), file.clone()))
            .collect()
    }

    fn paths_of(operation: Option<Operation>) -> (&'static str, Vec<String>) {
        let (label, mut paths) = match operation {
            Some(Operation::Stage { paths }) => ("stage", paths),
            Some(Operation::Unstage { paths }) => ("unstage", paths),
            other => panic!("unexpected operation: {other:?}"),
        };
        paths.sort();
        (label, paths)
    }

    #[test]
    fn toggling_one_conflicted_file_stages_it_but_toggling_many_leaves_conflicts() {
        let dir = conflicted_repo();
        let all = working(dir.path(), &Revisions::Unstaged);
        let conflicted: Vec<Comparison> = all
            .iter()
            .filter(|comparison| comparison.file().path() == "README.md")
            .cloned()
            .collect();

        assert_eq!(
            paths_of(toggle_staged_operation(&conflicted)),
            ("stage", vec!["README.md".to_owned()])
        );
        assert_eq!(
            paths_of(toggle_staged_operation(&all)),
            ("stage", vec!["new.txt".to_owned()])
        );
    }

    #[test]
    fn toggling_a_staged_rename_unstages_both_paths() {
        let dir = init();
        git(dir.path(), &["mv", "README.md", "NEW.md"]);

        let operation = toggle_staged_operation(&working(dir.path(), &Revisions::Staged));

        assert_eq!(
            paths_of(operation),
            ("unstage", vec!["NEW.md".to_owned(), "README.md".to_owned()])
        );
    }

    #[test]
    fn toggling_the_changes_of_a_commit_or_nothing_does_nothing() {
        let dir = init();
        let repository = Repository::discover(dir.path()).unwrap();
        let oid = rev(dir.path(), "HEAD");
        let details = repository.commit_details(&oid).unwrap();
        let revisions = Revisions::Commit { oid, parent: None };
        let comparison = Comparison::new(revisions, details.changes()[0].clone());

        assert_eq!(toggle_staged_operation(&[comparison]), None);
        assert_eq!(toggle_staged_operation(&[]), None);
    }
}

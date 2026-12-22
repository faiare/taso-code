//! Git の操作を並べたメニュー。タイトルバーのブランチのメニューと、
//! Git のツールウィンドウの右クリックメニューが同じ項目を使う。

use std::fmt::Write as _;

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{App, ClipboardItem, Context, Entity, Window};

use crate::file_ops::describe_paths;
use crate::git::{
    Comparison, Operation, Ref, RefKind, ResetMode, Revisions, Snapshot, Stage, WorkingChanges,
};
use crate::git_dialogs;
use crate::git_state::GitState;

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
                .run("プル", Operation::Pull)
                .icon(IconName::ArrowDown)
                .disabled(target.busy || current.is_none()),
        )
        .item(push_current(&target, snapshot).icon(IconName::ArrowUp))
        .item(
            target
                .run("フェッチ", Operation::Fetch)
                .icon(IconName::RefreshCw)
                .disabled(target.busy || snapshot.remotes().is_empty()),
        )
        .item({
            let start = current.clone().or(head.clone()).unwrap_or_default();
            target
                .open("新しいブランチ…", move |state, window, cx| {
                    git_dialogs::new_branch(state, start.clone(), window, cx);
                })
                .icon(IconName::Plus)
                .disabled(target.busy || head.is_none())
        });

    for (kind, heading) in [
        (RefKind::LocalBranch, "ローカル"),
        (RefKind::RemoteBranch, "リモート"),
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

/// 今のブランチをプッシュする項目。
fn push_current(target: &Target, snapshot: &Snapshot) -> PopupMenuItem {
    let branch = snapshot
        .head()
        .branch()
        .and_then(|name| snapshot.local_branch(name));
    match branch.and_then(|branch| push_operation(branch, snapshot)) {
        Some(operation) => target.run("プッシュ", operation),
        None => PopupMenuItem::new("プッシュ").disabled(true),
    }
}

/// ローカルブランチをプッシュする操作。上流があればそのリモートへ、なければ既定のリモートへ送って上流にする。
fn push_operation(branch: &Ref, snapshot: &Snapshot) -> Option<Operation> {
    let upstream_remote = branch.upstream().and_then(|upstream| {
        snapshot
            .remotes()
            .iter()
            .find(|remote| upstream.starts_with(&format!("{remote}/")))
            .cloned()
    });
    let set_upstream = upstream_remote.is_none();
    let remote = upstream_remote.or_else(|| snapshot.default_remote().map(str::to_owned))?;
    Some(Operation::Push {
        branch: branch.name().to_owned(),
        remote,
        set_upstream,
    })
}

/// ブランチかタグの操作を `menu` に足す。
fn ref_actions(menu: PopupMenu, target: &Target, r: &Ref, snapshot: &Snapshot) -> PopupMenu {
    let current = snapshot.head().branch();
    let name = r.name().to_owned();
    let is_current = current == Some(r.name()) && r.kind() == RefKind::LocalBranch;
    let mut menu = menu;

    // チェックアウト
    if !is_current {
        let operation = match r.kind() {
            RefKind::LocalBranch => Operation::Checkout {
                branch: name.clone(),
            },
            RefKind::RemoteBranch => {
                let local = r.split_remote().map_or(r.name(), |(_, branch)| branch);
                if snapshot.local_branch(local).is_some() {
                    Operation::Checkout {
                        branch: local.to_owned(),
                    }
                } else {
                    Operation::CheckoutRemote {
                        remote_branch: name.clone(),
                        local: local.to_owned(),
                    }
                }
            }
            RefKind::Tag => Operation::CheckoutRevision { rev: name.clone() },
        };
        menu = menu.item(target.run("チェックアウト", operation));
    }
    menu = menu.item({
        let start = name.clone();
        target.open(
            format!("「{name}」から新しいブランチ…"),
            move |state, window, cx| {
                git_dialogs::new_branch(state, start.clone(), window, cx);
            },
        )
    });
    if let Some(current) = current.filter(|_| !is_current) {
        menu = menu
            .item(target.run(
                format!("「{name}」を「{current}」にマージ"),
                Operation::Merge { rev: name.clone() },
            ))
            .item(target.run(
                format!("「{current}」を「{name}」にリベース"),
                Operation::Rebase { onto: name.clone() },
            ));
    }

    kind_actions(menu, target, r, snapshot, is_current)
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
                menu = menu.item(target.run("プッシュ", operation));
            }
            menu = menu.item({
                let from = name.clone();
                target.open("名前を変更…", move |state, window, cx| {
                    git_dialogs::rename_branch(state, from.clone(), window, cx);
                })
            });
            if !is_current {
                let operation = Operation::DeleteBranch {
                    name: name.clone(),
                    force: false,
                };
                menu = menu.separator().item(
                    target
                        .open("削除", move |state, window, cx| {
                            git_dialogs::confirm(
                                state,
                                format!("ブランチ「{name}」を削除しますか？"),
                                "マージしていないコミットがあるときは削除しません。",
                                "削除",
                                operation.clone(),
                                window,
                                cx,
                            );
                        })
                        .danger(),
                );
            }
        }
        RefKind::RemoteBranch => {
            if let Some((remote, branch)) = r.split_remote() {
                let operation = Operation::DeleteRemoteBranch {
                    remote: remote.to_owned(),
                    name: branch.to_owned(),
                };
                menu = menu.separator().item(
                    target
                        .open("リモートから削除", move |state, window, cx| {
                            git_dialogs::confirm(
                                state,
                                format!("リモートのブランチ「{name}」を削除しますか？"),
                                "ほかの人もこのブランチを使えなくなります。",
                                "削除",
                                operation.clone(),
                                window,
                                cx,
                            );
                        })
                        .danger(),
                );
            }
        }
        RefKind::Tag => {}
    }
    menu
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
                .open("新しいブランチ…", move |state, window, cx| {
                    git_dialogs::new_branch(state, start.clone(), window, cx);
                })
                .icon(IconName::GitBranch)
        })
        .item({
            let rev = rev.clone();
            target
                .open("新しいタグ…", move |state, window, cx| {
                    git_dialogs::new_tag(state, rev.clone(), window, cx);
                })
                .icon(IconName::Tag)
        })
        .item(target.run(
            "リビジョンをチェックアウト",
            Operation::CheckoutRevision { rev: rev.clone() },
        ))
        .separator()
        .item(target.run("チェリーピック", Operation::CherryPick { rev: rev.clone() }))
        .item(target.run("コミットを元に戻す", Operation::Revert { rev: rev.clone() }));
    if has_branch {
        let target = target.clone();
        let rev = rev.clone();
        menu = menu.submenu(
            "現在のブランチをここにリセット",
            window,
            cx,
            move |menu, _, _| {
                [
                    (ResetMode::Soft, "ソフト（変更をインデックスに残す）"),
                    (ResetMode::Mixed, "混合（変更を作業ツリーに残す）"),
                    (ResetMode::Hard, "ハード（変更を捨てる）…"),
                ]
                .into_iter()
                .fold(menu, |menu, (mode, label)| {
                    let rev = rev.clone();
                    menu.item(target.open(label, move |state, window, cx| {
                        git_dialogs::reset(state, &rev, mode, window, cx);
                    }))
                })
            },
        );
    }
    menu = menu.separator().item({
        let oid = rev.clone();
        PopupMenuItem::new("ハッシュをコピー")
            .icon(IconName::Copy)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()));
            })
    });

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
                "作業ツリーの変更を比較",
                Revisions::Unstaged,
                changes.unstaged_file(path),
            ),
            (
                "ステージ済みの変更を比較",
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
        let label = if conflicted.is_empty() {
            "ステージ"
        } else if conflicted.len() == stageable.len() {
            "解決済みとしてステージ"
        } else {
            "ステージ（競合は解決済みにする）"
        };
        menu = menu.item(target.run(label, Operation::Stage { paths: stageable }));
    }
    let staged = paths_in(&[Stage::Staged, Stage::Partial]);
    if !staged.is_empty() {
        let paths = with_old_paths(staged, changes);
        menu = menu.item(target.run("アンステージ", Operation::Unstage { paths }));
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
        menu = menu.item(target.open(".gitignore に追加", move |state, _, cx| {
            state.update(cx, |state, cx| state.ignore(untracked.clone(), cx));
        }));
    }
    menu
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

fn discard_item(target: &Target, paths: Vec<String>) -> PopupMenuItem {
    target
        .open("変更を破棄…", move |state, window, cx| {
            git_dialogs::confirm(
                state,
                match &paths[..] {
                    // 元に戻せないので、同じ名前のファイルと取り違えないようにパスで出す。
                    [path] => format!("「{path}」の変更を破棄しますか？"),
                    _ => format!("{}の変更を破棄しますか？", describe_paths(&paths)),
                },
                "ステージしていない変更は失われ、元に戻せません。ステージ済みの変更と、\
                 追跡していないファイルは残ります。",
                "破棄",
                Operation::Discard {
                    paths: paths.clone(),
                },
                window,
                cx,
            );
        })
        .danger()
}

#[cfg(test)]
mod tests {
    use super::push_operation;
    use crate::git::test_repo::{git, init};
    use crate::git::{Operation, Repository};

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
}

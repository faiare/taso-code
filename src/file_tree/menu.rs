//! ファイルツリーの右クリックメニュー。選んでいる行に効く。

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, App, Context, Entity, Window};

use super::actions::{
    CollapseAll, Copy, CopyPath, CopyRelativePath, Cut, Duplicate, Exclude, Include, MoveToTrash,
    NewDirectory, NewFile, OpenInTerminal, OpenWithSystem, Paste, Reload, Rename,
    RevealInFileManager, Undo, can_paste,
};
use super::{FileTree, FileTreeEvent, ToggleSelected};
use crate::git::{ChangedFile, HistoryTarget, PathStatus, Stage};
use crate::git_menus;
use crate::git_state::GitState;

pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Finder で表示"
} else {
    "ファイルマネージャーで表示"
};

fn item(label: &'static str, action: impl Action) -> PopupMenuItem {
    PopupMenuItem::new(label).action(Box::new(action))
}

pub fn build(
    menu: PopupMenu,
    tree: &Entity<FileTree>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let this = tree.read(cx);
    let Some(row) = this.rows.selected().and_then(|ix| this.rows.row(ix)) else {
        return menu;
    };
    let is_dir = row.dir_state().is_some();
    let is_root = row.path() == Some(&this.root);
    let many = this.rows.has_multiple_selected();
    let undo = this.undo.next_undo().map(|step| step.label().to_owned());
    let mut menu = menu.action_context(this.focus_handle.clone());
    if many {
        return many_menu(menu, undo, tree, window, cx);
    }
    if !is_dir {
        menu = menu.item(item("開く", ToggleSelected));
    }
    menu = menu
        .item(item("新しいファイル…", NewFile))
        .item(item("新しいディレクトリ…", NewDirectory))
        .separator();
    if !is_root {
        menu = menu.item(item("切り取り", Cut)).item(item("コピー", Copy));
    }
    menu = menu.item(item("貼り付け", Paste).disabled(!can_paste(cx)));
    if !is_root {
        menu = menu
            .item(item("複製", Duplicate))
            .item(item("名前を変更…", Rename))
            .item(item("ゴミ箱に移す…", MoveToTrash).danger());
    }
    menu = undo_item(menu, undo);
    menu = menu.separator().item(item("パスをコピー", CopyPath));
    if !is_root {
        menu = menu.item(item("相対パスをコピー", CopyRelativePath));
    }
    menu = git_submenu(menu, tree, window, cx);
    menu = menu
        .separator()
        .item(item(REVEAL_LABEL, RevealInFileManager));
    if !is_dir {
        menu = menu.item(item("既定のアプリで開く", OpenWithSystem));
    }
    menu = menu.item(item("ターミナルで開く", OpenInTerminal));
    if is_dir {
        menu = exclusion_items(menu, tree, cx).submenu("ツリー", window, cx, |menu, _, _| {
            menu.item(item("すべて折りたたむ", CollapseAll))
                .item(item("ディスクから読み直す", Reload))
        });
    }
    menu
}

/// 選んでいるディレクトリを、検索などの対象から外すか、戻す項目。
fn exclusion_items(menu: PopupMenu, tree: &Entity<FileTree>, cx: &App) -> PopupMenu {
    let (exclude, include) = tree.read(cx).exclusion_targets(cx);
    let mut menu = menu;
    if !exclude.is_empty() {
        menu = menu.item(item("除外する", Exclude));
    }
    if !include.is_empty() {
        menu = menu.item(item("除外を解除", Include));
    }
    menu
}

/// 複数を選んでいるときのメニュー。1 つを対象にする操作は出さない。
fn many_menu(
    menu: PopupMenu,
    undo: Option<String>,
    tree: &Entity<FileTree>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let has_file = tree
        .read(cx)
        .rows
        .selected_rows()
        .any(|row| row.dir_state().is_none());
    let mut menu = menu;
    if has_file {
        menu = menu.item(item("開く", ToggleSelected)).separator();
    }
    menu = menu
        .item(item("切り取り", Cut))
        .item(item("コピー", Copy))
        .item(item("複製", Duplicate))
        .item(item("ゴミ箱に移す…", MoveToTrash).danger());
    menu = undo_item(menu, undo)
        .separator()
        .item(item("パスをコピー", CopyPath))
        .item(item("相対パスをコピー", CopyRelativePath));
    menu = exclusion_items(menu, tree, cx);
    git_submenu(menu, tree, window, cx)
}

fn undo_item(menu: PopupMenu, undo: Option<String>) -> PopupMenu {
    match undo {
        Some(label) => {
            menu.item(PopupMenuItem::new(format!("{label}を取り消す")).action(Box::new(Undo)))
        }
        None => menu,
    }
}

/// Git の操作のサブメニュー。Git を使っていないか、できることがなければ何も足さない。
fn git_submenu(
    menu: PopupMenu,
    tree: &Entity<FileTree>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let this = tree.read(cx);
    let Some(git) = &this.git else { return menu };
    let state = git.state.clone();
    let entries = this.selected_entries();
    let paths: Vec<(String, bool)> = {
        let repository = state.read(cx).repository();
        entries
            .iter()
            .filter_map(|path| {
                let is_dir = this
                    .rows
                    .position(path)
                    .and_then(|ix| this.rows.row(ix)?.dir_state())
                    .is_some();
                Some((repository.repo_path(path)?, is_dir))
            })
            .collect()
    };
    let changed = entries.iter().any(|path| {
        this.git_status(path, cx)
            .is_some_and(|status| status.stage() != Stage::Ignored)
    });
    let history = match &paths[..] {
        [(path, is_dir)] => history_target(&state, path, *is_dir, cx),
        _ => None,
    };
    if !changed && history.is_none() {
        return menu;
    }
    let tree = tree.downgrade();
    menu.separator()
        .submenu("Git", window, cx, move |menu, _, cx| {
            let compare_tree = tree.clone();
            let mut menu = menu;
            if let Some(target) = history.clone() {
                let tree = tree.clone();
                menu = menu.item(PopupMenuItem::new("履歴を表示").on_click(move |_, _, cx| {
                    let event = FileTreeEvent::ShowHistory(target.clone());
                    tree.update(cx, |_, cx| cx.emit(event)).ok();
                }));
            }
            git_menus::file_items(
                menu,
                &state,
                &paths,
                move |comparison, cx| {
                    compare_tree
                        .update(cx, |_, cx| cx.emit(FileTreeEvent::Compare(comparison)))
                        .ok();
                },
                cx,
            )
        })
}

/// `path` の履歴として調べるもの。まだコミットにないものと無視しているものなら `None`。
fn history_target(
    state: &Entity<GitState>,
    path: &str,
    is_dir: bool,
    cx: &App,
) -> Option<HistoryTarget> {
    let loaded = state.read(cx).loaded();
    match loaded.tree_status().get(path).map(PathStatus::stage) {
        Some(Stage::Ignored) => return None,
        // ディレクトリは、中に追跡していないファイルが 1 つでもあればこの状態になる。
        Some(Stage::Untracked) if !is_dir => return None,
        _ => {}
    }
    // ステージした名前の変更は、まだコミットにない。元の名前で調べる。
    let committed = loaded
        .snapshot()
        .changes()
        .staged_file(path)
        .and_then(ChangedFile::old_path)
        .unwrap_or(path);
    Some(HistoryTarget::new(committed, is_dir))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, TestAppContext};

    use super::history_target;
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{HistoryTarget, Repository};
    use crate::git_state::GitState;

    #[gpui_kit::test]
    fn history_is_offered_only_for_what_a_commit_can_have(cx: &mut TestAppContext) {
        let dir = init();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        commit(dir.path(), "d/a.txt", "Add a");
        commit(dir.path(), "old.txt", "Add old");
        git(dir.path(), &["mv", "old.txt", "new.txt"]);
        std::fs::write(dir.path().join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(dir.path().join("a.log"), "").unwrap();
        std::fs::write(dir.path().join("untracked.txt"), "").unwrap();
        std::fs::write(dir.path().join("d/untracked.txt"), "").unwrap();
        let repository = Repository::discover(dir.path()).unwrap();
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();

        cx.update(|cx| {
            let target = |path, is_dir| history_target(&state, path, is_dir, cx);
            assert_eq!(
                target("README.md", false),
                Some(HistoryTarget::new("README.md", false))
            );
            // 追跡していないファイルを含んでも、ディレクトリには履歴がありうる。
            assert_eq!(target("d", true), Some(HistoryTarget::new("d", true)));
            // ステージした名前の変更は、元の名前で調べる。
            assert_eq!(
                target("new.txt", false),
                Some(HistoryTarget::new("old.txt", false))
            );
            assert_eq!(target("untracked.txt", false), None);
            assert_eq!(target("a.log", false), None);
        });
    }
}

//! ファイルツリーの右クリックメニュー。選んでいる行に効く。

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, Context, Entity, Window};

use super::actions::{
    CollapseAll, Copy, CopyPath, CopyRelativePath, Cut, Duplicate, MoveToTrash, NewDirectory,
    NewFile, OpenInTerminal, OpenWithSystem, Paste, Reload, Rename, RevealInFileManager, can_paste,
};
use super::{FileTree, FileTreeEvent, ToggleSelected};
use crate::git::Stage;
use crate::git_menus;

const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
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
    let mut menu = menu.action_context(this.focus_handle.clone());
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
        menu = menu
            .separator()
            .item(item("すべて折りたたむ", CollapseAll))
            .item(item("ディスクから読み直す", Reload));
    }
    menu
}

/// Git の操作のサブメニュー。変更がないか、Git を使っていなければ何も足さない。
fn git_submenu(
    menu: PopupMenu,
    tree: &Entity<FileTree>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let this = tree.read(cx);
    let (Some(git), Some(path)) = (&this.git, this.selected_path()) else {
        return menu;
    };
    let changed = this
        .git_status(path, cx)
        .is_some_and(|status| status.stage() != Stage::Ignored);
    let Some(repo_path) = git.state.read(cx).repository().repo_path(path) else {
        return menu;
    };
    if !changed {
        return menu;
    }
    let state = git.state.clone();
    let is_dir = this
        .rows
        .selected()
        .and_then(|ix| this.rows.row(ix)?.dir_state())
        .is_some();
    let tree = tree.downgrade();
    menu.separator()
        .submenu("Git", window, cx, move |menu, _, cx| {
            let tree = tree.clone();
            git_menus::file_items(
                menu,
                &state,
                &repo_path,
                is_dir,
                move |comparison, cx| {
                    tree.update(cx, |_, cx| cx.emit(FileTreeEvent::Compare(comparison)))
                        .ok();
                },
                cx,
            )
        })
}

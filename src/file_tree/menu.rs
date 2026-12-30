//! ファイルツリーの右クリックメニュー。選んでいる行に効く。

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, App, Context, Entity, Window};

use super::actions::{
    CollapseAll, Copy, CopyPath, CopyRelativePath, Cut, Duplicate, Exclude, FindInDirectory,
    Include, MergeRow, MoveToTrash, NewDirectory, NewFile, OpenInTerminal, OpenWithSystem, Paste,
    Reload, Rename, RevealInFileManager, SplitRow, Undo, can_paste,
};
use super::{FileTree, FileTreeEvent, ToggleSelected};
use crate::file_ops::{OperationLabel, display_name};
use crate::git::{ChangedFile, HistoryTarget, PathStatus, Repository, Stage};
use crate::git_menus;
use crate::git_state::GitState;
use crate::localization::{tr, tr_format};
use crate::workbench::local_history::ShowLocalHistory;

pub fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        tr!("Finder で表示", "Reveal in Finder", "Finder에서 보기")
    } else {
        tr!(
            "ファイルマネージャーで表示",
            "Show in file manager",
            "파일 관리자에서 보기"
        )
    }
}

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
    let undo = this.undo.next_undo().map(|step| step.label().clone());
    let mut menu = menu.action_context(this.focus_handle.clone());
    if many {
        return many_menu(menu, undo, tree, window, cx);
    }
    if !is_dir {
        menu = menu.item(item(tr!("開く", "Open", "열기"), ToggleSelected));
    }
    menu = menu
        .item(item(
            tr!("新しいファイル…", "New file…", "새 파일…"),
            NewFile,
        ))
        .item(item(
            tr!("新しいディレクトリ…", "New directory…", "새 디렉터리…"),
            NewDirectory,
        ))
        .separator();
    if !is_root {
        menu = menu
            .item(item(tr!("切り取り", "Cut", "잘라내기"), Cut))
            .item(item(tr!("コピー", "Copy", "복사"), Copy));
    }
    menu = menu.item(item(tr!("貼り付け", "Paste", "붙여넣기"), Paste).disabled(!can_paste(cx)));
    if !is_root {
        menu = menu.item(item(tr!("複製", "Duplicate", "복제"), Duplicate));
        menu = rename_item(menu, tree, window, cx).item(
            item(
                tr!("ゴミ箱に移す…", "Move to Trash…", "휴지통으로 이동…"),
                MoveToTrash,
            )
            .danger(),
        );
    }
    menu = undo_item(menu, undo);
    menu = menu.separator().item(item(
        tr!("パスをコピー", "Copy path", "경로 복사"),
        CopyPath,
    ));
    if !is_root {
        menu = menu.item(item(
            tr!("相対パスをコピー", "Copy relative path", "상대 경로 복사"),
            CopyRelativePath,
        ));
    }
    menu = git_submenu(menu, tree, window, cx);
    menu = menu
        .separator()
        .item(item(reveal_label(), RevealInFileManager));
    if !is_dir {
        menu = menu.item(item(
            tr!(
                "既定のアプリで開く",
                "Open with default app",
                "기본 앱으로 열기"
            ),
            OpenWithSystem,
        ));
        menu = menu.item(item(
            tr!("ローカル履歴", "Local history", "로컬 기록"),
            ShowLocalHistory,
        ));
    }
    menu = menu.item(item(
        tr!("ターミナルで開く", "Open in terminal", "터미널에서 열기"),
        OpenInTerminal,
    ));
    if is_dir {
        menu = menu.item(item(
            tr!("この中を検索", "Find in directory", "디렉터리에서 찾기"),
            FindInDirectory,
        ));
        menu = exclusion_items(menu, tree, cx);
        menu = tree_submenu(menu, tree, window, cx);
    }
    menu
}

/// ツリーの出し方を変えるサブメニュー。
fn tree_submenu(
    menu: PopupMenu,
    tree: &Entity<FileTree>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let tree_state = tree.read(cx);
    let can_split = !tree_state.merged_levels().is_empty();
    let can_merge = !tree_state.mergeable_dirs().is_empty();
    menu.submenu(
        tr!("ツリー", "Tree", "트리"),
        window,
        cx,
        move |menu, _, _| {
            let mut menu = menu;
            if can_split {
                menu = menu.item(item(
                    tr!(
                        "階層ごとの行に分ける",
                        "Split into one row per directory",
                        "디렉터리별 행으로 나누기"
                    ),
                    SplitRow,
                ));
            }
            if can_merge {
                menu = menu.item(item(
                    tr!("1 行にまとめる", "Merge into one row", "한 행으로 합치기"),
                    MergeRow,
                ));
            }
            menu.item(item(
                tr!("すべて折りたたむ", "Collapse all", "모두 접기"),
                CollapseAll,
            ))
            .item(item(
                tr!(
                    "ディスクから読み直す",
                    "Reload from disk",
                    "디스크에서 다시 불러오기"
                ),
                Reload,
            ))
        },
    )
}

/// 名前を変える項目。まとめた行では、どの階層の名前を変えるかをサブメニューで選ぶ。
fn rename_item(
    menu: PopupMenu,
    tree: &Entity<FileTree>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let mut levels = tree.read(cx).merged_levels();
    if levels.is_empty() {
        return menu.item(item(tr!("名前を変更…", "Rename…", "이름 바꾸기…"), Rename));
    }
    levels.reverse();
    let tree = tree.downgrade();
    menu.submenu(
        tr!("名前を変更", "Rename", "이름 바꾸기"),
        window,
        cx,
        move |menu, _, _| {
            levels.iter().fold(menu, |menu, level| {
                let (tree, level) = (tree.clone(), level.clone());
                let name = display_name(&level);
                let label = format!("{name}…");
                menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                    let level = level.clone();
                    tree.update(cx, |tree, cx| tree.rename_entry(level, window, cx))
                        .ok();
                }))
            })
        },
    )
}

/// 選んでいるディレクトリを、検索などの対象から外すか、戻す項目。
fn exclusion_items(menu: PopupMenu, tree: &Entity<FileTree>, cx: &App) -> PopupMenu {
    let (exclude, include) = tree.read(cx).exclusion_targets(cx);
    let mut menu = menu;
    if !exclude.is_empty() {
        menu = menu.item(item(tr!("除外する", "Exclude", "제외"), Exclude));
    }
    if !include.is_empty() {
        menu = menu.item(item(
            tr!("除外を解除", "Cancel exclusion", "제외 취소"),
            Include,
        ));
    }
    menu
}

/// 複数を選んでいるときのメニュー。1 つを対象にする操作は出さない。
fn many_menu(
    menu: PopupMenu,
    undo: Option<OperationLabel>,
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
        menu = menu
            .item(item(tr!("開く", "Open", "열기"), ToggleSelected))
            .separator();
    }
    menu = menu
        .item(item(tr!("切り取り", "Cut", "잘라내기"), Cut))
        .item(item(tr!("コピー", "Copy", "복사"), Copy))
        .item(item(tr!("複製", "Duplicate", "복제"), Duplicate))
        .item(
            item(
                tr!("ゴミ箱に移す…", "Move to Trash…", "휴지통으로 이동…"),
                MoveToTrash,
            )
            .danger(),
        );
    menu = undo_item(menu, undo)
        .separator()
        .item(item(
            tr!("パスをコピー", "Copy path", "경로 복사"),
            CopyPath,
        ))
        .item(item(
            tr!("相対パスをコピー", "Copy relative path", "상대 경로 복사"),
            CopyRelativePath,
        ));
    menu = exclusion_items(menu, tree, cx);
    git_submenu(menu, tree, window, cx)
}

fn undo_item(menu: PopupMenu, undo: Option<OperationLabel>) -> PopupMenu {
    match undo {
        Some(label) => {
            let text = tr_format!("{label}を取り消す", "Undo {label}", "{label} 실행 취소");
            menu.item(PopupMenuItem::new(text).action(Box::new(Undo)))
        }
        None => menu,
    }
}

impl FileTree {
    /// 選んでいるものの、`repository` の最上位からの相対パスと、ディレクトリか。
    pub fn selected_in_repository(&self, repository: &Repository) -> Vec<(String, bool)> {
        self.selected_entries()
            .iter()
            .filter_map(|path| {
                let is_dir = self
                    .rows
                    .position(path)
                    .and_then(|ix| self.rows.row(ix)?.dir_state())
                    .is_some();
                Some((repository.repo_path(path)?, is_dir))
            })
            .collect()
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
    let paths = this.selected_in_repository(state.read(cx).repository());
    let changed = this.selected_entries().iter().any(|path| {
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
    menu.submenu("Git", window, cx, move |menu, _, cx| {
        let compare_tree = tree.clone();
        let mut menu = menu;
        if let Some(target) = history.clone() {
            let tree = tree.clone();
            menu = menu.item(
                PopupMenuItem::new(tr!("履歴を表示", "Show history", "기록 보기")).on_click(
                    move |_, _, cx| {
                        let event = FileTreeEvent::ShowHistory(target.clone());
                        tree.update(cx, |_, cx| cx.emit(event)).ok();
                    },
                ),
            );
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
pub fn history_target(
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

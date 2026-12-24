//! Dock のアイコンの右クリックメニュー。最近開いたプロジェクトを新しい順に出す。

use std::path::{Path, PathBuf};

use gpui_kit::{Action, AnyWindowHandle, App, Entity, Global, MenuItem, SharedString};

use super::{Windows, open_recent, open_welcome_on, registry};
use crate::app_data::home_dir;
use crate::notifications::Notice;
use crate::recent_projects::RecentProjectsStore;
use crate::welcome::display_path;
use crate::workbench::Workbench;

/// メニューに出すプロジェクトの数。
const LIMIT: usize = 10;

/// 最近のプロジェクトを開く。ウィンドウがなくても選べるよう、アプリ全体で受ける。
#[derive(Clone, Debug, PartialEq, Action)]
#[action(namespace = taso_code, no_json)]
struct OpenRecentProject {
    root: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    title: String,
    root: PathBuf,
}

/// いま Dock に出している項目。
struct DockMenu(Vec<Item>);

impl Global for DockMenu {}

pub fn init(cx: &mut App) {
    // アクションはウィンドウの更新の中で届くことがあり、その間はそのウィンドウを操作できない。
    cx.on_action(|action: &OpenRecentProject, cx| {
        let root = action.root.clone();
        cx.defer(move |cx| open(&root, cx));
    });
    cx.set_global(DockMenu(Vec::new()));
    refresh(cx);
    cx.observe_global::<RecentProjectsStore>(refresh).detach();
}

/// 項目が変わっていれば、メニューを作り直す。
///
/// 一覧の保存が進んだだけでも呼ばれる。GPUI は渡した項目のアクションを終了まで持ち続けるので、
/// 変わらないときは渡さない。
fn refresh(cx: &mut App) {
    let items = items(
        RecentProjectsStore::recent(cx).paths(),
        home_dir().as_deref(),
    );
    if cx.global::<DockMenu>().0 == items {
        return;
    }
    cx.set_dock_menu(
        items
            .iter()
            .map(|item| {
                MenuItem::action(
                    item.title.clone(),
                    OpenRecentProject {
                        root: item.root.clone(),
                    },
                )
            })
            .collect(),
    );
    cx.set_global(DockMenu(items));
}

/// メニューの項目。同じ名前のプロジェクトには、見分けられるよう親ディレクトリを添える。
fn items(recent: &[PathBuf], home: Option<&Path>) -> Vec<Item> {
    let shown = &recent[..recent.len().min(LIMIT)];
    shown
        .iter()
        .map(|root| {
            let name = root.file_name().map_or_else(
                || root.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            let duplicated = shown
                .iter()
                .any(|other| other != root && other.file_name() == root.file_name());
            let title = match root.parent() {
                Some(parent) if duplicated => format!("{name} — {}", display_path(parent, home)),
                _ => name,
            };
            Item {
                title,
                root: root.clone(),
            }
        })
        .collect()
}

fn open(root: &Path, cx: &mut App) {
    // アプリが背面にあるまま、Dock のメニューが選ばれることがある。
    cx.activate(true);
    if let Err(error) = open_recent(root, cx) {
        show_error(error, cx);
    }
}

/// 開けなかったことを、ウェルカム画面か前面のプロジェクトで知らせる。
/// どちらもなければウェルカム画面を開く。
fn show_error(error: SharedString, cx: &mut App) {
    let project = if registry(cx).welcome().is_some() {
        None
    } else {
        front_project(cx)
    };
    let Some((handle, workbench)) = project else {
        open_welcome_on(None, Some(error), cx);
        return;
    };
    handle
        .update(cx, |_, window, cx| {
            window.activate_window();
            workbench.update(cx, |workbench, cx| {
                workbench.show_notice(Notice::error(error), window, cx);
            });
        })
        .ok();
}

/// 最も手前にあるプロジェクトのウィンドウ。
fn front_project(cx: &App) -> Option<(AnyWindowHandle, Entity<Workbench>)> {
    let workbenches = &cx.global::<Windows>().workbenches;
    // アプリが背面にある間は `active_window` が取れないので、重なりの順で探す。
    cx.window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .find_map(|handle| Some((handle, workbenches.get(&handle.window_id())?.upgrade()?)))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

    use super::super::tests::{is_welcome, project_dir, recent, setup, windows};
    use super::super::{open_project, open_welcome};
    use super::{DockMenu, LIMIT, OpenRecentProject, items};
    use crate::recent_projects::RecentProjectsStore;

    fn titles(recent: &[&str]) -> Vec<String> {
        let recent: Vec<PathBuf> = recent.iter().map(PathBuf::from).collect();
        items(&recent, Some(Path::new("/home/me")))
            .into_iter()
            .map(|item| item.title)
            .collect()
    }

    fn shown_roots(cx: &mut TestAppContext) -> Vec<PathBuf> {
        cx.update(|cx| {
            let items = &cx.global::<DockMenu>().0;
            items.iter().map(|item| item.root.clone()).collect()
        })
    }

    fn select(cx: &mut TestAppContext, root: &Path) {
        let root = root.to_path_buf();
        cx.update(|cx| cx.dispatch_action(&OpenRecentProject { root }));
        cx.run_until_parked();
    }

    /// ウィンドウに、開けなかったプロジェクト `root` の知らせが出ているか。
    fn shows_error(cx: &mut TestAppContext, handle: AnyWindowHandle, root: &Path) -> bool {
        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.elements().iter().any(|element| {
                element
                    .label()
                    .is_some_and(|label| label.contains(&name) && label.contains("開けません"))
            })
        })
        .unwrap()
    }

    #[test]
    fn projects_keep_their_order_and_are_titled_by_name() {
        assert_eq!(titles(&["/work/b", "/work/a", "/"]), ["b", "a", "/"]);
    }

    #[test]
    fn projects_with_the_same_name_show_their_parent_directory() {
        assert_eq!(
            titles(&["/home/me/src/app", "/work/other", "/opt/app"]),
            ["app — ~/src", "other", "app — /opt"]
        );
    }

    #[test]
    fn only_the_newest_projects_are_shown_and_compared() {
        let mut recent: Vec<String> = (0..LIMIT).map(|ix| format!("/work/p{ix}")).collect();
        // 出さないプロジェクトと名前が同じでも、見分ける必要はない。
        recent.push("/old/p0".to_owned());
        let recent: Vec<&str> = recent.iter().map(String::as_str).collect();

        let titles = titles(&recent);

        assert_eq!(titles.len(), LIMIT);
        assert_eq!(titles[0], "p0");
    }

    #[gpui_kit::test]
    fn the_menu_follows_the_recent_projects(cx: &mut TestAppContext) {
        setup(cx);
        let (a, b) = (PathBuf::from("/work/a"), PathBuf::from("/work/b"));
        assert_eq!(shown_roots(cx).len(), 0);

        cx.update(|cx| RecentProjectsStore::push(a.clone(), cx));
        cx.update(|cx| RecentProjectsStore::push(b.clone(), cx));
        assert_eq!(shown_roots(cx), [b.clone(), a.clone()]);

        cx.update(|cx| RecentProjectsStore::remove(&b, cx));
        assert_eq!(shown_roots(cx), [a]);
    }

    #[gpui_kit::test]
    fn selecting_a_project_opens_it_without_any_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        assert_eq!(windows(cx).len(), 0);

        select(cx, &dir);

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(!is_welcome(cx, all[0]));
        assert_eq!(recent(cx), [dir]);
    }

    #[gpui_kit::test]
    fn selecting_an_open_project_brings_its_window_to_the_front(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let first = project_dir(temp.path(), "first");
        let second = project_dir(temp.path(), "second");
        select(cx, &first);
        let first_window = windows(cx)[0];
        // 前面のウィンドウがあるときは、アクションはその更新の中で届く。
        select(cx, &second);
        assert_eq!(windows(cx).len(), 2);
        assert_ne!(cx.update(|cx| cx.active_window()), Some(first_window));

        select(cx, &first);

        assert_eq!(windows(cx).len(), 2);
        assert_eq!(cx.update(|cx| cx.active_window()), Some(first_window));
    }

    #[gpui_kit::test]
    fn a_missing_project_is_forgotten_and_reported_in_the_welcome_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let gone = [
            project_dir(temp.path(), "gone-1"),
            project_dir(temp.path(), "gone-2"),
        ];
        for dir in &gone {
            cx.update(|cx| RecentProjectsStore::push(dir.clone(), cx));
            fs::remove_dir(dir).unwrap();
        }

        // ウィンドウがなければウェルカム画面を開き、開いていればその画面で知らせる。
        for dir in &gone {
            select(cx, dir);

            let all = windows(cx);
            assert_eq!(all.len(), 1);
            assert!(is_welcome(cx, all[0]));
            assert!(shows_error(cx, all[0], dir));
            assert!(!recent(cx).contains(dir));
        }
    }

    #[gpui_kit::test]
    fn a_missing_project_is_reported_in_the_open_project(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        let gone = project_dir(temp.path(), "gone");
        cx.update(|cx| RecentProjectsStore::push(gone.clone(), cx));
        fs::remove_dir(&gone).unwrap();
        cx.update(open_welcome);
        cx.run_until_parked();
        cx.update(|cx| crate::trust::TrustStore::trust(dir.clone(), cx));
        cx.update(|cx| open_project(&dir, cx)).unwrap();
        let project = windows(cx)[0];

        select(cx, &gone);

        assert_eq!(windows(cx), [project]);
        cx.update_window(project, |_, window, cx| {
            window.render_frame(cx);
            window.within("notifications").click("toggle", cx);
        })
        .unwrap();
        assert!(shows_error(cx, project, &gone));
        assert_eq!(recent(cx), [dir]);
    }
}

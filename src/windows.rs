//! アプリのウィンドウ（ウェルカム画面とプロジェクト）の開閉と、それを呼ぶメニュー・ショートカット。
//!
//! - プロジェクトを開くとウェルカム画面を閉じ、最後のプロジェクトを閉じるとウェルカム画面に戻る。
//! - プロジェクトを開かずにウェルカム画面を閉じると、アプリを終える。
//! - メニューやショートカットで終了を選んだときは、ウィンドウの状態にかかわらずそのまま終える。

mod registry;

use std::collections::HashMap;
use std::io;
use std::path::Path;

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Global, KeyBinding, Menu, MenuItem,
    PathPromptOptions, SharedString, Size, Task, TaskExt as _, TitlebarOptions, WeakEntity,
    WindowBounds, WindowId, WindowOptions, actions, px, size,
};

use gpui_kit::component::TitleBar;

use crate::appearance;
use crate::editor_tabs::CloseTab;
use crate::recent_projects::RecentProjectsStore;
use crate::unsaved_dialog;
use crate::welcome::{self, Welcome};
use crate::workbench::{self, Workbench};
use registry::{AfterClose, WindowRegistry};

actions!(
    kanata_ide,
    [
        /// ディレクトリを選んでプロジェクトとして開く。
        OpenProject,
        /// プロジェクトを閉じる。プロジェクトのウィンドウが受ける。
        CloseProject,
        /// ウィンドウを閉じる。それぞれのウィンドウのビューが受ける。
        CloseWindow,
        /// アプリを終える。
        Quit,
        /// 開いているプロジェクトの信頼を取り消して、制限モードに戻す。プロジェクトのウィンドウが受ける。
        RevokeTrust,
        /// ターミナルを開いてフォーカスを移す。フォーカスがターミナルにあれば閉じる。
        /// プロジェクトのウィンドウが受ける。
        ToggleTerminal
    ]
);

const APP_NAME: &str = "Kanata IDE";

struct Windows {
    registry: WindowRegistry,
    /// プロジェクトのウィンドウのビュー。終了の前に未保存の変更を確かめるのに使う。
    workbenches: HashMap<WindowId, WeakEntity<Workbench>>,
}

impl Global for Windows {}

fn registry(cx: &mut App) -> &mut WindowRegistry {
    &mut cx.global_mut::<Windows>().registry
}

pub fn init(cx: &mut App) {
    cx.set_global(Windows {
        registry: WindowRegistry::default(),
        workbenches: HashMap::new(),
    });

    // macOS は Command、ほかは Control を修飾キーにする。
    let (open, close, quit) = if cfg!(target_os = "macos") {
        ("cmd-o", "cmd-w", "cmd-q")
    } else {
        ("ctrl-o", "ctrl-w", "ctrl-q")
    };
    cx.bind_keys([
        KeyBinding::new(open, OpenProject, None),
        // 文脈のない割り当ては、どの文脈の割り当てよりも優先される（GPUI は、文脈のない
        // 割り当てを最も深い文脈と同じ深さとして扱う）。⌘W はウィンドウごとに分ける。
        KeyBinding::new(close, CloseWindow, Some(welcome::CONTEXT)),
        // プロジェクトのウィンドウでは、前面のタブを閉じる。タブがなければウィンドウを閉じる。
        KeyBinding::new(close, CloseTab, Some(workbench::CONTEXT)),
        // JetBrains 系 IDE と同じキー。
        KeyBinding::new("alt-f12", ToggleTerminal, Some(workbench::CONTEXT)),
        KeyBinding::new(quit, Quit, None),
    ]);
    cx.on_action(|_: &OpenProject, cx| prompt_for_project(cx));
    cx.on_action(|_: &Quit, cx| quit_if_saved(cx));
    cx.set_menus([
        Menu::new(APP_NAME).items([MenuItem::action(format!("{APP_NAME} を終了"), Quit)]),
        Menu::new("ファイル").items([
            MenuItem::action("開く…", OpenProject),
            MenuItem::separator(),
            MenuItem::action("プロジェクトを閉じる", CloseProject),
            MenuItem::action("ウィンドウを閉じる", CloseWindow),
            MenuItem::separator(),
            MenuItem::action("このプロジェクトの信頼を取り消す", RevokeTrust),
        ]),
        Menu::new("表示").items([MenuItem::action("ターミナル", ToggleTerminal)]),
    ]);

    // Dock などから終了したときも、閉じていくウィンドウに反応しない。
    cx.on_app_quit(|cx| {
        registry(cx).start_quitting();
        async {}
    })
    .detach();
    cx.on_window_closed(|cx, window| {
        cx.global_mut::<Windows>().workbenches.remove(&window);
        after_close(window, cx);
    })
    .detach();
}

fn after_close(window: WindowId, cx: &mut App) {
    match registry(cx).closed(window) {
        AfterClose::Nothing => {}
        // ウィンドウを片付けている最中なので、開くのは後に回す。
        AfterClose::ShowWelcome => cx.defer(open_welcome),
        AfterClose::Quit => cx.quit(),
    }
}

fn quit(cx: &mut App) {
    registry(cx).start_quitting();
    cx.quit();
}

/// 未保存の変更がなければ終える。あれば、そのウィンドウを前面に出して保存するかを確かめる。
fn quit_if_saved(cx: &mut App) {
    let unsaved: Vec<(AnyWindowHandle, Entity<Workbench>)> = cx
        .global::<Windows>()
        .workbenches
        .iter()
        .filter_map(|(window, workbench)| {
            let workbench = workbench.upgrade()?;
            (workbench.read(cx).unsaved_count(cx) > 0)
                .then(|| Some((handle(*window, cx)?, workbench)))
                .flatten()
        })
        .collect();
    let Some((first, _)) = unsaved.first().cloned() else {
        quit(cx);
        return;
    };
    let count: usize = unsaved
        .iter()
        .map(|(_, workbench)| workbench.read(cx).unsaved_count(cx))
        .sum();
    first
        .update(cx, |_, window, cx| {
            window.activate_window();
            unsaved_dialog::confirm(
                format!("{count} 件のファイルに未保存の変更があります"),
                "保存しないで終了すると、変更は失われます。",
                move |_, cx| save_all_and_quit(&unsaved, cx),
                |_, cx| quit(cx),
                window,
                cx,
            );
        })
        .ok();
}

fn save_all_and_quit(unsaved: &[(AnyWindowHandle, Entity<Workbench>)], cx: &mut App) {
    let saves: Vec<Task<bool>> = unsaved
        .iter()
        .filter_map(|(handle, workbench)| {
            handle
                .update(cx, |_, window, cx| {
                    workbench.update(cx, |workbench, cx| workbench.save_all(window, cx))
                })
                .ok()
        })
        .collect();
    cx.spawn(async move |cx| {
        let mut all = true;
        for save in saves {
            all &= save.await;
        }
        // 保存できなかったファイルがあれば、通知を見せたまま終えない。
        if all {
            cx.update(quit);
        }
    })
    .detach();
}

/// ウェルカム画面を開く。開いていれば前面に出す。
pub fn open_welcome(cx: &mut App) {
    if let Some(welcome) = registry(cx).welcome() {
        activate(welcome, cx);
        return;
    }
    let options = window_options(
        &format!("{APP_NAME} へようこそ"),
        size(px(720.), px(480.)),
        size(px(480.), px(360.)),
        cx,
    );
    gpui_kit::open_window(options, cx, |window, cx| {
        registry(cx).set_welcome(window.window_handle().window_id());
        appearance::follow_system_appearance(window, cx);
        cx.new(|cx| Welcome::new(window, cx))
    })
    .detach_and_log_err(cx);
}

/// `root` をプロジェクトとして開き、最近のプロジェクトの先頭に置く。
/// すでに開いていればそのウィンドウを前面に出す。開けたらウェルカム画面を閉じる。
///
/// `root` がディレクトリとして開けなければ、何もせずにエラーを返す。
pub fn open_project(root: &Path, cx: &mut App) -> io::Result<()> {
    let root = root.canonicalize()?;
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "ディレクトリではありません",
        ));
    }
    if let Some(window) = registry(cx).project_window(&root) {
        activate(window, cx);
        return Ok(());
    }

    RecentProjectsStore::push(root.clone(), cx);
    let title = root.file_name().map_or_else(
        || root.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mut options = window_options(
        &title,
        size(px(1200.), px(800.)),
        size(px(640.), px(400.)),
        cx,
    );
    // タイトルバーは `Workbench` が描く（プロジェクトの名前とブランチを出す）。
    options.titlebar = Some(TitlebarOptions {
        title: Some(title.into()),
        ..TitleBar::title_bar_options()
    });
    options.app_owns_titlebar_drag = TitleBar::window_options().app_owns_titlebar_drag;
    let welcome = registry(cx).welcome();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let id = window.window_handle().window_id();
        registry(cx).add_project(id, root.clone());
        appearance::follow_system_appearance(window, cx);
        let workbench = cx.new(|cx| Workbench::new(root, window, cx));
        cx.global_mut::<Windows>()
            .workbenches
            .insert(id, workbench.downgrade());
        workbench
    });
    cx.spawn(async move |cx| match opening.await {
        // プロジェクトが開く前に閉じると、プロジェクトなしで閉じたことになってアプリが終わる。
        Ok(_) => {
            if let Some(welcome) = welcome {
                cx.update(|cx| close(welcome, cx));
            }
        }
        Err(error) => eprintln!("プロジェクトのウィンドウを開けません: {error:#}"),
    })
    .detach();
    Ok(())
}

/// ディレクトリを選ぶダイアログを出し、選ばれたらプロジェクトとして開く。
pub fn prompt_for_project(cx: &mut App) {
    let selection = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("開く".into()),
    });
    cx.spawn(async move |cx| {
        let Ok(selection) = selection.await else {
            return;
        };
        let root = match selection {
            Ok(Some(paths)) => paths.into_iter().next(),
            Ok(None) => None,
            Err(error) => {
                eprintln!("ディレクトリを選ぶダイアログを開けません: {error}");
                None
            }
        };
        let Some(root) = root else { return };
        cx.update(|cx| {
            if let Err(error) = open_project(&root, cx) {
                eprintln!("{} を開けません: {error}", root.display());
            }
        });
    })
    .detach();
}

fn close(window: WindowId, cx: &mut App) {
    if let Some(handle) = handle(window, cx) {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

fn activate(window: WindowId, cx: &mut App) {
    if let Some(handle) = handle(window, cx) {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .ok();
    }
}

fn handle(window: WindowId, cx: &App) -> Option<AnyWindowHandle> {
    cx.windows()
        .into_iter()
        .find(|handle| handle.window_id() == window)
}

fn window_options(
    title: &str,
    initial: Size<gpui_kit::Pixels>,
    min: Size<gpui_kit::Pixels>,
    cx: &App,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, initial, cx))),
        window_min_size: Some(min),
        titlebar: Some(TitlebarOptions {
            title: Some(SharedString::from(title.to_owned())),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext};

    use super::{CloseProject, CloseWindow, open_project, open_welcome};
    use crate::recent_projects::RecentProjectsStore;

    fn setup(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::file_tree::init);
        // 実際のユーザーデータには触れない。
        cx.update(|cx| RecentProjectsStore::init_with_file(None, cx));
        cx.update(|cx| crate::trust::TrustStore::init_with_file(None, cx));
        cx.update(super::init);
    }

    /// ディレクトリを作り、正規化したパスを返す（macOS の一時ディレクトリはシンボリックリンクの先にある）。
    fn project_dir(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        fs::create_dir(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn windows(cx: &mut TestAppContext) -> Vec<AnyWindowHandle> {
        cx.run_until_parked();
        cx.update(|cx| cx.windows())
    }

    /// ウェルカム画面（「開く」ボタンがある）かどうか。
    fn is_welcome(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("open-project").is_some()
        })
        .unwrap()
    }

    fn recent(cx: &mut TestAppContext) -> Vec<PathBuf> {
        cx.update(|cx| RecentProjectsStore::recent(cx).paths().to_vec())
    }

    #[gpui_kit::test]
    fn opening_a_project_replaces_the_welcome_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");

        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));

        cx.update(|cx| open_project(&dir, cx)).unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(!is_welcome(cx, all[0]));
        assert_eq!(recent(cx).first(), Some(&dir));
    }

    #[gpui_kit::test]
    fn closing_the_project_returns_to_the_welcome_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        // 信頼の確認ダイアログが開いていると、閉じるアクションはダイアログが受ける。
        cx.update(|cx| crate::trust::TrustStore::trust(dir.clone(), cx));
        cx.update(open_welcome);
        // ウェルカム画面が開ききってからプロジェクトを開く。
        assert_eq!(windows(cx).len(), 1);
        cx.update(|cx| open_project(&dir, cx)).unwrap();
        let all = windows(cx);
        assert_eq!(all.len(), 1);

        cx.dispatch_action(all[0], CloseProject);

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));
    }

    #[gpui_kit::test]
    fn opening_the_same_root_twice_keeps_one_project_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");

        cx.update(|cx| open_project(&dir, cx)).unwrap();
        assert_eq!(windows(cx).len(), 1);
        cx.update(|cx| open_project(&dir, cx)).unwrap();

        assert_eq!(windows(cx).len(), 1);
        assert_eq!(recent(cx), vec![dir]);
    }

    #[gpui_kit::test]
    fn clicking_a_recent_project_opens_it_and_closes_the_welcome_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "app");
        cx.update(|cx| RecentProjectsStore::push(dir.clone(), cx));
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        let welcome = all[0];

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            window.click(dir.to_string_lossy().into_owned(), cx);
        })
        .unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(!is_welcome(cx, all[0]));
        assert_eq!(recent(cx).first(), Some(&dir));
    }

    #[gpui_kit::test]
    fn clicking_a_missing_recent_project_shows_an_error_and_forgets_it(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let dir = project_dir(temp.path(), "gone");
        cx.update(|cx| RecentProjectsStore::push(dir.clone(), cx));
        fs::remove_dir(&dir).unwrap();
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        let welcome = all[0];

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("open-error").is_none());
            window.click(dir.to_string_lossy().into_owned(), cx);
            window.render_frame(cx);
            assert!(window.try_find("open-error").is_some());
        })
        .unwrap();

        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));
        assert!(!recent(cx).contains(&dir));
    }

    #[gpui_kit::test]
    fn closing_the_welcome_window_without_projects_leaves_no_window(cx: &mut TestAppContext) {
        setup(cx);
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);

        cx.dispatch_action(all[0], CloseWindow);

        // アプリは終わり、ウェルカム画面を開き直さない。
        assert_eq!(windows(cx).len(), 0);
    }

    #[gpui_kit::test]
    fn opening_a_regular_file_fails_without_opening_a_window(cx: &mut TestAppContext) {
        setup(cx);
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("note.txt");
        fs::write(&file, "text").unwrap();

        let result = cx.update(|cx| open_project(&file, cx));

        assert!(result.is_err());
        assert_eq!(windows(cx).len(), 0);
        assert_eq!(recent(cx).len(), 0);
    }

    #[gpui_kit::test]
    fn cloning_from_the_welcome_window_opens_the_clone_as_a_project(cx: &mut TestAppContext) {
        setup(cx);
        let source = crate::git::test_repo::init();
        let parent = tempfile::tempdir().unwrap();
        let parent_path = parent.path().canonicalize().unwrap();
        let name = source
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        cx.update(open_welcome);
        let welcome = windows(cx)[0];

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            window.click("clone-repository", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            // URL の入力にフォーカスがある。
            window.input(source.path().to_str().unwrap(), cx);
            // 置き場所の入力に移り、既定値を置き換える。
            window.press("tab", cx);
            window.press("secondary-a", cx);
            window.input(parent_path.to_str().unwrap(), cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(welcome, |_, window, cx| {
            window.render_frame(cx);
            window.click("clone", cx);
        })
        .unwrap();
        // クローンはバックグラウンドの git で行う。
        cx.executor().allow_parking();
        let dest = parent_path.join(&name);
        for _ in 0..200 {
            cx.run_until_parked();
            if windows(cx).iter().all(|w| !is_welcome(cx, *w)) && !windows(cx).is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        assert!(dest.join("README.md").is_file());
        assert!(dest.join(".git").exists());
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(!is_welcome(cx, all[0]));
        assert_eq!(recent(cx).first(), Some(&dest.canonicalize().unwrap()));
    }
    #[gpui_kit::test]
    fn close_shortcut_closes_the_welcome_window(cx: &mut TestAppContext) {
        // 実際のキー割り当て（`main` と同じ順）を通す。
        cx.update(crate::editor_tabs::init);
        setup(cx);
        cx.update(open_welcome);
        let all = windows(cx);
        assert_eq!(all.len(), 1);
        assert!(is_welcome(cx, all[0]));

        cx.simulate_keystrokes(
            all[0],
            if cfg!(target_os = "macos") {
                "cmd-w"
            } else {
                "ctrl-w"
            },
        );

        // プロジェクトがないので、ウェルカム画面が閉じるとアプリが終わる。
        assert_eq!(windows(cx).len(), 0);
    }
}

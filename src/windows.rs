//! アプリのウィンドウ（ウェルカム画面とプロジェクト）の開閉と、それを呼ぶメニュー・ショートカット。
//!
//! - プロジェクトを開くとウェルカム画面を閉じ、最後のプロジェクトを閉じるとウェルカム画面に戻る。
//! - プロジェクトを開かずにウェルカム画面を閉じると、アプリを終える。
//! - メニューやショートカットで終了を選んだときは、ウィンドウの状態にかかわらずそのまま終える。

mod registry;

use std::io;
use std::path::Path;

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Global, KeyBinding, Menu, MenuItem,
    PathPromptOptions, SharedString, Size, TaskExt as _, TitlebarOptions, WindowBounds, WindowId,
    WindowOptions, actions, px, size,
};

use crate::appearance;
use crate::recent_projects::RecentProjectsStore;
use crate::welcome::Welcome;
use crate::workbench::Workbench;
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
        Quit
    ]
);

const APP_NAME: &str = "Kanata IDE";

struct Windows(WindowRegistry);

impl Global for Windows {}

fn registry(cx: &mut App) -> &mut WindowRegistry {
    &mut cx.global_mut::<Windows>().0
}

pub fn init(cx: &mut App) {
    cx.set_global(Windows(WindowRegistry::default()));

    // macOS は Command、ほかは Control を修飾キーにする。
    let (open, close, quit) = if cfg!(target_os = "macos") {
        ("cmd-o", "cmd-w", "cmd-q")
    } else {
        ("ctrl-o", "ctrl-w", "ctrl-q")
    };
    cx.bind_keys([
        KeyBinding::new(open, OpenProject, None),
        KeyBinding::new(close, CloseWindow, None),
        KeyBinding::new(quit, Quit, None),
    ]);
    cx.on_action(|_: &OpenProject, cx| prompt_for_project(cx));
    cx.on_action(|_: &Quit, cx| {
        registry(cx).start_quitting();
        cx.quit();
    });
    cx.set_menus([
        Menu::new(APP_NAME).items([MenuItem::action(format!("{APP_NAME} を終了"), Quit)]),
        Menu::new("ファイル").items([
            MenuItem::action("開く…", OpenProject),
            MenuItem::separator(),
            MenuItem::action("プロジェクトを閉じる", CloseProject),
            MenuItem::action("ウィンドウを閉じる", CloseWindow),
        ]),
    ]);

    // Dock などから終了したときも、閉じていくウィンドウに反応しない。
    cx.on_app_quit(|cx| {
        registry(cx).start_quitting();
        async {}
    })
    .detach();
    cx.on_window_closed(|cx, window| match registry(cx).closed(window) {
        AfterClose::Nothing => {}
        // ウィンドウを片付けている最中なので、開くのは後に回す。
        AfterClose::ShowWelcome => cx.defer(open_welcome),
        AfterClose::Quit => cx.quit(),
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
    let options = window_options(
        &title,
        size(px(1200.), px(800.)),
        size(px(640.), px(400.)),
        cx,
    );
    let welcome = registry(cx).welcome();
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        registry(cx).add_project(window.window_handle().window_id(), root.clone());
        appearance::follow_system_appearance(window, cx);
        cx.new(|cx| Workbench::new(root, window, cx))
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

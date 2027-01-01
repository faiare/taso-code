//! ファイルを開くウィンドウの選択。開いているプロジェクトの中のファイルはそのウィンドウで、
//! ほかは単体のファイルのウィンドウ（1 つにまとめる）で開く。

use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::{App, AppContext as _, Task, WindowId, px, size};

use super::placement::{self, WindowSizes};
use super::{
    APP_NAME, EditorWindow, Windows, active_display, displays, handle, open_editor_windows,
    registry, remember_window, replace_welcome, tell_settings_problem, tell_update, window_options,
};
use crate::appearance;
use crate::file_window::FileWindow;
use crate::localization::tr;
use crate::window_state::SavedFileWindow;

const SIZES: WindowSizes = WindowSizes {
    initial: size(px(900.), px(700.)),
    min: size(px(480.), px(300.)),
};

/// `path` のファイルを開く。返した `Task` は、ウィンドウが開くと終わる（中身を読むのは待たない）。
pub fn open(path: &Path, cx: &mut App) -> io::Result<Task<()>> {
    let real = path.canonicalize()?;
    // 名前付きパイプなどは、読むと止まってしまう。
    if !real.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            tr!("ファイルではありません", "Not a file", "파일이 아닙니다"),
        ));
    }
    let in_project = names(path, &real)
        .into_iter()
        .find_map(|path| Some((registry(cx).project_containing(&path)?, path)));
    if let Some((window, path)) = in_project
        && show_in(window, path, cx)
    {
        return Ok(Task::ready(()));
    }
    if let Some(window) = registry(cx).files()
        && show_in(window, real.clone(), cx)
    {
        return Ok(Task::ready(()));
    }
    Ok(replace_welcome(|cx| open_window(real, cx), cx))
}

/// プロジェクトの中にあるかを調べるパス。どれも、プロジェクトと同じく正規化した形にする。
///
/// 正規化すると、大文字と小文字も実際のものに揃う（同じファイルを 2 つのタブで開かない）。ただし
/// シンボリックリンクは、プロジェクトの中のリンクとしても探す。
fn names(path: &Path, real: &Path) -> Vec<PathBuf> {
    let link = path
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_symlink())
        .then(|| {
            // 1 つの名前だけの相対パスの親は、空になる。
            let parent = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty());
            let parent = parent.unwrap_or(Path::new(".")).canonicalize().ok()?;
            Some(parent.join(path.file_name()?))
        })
        .flatten();
    link.into_iter().chain([real.to_path_buf()]).collect()
}

/// 開いている `window` を前面に出し、`path` をタブで開く。ウィンドウがもうなければ `false`。
fn show_in(window: WindowId, path: PathBuf, cx: &mut App) -> bool {
    let view = cx.global::<Windows>().views.get(&window).cloned();
    let Some((editor, handle)) = view
        .and_then(|view| view.editor(cx))
        .zip(handle(window, cx))
    else {
        return false;
    };
    handle
        .update(cx, |_, window, cx| {
            window.activate_window();
            editor.update(cx, |editor, cx| editor.open(path, window, cx));
        })
        .is_ok()
}

fn open_window(path: PathBuf, cx: &mut App) -> Task<anyhow::Result<()>> {
    let fallback = active_display(cx);
    let open = open_editor_windows(cx);
    let placement = placement::place(
        SavedFileWindow::get(cx),
        &displays(cx),
        fallback,
        SIZES,
        &open,
    );
    let options = window_options(APP_NAME, placement, SIZES.min);
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let id = window.window_handle().window_id();
        registry(cx).set_files(id);
        appearance::follow_system(window, cx);
        tell_settings_problem(cx);
        let view = cx.new(|cx| FileWindow::new(path, window, cx));
        cx.global_mut::<Windows>()
            .views
            .insert(id, EditorWindow::Files(view.downgrade()));
        cx.defer(tell_update);
        remember_window(&view, SavedFileWindow::record, window, cx);
        view
    });
    cx.spawn(async move |_| opening.await.map(|_| ()))
}

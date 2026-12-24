//! ディレクトリとファイルを、パスから開く。ディレクトリはプロジェクトとして、ファイルは
//! [`files`](super::files) が決めるウィンドウで開く。

use std::io;
use std::path::{Path, PathBuf};

use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedSender};
use gpui_kit::{App, Global, SharedString, Task};

use super::{files, show_error, start_opening_project};
use crate::app_data::home_dir;
use crate::welcome::display_path;

/// 開くよう頼まれたパスの列。
struct Requests(UnboundedSender<Vec<PathBuf>>);

impl Global for Requests {}

/// 頼まれたパスを、順に 1 つずつ開き始める。
///
/// ウィンドウは、頼んでから開くまでに間がある。続けて頼まれたものが、開きかけのウィンドウに
/// 気づかずに 2 つ目を開かないよう、前のものが開くのを待つ。
pub fn init(cx: &mut App) {
    let (sender, mut requests) = mpsc::unbounded::<Vec<PathBuf>>();
    cx.set_global(Requests(sender));
    cx.spawn(async move |cx| {
        while let Some(paths) = requests.next().await {
            let mut errors = Vec::new();
            for path in paths {
                match cx.update(|cx| start_opening(&path, cx)) {
                    Ok(opening) => opening.await,
                    Err(error) => errors.push(describe(&path, &error)),
                }
            }
            if !errors.is_empty() {
                cx.update(|cx| show_error(SharedString::from(errors.join("\n")), cx));
            }
        }
    })
    .detach();
}

/// `paths` を開く。開けないものは、画面で知らせる。
pub fn open_paths(paths: Vec<PathBuf>, cx: &App) {
    cx.global::<Requests>().0.unbounded_send(paths).ok();
}

fn start_opening(path: &Path, cx: &mut App) -> io::Result<Task<()>> {
    if path.metadata()?.is_dir() {
        start_opening_project(path, cx)
    } else {
        files::open(path, cx)
    }
}

fn describe(path: &Path, error: &io::Error) -> String {
    let path = display_path(path, home_dir().as_deref());
    if error.kind() == io::ErrorKind::NotFound {
        format!("{path} がありません")
    } else {
        format!("{path} を開けません（{error}）")
    }
}

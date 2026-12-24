//! ディレクトリとファイルを、パスから開く。ディレクトリはプロジェクトとして、ファイルは
//! [`files`](super::files) が決めるウィンドウで開く。起動の引数と、OS（Finder・`taso` コマンド）から
//! 渡されたものも、ここを通る。

use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver, UnboundedSender};
use gpui_kit::{App, Global, SharedString, Task};
use lsp_types::Uri;

use super::{files, open_first_welcome, show_error, start_opening_project};
use crate::app_data::home_dir;
use crate::localization::tr_format;
use crate::lsp::uri;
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

/// 起動したときのウィンドウを開く。`paths` と、もう `urls` に届いているものを開き、どちらも
/// なければウェルカム画面を出す。後から `urls` に届くものも、届くたびに開く。
pub fn launch(mut paths: Vec<PathBuf>, mut urls: UnboundedReceiver<Vec<String>>, cx: &mut App) {
    while let Ok(urls) = urls.try_recv() {
        paths.extend(file_paths(&urls));
    }
    if paths.is_empty() {
        open_first_welcome(cx);
    } else {
        open_paths(paths, cx);
    }
    cx.spawn(async move |cx| {
        while let Some(urls) = urls.next().await {
            cx.update(|cx| {
                cx.activate(true);
                open_paths(file_paths(&urls), cx);
            });
        }
    })
    .detach();
}

/// `file://` の URL のパス。ほかの URL は開けないので除く。
fn file_paths(urls: &[String]) -> Vec<PathBuf> {
    urls.iter()
        .filter_map(|url| uri::to_path(&Uri::from_str(url).ok()?))
        .collect()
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
        tr_format!(
            "{path} がありません",
            "{path} doesn't exist",
            "{path}이(가) 없습니다"
        )
    } else {
        tr_format!(
            "{path} を開けません（{error}）",
            "Couldn't open {path} ({error})",
            "{path}을(를) 열 수 없습니다({error})"
        )
    }
}

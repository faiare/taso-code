//! ディレクトリの中の変更を、OS の通知（macOS は `FSEvents`）で知る。
//!
//! 走査はしない。続けて起きた変更は少し待ってまとめ、ためるパスの数にも上限を置くので、
//! ビルドのように大量のファイルが変わっても、メモリと処理は頭打ちになる。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Context, EventEmitter, Global, Task};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher as _};

/// 最初の変更から、まとめて知らせるまで待つ時間。
const SETTLE: Duration = Duration::from_millis(200);

/// まとめて覚えるパスの上限。超えたら「すべて読み直す」に切り替える。
const MAX_PATHS: usize = 2_000;

/// 見張ってよいことの印。
struct Enabled;

impl Global for Enabled {}

/// 見張りを使えるようにする。呼ばなければ、`FileWatcher` は何も知らせない。
///
/// OS の通知は GPUI の外のスレッドから届き、GPUI のテストはそれを許さない。見張りを
/// 確かめるテストだけが、`allow_parking` とあわせて呼ぶ。
pub fn init(cx: &mut App) {
    cx.set_global(Enabled);
}

/// まとめた変更。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileChanges {
    paths: BTreeSet<PathBuf>,
    rescan: bool,
}

impl FileChanges {
    /// 追加・変更・削除されたパス。すべて読み直すべきなら空。
    pub fn paths(&self) -> &BTreeSet<PathBuf> {
        &self.paths
    }

    /// 取りこぼしたか多すぎて、どこが変わったかを言えない。
    pub fn needs_rescan(&self) -> bool {
        self.rescan
    }

    fn is_empty(&self) -> bool {
        self.paths.is_empty() && !self.rescan
    }

    fn add(&mut self, path: PathBuf) {
        if self.rescan {
            return;
        }
        self.paths.insert(path);
        if self.paths.len() > MAX_PATHS {
            self.request_rescan();
        }
    }

    fn request_rescan(&mut self) {
        self.rescan = true;
        self.paths.clear();
    }

    #[cfg(test)]
    pub fn of(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        let mut changes = Self::default();
        for path in paths {
            changes.add(path);
        }
        changes
    }
}

/// 1 つのディレクトリの中を、子孫まで見張る。落とすと見張りをやめる。
pub struct FileWatcher {
    _task: Task<()>,
}

impl EventEmitter<FileChanges> for FileWatcher {}

impl FileWatcher {
    pub fn new(dir: PathBuf, cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<Enabled>() {
            return Self {
                _task: Task::ready(()),
            };
        }
        let pending = Arc::new(Mutex::new(FileChanges::default()));
        let (signal, mut signaled) = mpsc::channel(1);
        let started = cx.background_spawn({
            let pending = pending.clone();
            async move { start(&dir, pending, signal) }
        });
        let task = cx.spawn(async move |this, cx| {
            // 見張りは、このタスクが終わる（落とされる）まで続く。
            let _watcher = match started.await {
                Ok(watcher) => watcher,
                Err(error) => {
                    eprintln!("ファイルの変更を見張れません: {error}");
                    return;
                }
            };
            while signaled.next().await.is_some() {
                cx.background_executor().timer(SETTLE).await;
                let changes = std::mem::take(&mut *lock(&pending));
                if changes.is_empty() {
                    continue;
                }
                if this.update(cx, |_, cx| cx.emit(changes)).is_err() {
                    break;
                }
            }
        });
        Self { _task: task }
    }
}

fn lock(pending: &Mutex<FileChanges>) -> MutexGuard<'_, FileChanges> {
    pending.lock().unwrap_or_else(PoisonError::into_inner)
}

fn start(
    dir: &Path,
    pending: Arc<Mutex<FileChanges>>,
    mut signal: mpsc::Sender<()>,
) -> notify::Result<RecommendedWatcher> {
    // 通知はシンボリックリンクを解決したパスで届くので、渡されたパスの形に戻す。
    let real = dir.canonicalize()?;
    let shown = dir.to_path_buf();
    let mut watcher = notify::recommended_watcher({
        let real = real.clone();
        move |event: notify::Result<Event>| {
            {
                let mut pending = lock(&pending);
                record(&mut pending, event, &real, &shown);
                if pending.is_empty() {
                    return;
                }
            }
            // いっぱいなら、まだ受け取られていない知らせがある。
            signal.try_send(()).ok();
        }
    })?;
    watcher.watch(&real, RecursiveMode::Recursive)?;
    Ok(watcher)
}

/// `event` を `changes` に足す。`real` の中のパスは、`shown` の中のパスにする。
fn record(changes: &mut FileChanges, event: notify::Result<Event>, real: &Path, shown: &Path) {
    let Ok(event) = event else {
        changes.request_rescan();
        return;
    };
    if event.need_rescan() {
        changes.request_rescan();
        return;
    }
    // 読んだだけなら、何も変わっていない。
    if event.kind.is_access() {
        return;
    }
    for path in event.paths {
        let path = match path.strip_prefix(real) {
            // 空のパスをつなぐと、末尾に `/` が付いてしまう。
            Ok(relative) if relative.as_os_str().is_empty() => shown.to_path_buf(),
            Ok(relative) => shown.join(relative),
            Err(_) => path,
        };
        changes.add(path);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::{AppContext as _, TestAppContext};
    use notify::event::{AccessKind, CreateKind, Flag};
    use notify::{Event, EventKind};

    use super::{FileChanges, FileWatcher, MAX_PATHS, SETTLE, record};

    const REAL: &str = "/private/var/proj";
    const SHOWN: &str = "/var/proj";

    fn recorded(event: notify::Result<Event>) -> FileChanges {
        let mut changes = FileChanges::default();
        record(&mut changes, event, Path::new(REAL), Path::new(SHOWN));
        changes
    }

    fn created(path: &str) -> Event {
        Event::new(EventKind::Create(CreateKind::File)).add_path(PathBuf::from(path))
    }

    #[test]
    fn real_paths_are_recorded_as_the_shown_paths() {
        let event = created("/private/var/proj/src/a.rs")
            .add_path(PathBuf::from(REAL))
            .add_path(PathBuf::from("/other/b.rs"));

        let changes = recorded(Ok(event));

        // `Path` の比較は末尾の `/` を無視するので、文字列で比べる。
        let paths: Vec<_> = changes
            .paths()
            .iter()
            .map(|path| path.to_str().unwrap())
            .collect();
        assert_eq!(paths, ["/other/b.rs", SHOWN, "/var/proj/src/a.rs"]);
        assert!(!changes.needs_rescan());
    }

    #[test]
    fn events_that_only_read_are_ignored() {
        let event = Event::new(EventKind::Access(AccessKind::Read))
            .add_path(PathBuf::from("/private/var/proj/a.rs"));

        assert_eq!(recorded(Ok(event)), FileChanges::default());
    }

    #[test]
    fn a_watch_error_asks_for_a_rescan() {
        let changes = recorded(Err(notify::Error::generic("boom")));

        assert!(changes.needs_rescan());
        assert!(changes.paths().is_empty());
    }

    #[test]
    fn a_rescan_notice_asks_for_a_rescan() {
        let event = Event::new(EventKind::Other).set_flag(Flag::Rescan);

        assert!(recorded(Ok(event)).needs_rescan());
    }

    #[test]
    fn too_many_paths_turn_into_a_rescan_that_holds_no_paths() {
        let path = |n: usize| PathBuf::from(format!("/proj/{n}"));

        let full = FileChanges::of((0..MAX_PATHS).map(path));
        assert!(!full.needs_rescan());
        assert_eq!(full.paths().len(), MAX_PATHS);

        // あふれた後に足したパスも、ためない。
        let over = FileChanges::of((0..MAX_PATHS + 10).map(path));
        assert!(over.needs_rescan());
        assert!(over.paths().is_empty());
    }

    #[gpui_kit::test]
    fn creating_a_file_is_reported_as_a_change(cx: &mut TestAppContext) {
        // 通知は GPUI の外のスレッドから届く。
        cx.executor().allow_parking();
        cx.update(super::init);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let watcher = cx.new(|cx| FileWatcher::new(root, cx));
        let received = Rc::new(RefCell::new(Vec::<FileChanges>::new()));
        let sink = received.clone();
        cx.update(|cx| {
            cx.subscribe(&watcher, move |_, changes: &FileChanges, _| {
                sink.borrow_mut().push(changes.clone());
            })
            .detach();
        });
        // 見張りが始まってから、ファイルを作る。
        cx.run_until_parked();
        let path = dir.path().join("new.txt");

        fs::write(&path, "hello").unwrap();

        for _ in 0..500 {
            // まとめて知らせるまでの待ちは、テストの時計では自分で進める。
            cx.executor().advance_clock(SETTLE);
            cx.run_until_parked();
            if received
                .borrow()
                .iter()
                .any(|changes| changes.paths().contains(&path))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out: {:?}", received.borrow());
    }
}

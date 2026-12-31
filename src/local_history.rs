//! ローカル履歴。編集の途中の内容を残し、後から見比べて戻せるようにする。
//!
//! [`LocalHistory`] はプロジェクトごとの受け口で、内容が失われうる処理（保存・外での変更の読み直し・
//! まとまった書き換え・削除・`git` の操作）が、その直前に呼ぶ。どのファイルを残すかもここで決める。
//! 版はアプリのデータディレクトリに置く（[`store`]）。残せなくても、呼んだ側の処理は止めない。
//!
//! ディスクを読み書きするので、`cx` を取らないメソッドはバックグラウンドで呼ぶ。

mod secrets;
mod store;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{App, Entity, Subscription};

use store::{LIMITS, Snapshot, Store};
pub use store::{Reason, Version};

use crate::exclusions::{ExcludedDirs, Exclusions};
use crate::file_ops::{FileOperation, rebase};
use crate::git::{Operation, Repository, ResetMode};
use crate::git_state::{GitState, Loaded};
use crate::{app_data, document, shutdown};

/// 残すファイルの大きさの上限。
const MAX_BYTES: u64 = 1024 * 1024;

/// 自動保存と、外での変更の読み直しで、同じファイルの版を残す間隔（ミリ秒）。
const INTERVAL: i64 = 2 * 60 * 1000;

/// 1 度にまとめて残すファイルの数と、大きさの合計の上限。大きなディレクトリの削除などを、
/// いつまでも待たせず、ほかの版を押し出さないようにする。
const BATCH_FILES: usize = 500;
const BATCH_BYTES: usize = 32 * 1024 * 1024;

/// ディレクトリの中から残すファイルを探すときに、調べる数の上限。
const SCAN_LIMIT: usize = 20_000;

/// 1 つのプロジェクトのローカル履歴。複製は同じものを指す。
#[derive(Clone)]
pub struct LocalHistory(Arc<Inner>);

struct Inner {
    root: PathBuf,
    store: Store,
    scope: Mutex<Scope>,
    throttle: Mutex<Throttle>,
}

/// 残すファイルを決めるのに要る、プロジェクトの様子。
#[derive(Clone, Default)]
struct Scope {
    excluded: ExcludedDirs,
    /// 読み終えた Git の様子。制限モードや、読み終えるまでは `None`。
    git: Option<(Repository, Arc<Loaded>)>,
}

impl LocalHistory {
    /// `root` のプロジェクトのもの。データディレクトリがなければ `None`（残さない）。
    pub fn new(root: PathBuf, cx: &App) -> Option<Self> {
        let dir = app_data::file("local-history", cx)?;
        Some(Self::at(dir, root))
    }

    fn at(dir: PathBuf, root: PathBuf) -> Self {
        Self(Arc::new(Inner {
            root,
            store: Store::new(dir, LIMITS),
            scope: Mutex::default(),
            throttle: Mutex::default(),
        }))
    }

    /// 除外するディレクトリを `exclusions` に合わせる。
    pub fn follow_exclusions(&self, exclusions: &Entity<Exclusions>, cx: &mut App) -> Subscription {
        let this = self.clone();
        let sync = move |exclusions: Entity<Exclusions>, cx: &mut App| {
            this.scope().excluded = exclusions.read(cx).excluded().clone();
        };
        sync(exclusions.clone(), cx);
        cx.observe(exclusions, sync)
    }

    /// 無視するファイルを `git` に合わせる。
    pub fn follow_git(&self, git: &Entity<GitState>, cx: &mut App) -> Subscription {
        let this = self.clone();
        let sync = move |git: Entity<GitState>, cx: &mut App| {
            let git = git.read(cx);
            // 1 度も読み終えていない間は、どのファイルも無視していないように見える。
            if git.full_reloads() > 0 {
                this.scope().git = Some((git.repository().clone(), git.loaded().clone()));
            }
        };
        sync(git.clone(), cx);
        cx.observe(git, sync)
    }

    /// Git を使えなくなった（信頼を取り消した）。
    pub fn forget_git(&self) {
        self.scope().git = None;
    }

    /// `path` を保存する直前に、ディスクの内容 `current` を残す。続けての保存では間隔を空ける。
    /// `overwrites_others` は、外で変えられた内容を上書きするか（必ず残す）。
    pub fn before_save(&self, path: &Path, current: &str, overwrites_others: bool) {
        let now = now();
        if self.throttle().on_save(path, now, overwrites_others) {
            self.keep_text(path, current, Reason::Save, now);
        }
    }

    /// 外で変えられた `path` を読み直す直前に、開いていた本文 `text` を残す。書き足され続ける
    /// ファイルで増えないよう、読み直しだけが続く間は間隔を空ける。
    pub fn before_reload(&self, path: PathBuf, text: &str, cx: &App) {
        // 大きなログを、読み直すたびに複製しない。
        if text.len() as u64 <= MAX_BYTES && self.throttle().on_reload(&path, now()) {
            self.keep_later(path, text.to_owned(), Reason::External, cx);
        }
    }

    /// `path` の内容 `text` を、バックグラウンドで必ず残す。
    pub fn keep_later(&self, path: PathBuf, text: String, reason: Reason, cx: &App) {
        let this = self.clone();
        let writing = shutdown::of(cx).hold();
        cx.background_executor()
            .spawn(async move {
                let _writing = writing;
                this.keep_text(&path, &text, reason, now());
            })
            .detach();
    }

    /// `path` の内容 `text` を必ず残す。
    pub fn keep(&self, path: &Path, text: &str, reason: Reason) {
        self.keep_text(path, text, reason, now());
    }

    fn keep_text(&self, path: &Path, text: &str, reason: Reason, now: i64) {
        let scope = self.scope().clone();
        if !is_worth_keeping(text) || !self.allows(&scope, path) {
            return;
        }
        let snapshot = Snapshot {
            path: path.to_path_buf(),
            text: text.to_owned(),
            reason,
        };
        if let Err(error) = self.0.store.record([snapshot], now) {
            // 次の保存で、もう一度残す。
            self.throttle().forget(path);
            report(&error);
        }
    }

    /// ディスクのファイル `paths` を残す。
    fn keep_files(&self, paths: impl IntoIterator<Item = PathBuf>, reason: Reason) {
        let scope = self.scope().clone();
        let mut bytes = 0;
        let snapshots = paths
            .into_iter()
            .filter_map(|path| {
                // 名前付きパイプなどを開くと、相手を待って止まってしまう。
                let found = fs::metadata(&path).ok()?;
                if !found.is_file() || found.len() > MAX_BYTES || !self.allows(&scope, &path) {
                    return None;
                }
                let text = document::load(&path)
                    .ok()
                    .filter(|text| is_worth_keeping(text))?;
                Some(Snapshot { path, text, reason })
            })
            .take(BATCH_FILES)
            .take_while(|snapshot| {
                bytes += snapshot.text.len();
                bytes <= BATCH_BYTES
            });
        if let Err(error) = self.0.store.record(snapshots, now()) {
            report(&error);
        }
    }

    /// まとめて行う `operations` の直前に、書き換えるか消すファイルを残す。
    pub fn before_file_operations(&self, operations: &[FileOperation]) {
        let mut renames = Vec::new();
        let mut rewritten = Vec::new();
        for operation in operations {
            match operation {
                FileOperation::Rename { from, to } => renames.push((from, to)),
                FileOperation::Rewrite(rewrite) => {
                    // 先に移すものは、まだ前の場所にある。
                    let mut path = rewrite.path().to_path_buf();
                    for (from, to) in renames.iter().rev() {
                        path = rebase(&path, to, from).unwrap_or(path);
                    }
                    rewritten.push(path);
                }
                FileOperation::Trash(path) => {
                    self.keep_files(self.files_in(path), Reason::Delete);
                }
                FileOperation::CreateFile(_)
                | FileOperation::CreateDirectory(_)
                | FileOperation::CopyInto { .. } => {}
            }
        }
        self.keep_files(rewritten, Reason::Rewrite);
    }

    /// 済んだ操作に合わせて、移したファイルの版を付け替える。
    pub fn after_file_operations<'a>(&self, done: impl IntoIterator<Item = &'a FileOperation>) {
        for operation in done {
            // プロジェクトの外へ移したものは、元の場所に戻せるように残す。
            if let FileOperation::Rename { from, to } = operation
                && to.starts_with(&self.0.root)
                && let Err(error) = self.0.store.renamed(from, to, now())
            {
                report(&error);
            }
        }
    }

    /// `operation` の直前に、失われうるコミットしていない変更を残す。コミットした内容は、Git から
    /// 戻せるので残さない。
    pub fn before_git(&self, repository: &Repository, operation: &Operation) {
        let targets = match touched_by(operation) {
            Touched::Nothing => return,
            Touched::Paths(paths) => Some(paths),
            Touched::Everything => None,
        };
        // 読めなければ `git` の操作も失敗するので、ここでは知らせない。
        let Ok(changes) = repository.changes() else {
            return;
        };
        let mut seen = HashSet::new();
        let paths: Vec<PathBuf> = changes
            .staged()
            .iter()
            .chain(changes.unstaged())
            .chain(changes.conflicts())
            .filter(|file| targets.as_ref().is_none_or(|targets| file.is_in(targets)))
            .map(|file| repository.full_path(file.path()))
            .filter(|path| seen.insert(path.clone()))
            .collect();
        self.keep_files(paths, Reason::Git);
    }

    /// `path` の版。新しい順。
    pub fn versions(&self, path: &Path) -> io::Result<Vec<Version>> {
        self.0.store.versions(path, now())
    }

    /// 版があって、いまはディスクにないファイルの、それぞれ最も新しい版。新しい順。
    pub fn deleted(&self) -> io::Result<Vec<Version>> {
        let mut versions = self.0.store.latest_in(&self.0.root, now())?;
        versions.retain(|version| {
            fs::symlink_metadata(version.path()).is_err_and(|error| is_missing(&error))
        });
        Ok(versions)
    }

    /// なくなったファイルを、`version` の内容で同じ場所に作る。ほかのものがあれば上書きしない。
    pub fn restore_file(&self, version: &Version) -> Result<(), RestoreFileError> {
        let path = version.path();
        let text = self.text(version)?;
        let root = self.0.root.canonicalize()?;
        // ディレクトリがリンクに変わっていたら、その先には作らない。
        let existing = path
            .ancestors()
            .skip(1)
            .find_map(|dir| dir.canonicalize().ok());
        if !existing.is_some_and(|dir| dir.starts_with(&root)) {
            return Err(RestoreFileError::Outside);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::File::create_new(path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => RestoreFileError::Exists,
            _ => RestoreFileError::Io(error),
        })?;
        file.write_all(text.as_bytes()).map_err(|error| {
            // いま作ったばかりのファイルなので、途中まで書いたまま残さない。
            fs::remove_file(path).ok();
            RestoreFileError::Io(error)
        })
    }

    pub fn text(&self, version: &Version) -> io::Result<String> {
        self.0.store.text(version)
    }

    pub fn root(&self) -> &Path {
        &self.0.root
    }

    /// `path` を残してよいか。
    fn allows(&self, scope: &Scope, path: &Path) -> bool {
        let root = &self.0.root;
        if path.to_str().is_none() || !path.starts_with(root) {
            return false;
        }
        // リンクなら、その先のファイルとしても確かめる。消えたファイルは、あったディレクトリで見る。
        let real = path.canonicalize().or_else(|error| {
            let parent = path.parent().ok_or(error)?.canonicalize()?;
            Ok::<_, io::Error>(parent.join(path.file_name().unwrap_or_default()))
        });
        let Some(real) = real.ok().and_then(|real| {
            let inside = real.strip_prefix(root.canonicalize().ok()?).ok()?;
            Some(root.join(inside))
        }) else {
            return false;
        };
        [path, &real].into_iter().all(|path| {
            !secrets::is_secret_path(path.strip_prefix(root).unwrap_or(path))
                && !scope.excluded.contains(path)
                && !self.may_be_ignored(scope, path)
        })
    }

    /// Git が `path` を無視しているか、無視しているかを確かめられないか。
    fn may_be_ignored(&self, scope: &Scope, path: &Path) -> bool {
        let is_git_file = |part: Component| part.as_os_str().eq_ignore_ascii_case(".git");
        if path.components().any(is_git_file) {
            return true;
        }
        let in_repository = |dir: &Path| fs::symlink_metadata(dir.join(".git")).is_ok();
        let parents = path.ancestors().skip(1);
        match &scope.git {
            // 中にある別のリポジトリ（サブモジュールなど）の設定は、読んだ様子に出ない。
            Some((repository, loaded)) => {
                parents
                    .take_while(|dir| *dir != self.0.root)
                    .any(in_repository)
                    || repository
                        .repo_path(path)
                        .is_none_or(|path| loaded.tree_status().is_ignored(&path))
            }
            None => parents.into_iter().any(in_repository),
        }
    }

    /// `path` のファイルか、ディレクトリ `path` の中のファイル。リンクはたどらない。
    fn files_in(&self, path: &Path) -> Vec<PathBuf> {
        let scope = self.scope().clone();
        let mut files = Vec::new();
        let mut scanned = 0;
        let mut waiting = vec![path.to_path_buf()];
        while let Some(path) = waiting.pop() {
            scanned += 1;
            if scanned > SCAN_LIMIT {
                break;
            }
            let Ok(found) = fs::symlink_metadata(&path) else {
                continue;
            };
            if found.is_file() {
                files.push(path);
            } else if found.is_dir() && self.allows(&scope, &path) {
                let entries = fs::read_dir(&path).into_iter().flatten().flatten();
                waiting.extend(entries.take(SCAN_LIMIT).map(|entry| entry.path()));
            }
        }
        files
    }

    fn scope(&self) -> MutexGuard<'_, Scope> {
        self.0.scope.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn throttle(&self) -> MutexGuard<'_, Throttle> {
        self.0
            .throttle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// なくなったファイルを作り直せない理由。
#[derive(Debug)]
pub enum RestoreFileError {
    /// 同じ場所に、ほかのものがある。
    Exists,
    /// 元の場所が、プロジェクトの外になっている。
    Outside,
    Io(io::Error),
}

impl From<io::Error> for RestoreFileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// ファイルごとに、最後に版を残した時刻。
#[derive(Default)]
struct Throttle(HashMap<PathBuf, Kept>);

struct Kept {
    at: i64,
    /// その後に、エディタで保存したか。
    saved_since: bool,
}

impl Kept {
    /// 時計が戻ったときも、間隔が過ぎたものとする。
    fn is_recent(&self, now: i64) -> bool {
        (0..INTERVAL).contains(&(now - self.at))
    }
}

impl Throttle {
    /// 保存の直前の内容を残すか。
    fn on_save(&mut self, path: &Path, now: i64, always: bool) -> bool {
        let keeps = always || !self.0.get(path).is_some_and(|kept| kept.is_recent(now));
        if keeps {
            let kept = Kept {
                at: now,
                saved_since: true,
            };
            self.0.insert(path.to_path_buf(), kept);
        } else if let Some(kept) = self.0.get_mut(path) {
            kept.saved_since = true;
        }
        keeps
    }

    /// 読み直しの直前の内容を残すか。
    fn on_reload(&mut self, path: &Path, now: i64) -> bool {
        let keeps = !self
            .0
            .get(path)
            .is_some_and(|kept| kept.is_recent(now) && !kept.saved_since);
        if keeps {
            let kept = Kept {
                at: now,
                saved_since: false,
            };
            self.0.insert(path.to_path_buf(), kept);
        }
        keeps
    }

    fn forget(&mut self, path: &Path) {
        self.0.remove(path);
    }
}

/// `git` の操作が、作業ツリーで書き換えうるファイル。
#[derive(Debug, PartialEq)]
enum Touched {
    Nothing,
    /// リポジトリの最上位からの、ファイルかディレクトリのパス。
    Paths(Vec<String>),
    Everything,
}

fn touched_by(operation: &Operation) -> Touched {
    match operation {
        Operation::Discard { paths } => Touched::Paths(paths.clone()),
        Operation::TakeSide { path, .. } => Touched::Paths(vec![path.clone()]),
        Operation::Checkout { .. }
        | Operation::CheckoutRemote { .. }
        | Operation::CheckoutRevision { .. }
        | Operation::CreateBranch { checkout: true, .. }
        | Operation::Merge { .. }
        | Operation::Rebase { .. }
        | Operation::InteractiveRebase(_)
        | Operation::Pull
        | Operation::CherryPick { .. }
        | Operation::Revert { .. }
        | Operation::Reset {
            mode: ResetMode::Hard,
            ..
        }
        | Operation::StashPush { .. }
        | Operation::StashApply { .. }
        | Operation::StashPop { .. }
        | Operation::Continue(_)
        | Operation::Abort(_) => Touched::Everything,
        Operation::CreateBranch { .. }
        | Operation::RenameBranch { .. }
        | Operation::DeleteBranch { .. }
        | Operation::DeleteRemoteBranch { .. }
        | Operation::Push { .. }
        | Operation::UpdateBranch { .. }
        | Operation::Fetch
        | Operation::CreateTag { .. }
        | Operation::Reset { .. }
        | Operation::Stage { .. }
        | Operation::Unstage { .. }
        | Operation::StageLines(_)
        | Operation::Commit { .. }
        | Operation::StashDrop { .. } => Touched::Nothing,
    }
}

/// 空の内容は、戻すまでもない。
fn is_worth_keeping(text: &str) -> bool {
    !text.is_empty() && text.len() as u64 <= MAX_BYTES && !secrets::has_private_key(text)
}

fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn report(error: &io::Error) {
    eprintln!("ローカル履歴を残せません: {error}");
}

/// いまの時刻（UNIX 時間のミリ秒）。
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use gpui_kit::{AppContext as _, TestAppContext};

    use super::{
        INTERVAL, LocalHistory, MAX_BYTES, Reason, RestoreFileError, Throttle, Touched, touched_by,
    };
    use crate::exclusions::ExcludedDirs;
    use crate::file_ops::FileOperation;
    use crate::git::test_repo::{commit, init};
    use crate::git::{Operation, Repository, ResetMode};
    use crate::git_state::GitState;
    use crate::rewrite::Rewrite;

    fn history(data: &tempfile::TempDir, root: &Path) -> LocalHistory {
        LocalHistory::at(data.path().join("local-history"), root.to_path_buf())
    }

    fn texts(history: &LocalHistory, path: &Path) -> Vec<String> {
        let versions = history.versions(path).unwrap();
        versions
            .iter()
            .map(|version| history.text(version).unwrap())
            .collect()
    }

    fn write(path: &Path, text: &str) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        path.to_path_buf()
    }

    #[test]
    fn saves_in_a_row_are_kept_at_intervals() {
        let path = Path::new("/p/a");
        let mut throttle = Throttle::default();
        assert!(throttle.on_save(path, 0, false));
        assert!(!throttle.on_save(path, INTERVAL - 1, false));
        assert!(throttle.on_save(path, INTERVAL - 1, true));
        assert!(!throttle.on_save(path, INTERVAL, false));
        assert!(throttle.on_save(path, 2 * INTERVAL, false));
        // 時計が戻った。
        assert!(throttle.on_save(path, 0, false));
        assert!(throttle.on_save(Path::new("/p/b"), 0, false));
    }

    #[test]
    fn what_was_saved_is_kept_before_reloading_but_a_growing_log_is_not() {
        let path = Path::new("/p/a");
        let mut throttle = Throttle::default();
        assert!(throttle.on_reload(path, 0));
        assert!(!throttle.on_reload(path, 1));
        assert!(!throttle.on_save(path, 2, false));
        assert!(throttle.on_reload(path, 3));
        assert!(!throttle.on_reload(path, 4));
        assert!(throttle.on_reload(path, 3 + INTERVAL));
    }

    #[test]
    fn only_ordinary_files_of_the_project_are_kept() {
        let data = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let history = history(&data, root);
        history.scope().excluded = ExcludedDirs::of([root.join("target")]);
        let keep = |path: &Path, text: &str| {
            history.keep(path, text, Reason::Save);
            !texts(&history, path).is_empty()
        };

        assert!(keep(&write(&root.join("a.txt"), "a"), "a"));
        assert!(!keep(&write(&root.join("empty.txt"), ""), ""));
        assert!(!keep(&write(&root.join(".env"), "KEY=1"), "KEY=1"));
        assert!(!keep(&write(&root.join("target/a.txt"), "a"), "a"));
        assert!(!keep(&write(&root.join(".git/config"), "a"), "a"));
        assert!(!keep(&write(&outside.path().join("a.txt"), "a"), "a"));
        let large = "a".repeat(usize::try_from(MAX_BYTES).unwrap() + 1);
        assert!(!keep(&root.join("a2.txt"), &large));
        fs::remove_dir_all(root.join(".git")).unwrap();

        // リンクは、その先で決める。
        write(&outside.path().join("b.txt"), "b");
        symlink(outside.path().join("b.txt"), root.join("out.txt")).unwrap();
        symlink(root.join(".env"), root.join("env.txt")).unwrap();
        symlink(root.join("a.txt"), root.join("in.txt")).unwrap();
        assert!(!keep(&root.join("out.txt"), "b"));
        assert!(!keep(&root.join("env.txt"), "KEY=1"));
        assert!(keep(&root.join("in.txt"), "a"));

        // Git を読めていないリポジトリでは、無視しているか分からないので残さない。
        write(&root.join("nested/.git/HEAD"), "");
        assert!(!keep(&write(&root.join("nested/a.txt"), "a"), "a"));
    }

    #[test]
    fn deleting_a_directory_keeps_its_files_without_following_links() {
        let data = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let history = history(&data, root);
        let deep = write(&root.join("src/deep/a.txt"), "a");
        let binary = root.join("src/b.bin");
        fs::write(&binary, [0, 1, 2]).unwrap();
        let other = write(&root.join("other/c.txt"), "c");
        symlink(root.join("other"), root.join("src/link")).unwrap();

        history.before_file_operations(&[FileOperation::Trash(root.join("src"))]);
        assert_eq!(history.deleted().unwrap().len(), 0);
        fs::remove_dir_all(root.join("src")).unwrap();

        let deleted = history.deleted().unwrap();
        assert_eq!(deleted.len(), 1);
        assert_eq!(deleted[0].path(), deep);
        assert_eq!(deleted[0].reason(), Reason::Delete);
        assert_eq!(texts(&history, &other), [""; 0]);
    }

    #[test]
    fn a_file_moved_and_rewritten_at_once_keeps_its_history() {
        let data = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let history = history(&data, root);
        let (from, to) = (root.join("a"), root.join("b"));
        write(&from.join("x.txt"), "old");
        let rewrite = Rewrite::new(to.join("x.txt"), "old", vec![(0..3, "new".into())])
            .unwrap()
            .unwrap();
        let operations = [
            FileOperation::Rename {
                from: from.clone(),
                to: to.clone(),
            },
            FileOperation::Rewrite(rewrite),
        ];

        history.before_file_operations(&operations);
        assert_eq!(texts(&history, &from.join("x.txt")), ["old"]);
        for operation in &operations {
            operation.run().unwrap();
        }
        history.after_file_operations(&operations);

        assert_eq!(texts(&history, &to.join("x.txt")), ["old"]);
        assert_eq!(texts(&history, &from.join("x.txt")), [""; 0]);
    }

    #[test]
    fn a_deleted_file_comes_back_without_overwriting_another() {
        let data = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let history = history(&data, root);
        let path = write(&root.join("src/a.txt"), "old");
        history.keep(&path, "old", Reason::Delete);
        fs::remove_dir_all(root.join("src")).unwrap();
        let version = history.deleted().unwrap().remove(0);

        history.restore_file(&version).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        write(&path, "another");
        let error = history.restore_file(&version).unwrap_err();
        assert!(matches!(error, RestoreFileError::Exists));
        assert_eq!(fs::read_to_string(&path).unwrap(), "another");

        fs::remove_dir_all(root.join("src")).unwrap();
        symlink(outside.path(), root.join("src")).unwrap();
        let error = history.restore_file(&version).unwrap_err();
        assert!(matches!(error, RestoreFileError::Outside));
        assert!(!outside.path().join("a.txt").exists());
    }

    #[gpui_kit::test]
    fn uncommitted_changes_are_kept_before_git_overwrites_them(cx: &mut TestAppContext) {
        let data = tempfile::tempdir().unwrap();
        let dir = init();
        let root = dir.path();
        write(&root.join(".gitignore"), "*.log\n");
        commit(root, "clean.txt", "Second");
        let changed = write(&root.join("README.md"), "changed\n");
        let untracked = write(&root.join("new.txt"), "new\n");
        let ignored = write(&root.join("a.log"), "log\n");
        let history = history(&data, root);
        let repository = Repository::discover(root).unwrap();

        // 読み終えるまでは、無視しているファイルを見分けられない。
        history.keep(&changed, "early", Reason::Save);
        assert_eq!(texts(&history, &changed), [""; 0]);

        let git = cx.new(|cx| GitState::new(repository.clone(), cx));
        let _following = cx.update(|cx| history.follow_git(&git, cx));
        cx.run_until_parked();
        let discard = Operation::Discard {
            paths: vec!["README.md".into()],
        };
        history.before_git(&repository, &discard);
        assert_eq!(texts(&history, &changed), ["changed\n"]);
        assert_eq!(texts(&history, &untracked), [""; 0]);

        history.before_git(&repository, &Operation::Pull);
        assert_eq!(texts(&history, &untracked), ["new\n"]);
        assert_eq!(texts(&history, &root.join("clean.txt")), [""; 0]);
        history.keep(&ignored, "log\n", Reason::Save);
        assert_eq!(texts(&history, &ignored), [""; 0]);

        // 信頼を取り消したら、また見分けられなくなる。
        history.forget_git();
        history.keep(&changed, "later", Reason::Save);
        assert_eq!(texts(&history, &changed), ["changed\n"]);
    }

    #[test]
    fn only_operations_that_change_the_working_tree_keep_versions() {
        let reset = |mode| Operation::Reset {
            rev: "HEAD".into(),
            mode,
        };
        assert_eq!(touched_by(&reset(ResetMode::Hard)), Touched::Everything);
        assert_eq!(touched_by(&reset(ResetMode::Mixed)), Touched::Nothing);
        assert_eq!(touched_by(&Operation::Fetch), Touched::Nothing);
    }
}

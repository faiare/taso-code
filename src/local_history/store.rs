//! ローカル履歴の置き場所と、その読み書き。
//!
//! 置き場所には、版の一覧の `index`（1 行に 1 つの JSON。古い順）と、中身を置く `blobs/` がある。中身の
//! ファイルの名前は SHA-256 で、同じ内容は 1 つしか置かない。一覧はメモリに持たず、変えるたびに、
//! ほかのウィンドウやプロセスと同時に変えないようロックを取って読み直す。
//!
//! ディスクを読み書きするので、バックグラウンドで使う。

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::app_data::write_atomically;
use crate::file_ops::rebase;
use crate::localization::tr;

const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;

/// 残す量と期間の上限。超えたら、古い版から消す。
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// 版の数の合計。
    versions: usize,
    /// 1 つのファイルの版の数。
    versions_per_file: usize,
    /// 中身の大きさの合計（同じ内容は 1 度だけ数える）。
    bytes: u64,
    /// 残しておく時間（ミリ秒）。
    age: i64,
}

pub const LIMITS: Limits = Limits {
    versions: 10_000,
    versions_per_file: 200,
    bytes: 200 * 1024 * 1024,
    age: 30 * 24 * 60 * 60 * 1000,
};

/// 版を残したきっかけ。どれも、その直前の内容を残す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    Save,
    /// 外での変更の読み直し。
    External,
    /// 一括置換や名前の変更などの、まとまった書き換え。
    Rewrite,
    Delete,
    Git,
    /// 前の版に戻す操作。
    Restore,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Save => tr!("保存の前", "Before saving", "저장 전"),
            Self::External => tr!(
                "外での変更の前",
                "Before an external change",
                "외부 변경 전"
            ),
            Self::Rewrite => tr!("一括の書き換えの前", "Before a bulk edit", "일괄 수정 전"),
            Self::Delete => tr!("削除の前", "Before deletion", "삭제 전"),
            Self::Git => tr!("Git の操作の前", "Before a Git action", "Git 작업 전"),
            Self::Restore => tr!("戻す操作の前", "Before restoring", "되돌리기 전"),
        }
    }
}

/// 残す内容。
pub struct Snapshot {
    pub path: PathBuf,
    pub text: String,
    pub reason: Reason,
}

/// 残してある版。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    /// 残した時刻（UNIX 時間のミリ秒）。
    time: i64,
    reason: Reason,
    bytes: u64,
    /// 中身の SHA-256。
    hash: String,
    path: PathBuf,
}

impl Version {
    pub fn time(&self) -> i64 {
        self.time
    }

    pub fn reason(&self) -> Reason {
        self.reason
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 同じファイルの、同じ内容か。
    pub fn is_same_contents(&self, other: &Self) -> bool {
        self.path == other.path && self.hash == other.hash
    }
}

#[derive(Debug)]
pub struct Store {
    dir: PathBuf,
    limits: Limits,
    /// どの版からも指されない中身を、このアプリの起動中に片付けたか。書いている途中でアプリが
    /// 終わると残る。
    swept: AtomicBool,
}

impl Store {
    /// `dir` を置き場所にする。ディスクには触れない。
    pub fn new(dir: PathBuf, limits: Limits) -> Self {
        Self {
            dir,
            limits,
            swept: AtomicBool::new(false),
        }
    }

    /// `snapshots` を時刻 `now` の版として残し、上限を超えた古い版を消す。直前の版と同じ内容なら、
    /// 足さずに、その版の時刻ときっかけを新しくする。
    pub fn record(
        &self,
        snapshots: impl IntoIterator<Item = Snapshot>,
        now: i64,
    ) -> io::Result<()> {
        let mut snapshots = snapshots.into_iter().peekable();
        if snapshots.peek().is_none() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let mut versions = self.read_index()?;
        let mut latest: HashMap<PathBuf, usize> = versions
            .iter()
            .enumerate()
            .map(|(ix, version)| (version.path.clone(), ix))
            .collect();
        for snapshot in snapshots {
            let hash = hash_of(&snapshot.text);
            let version = Version {
                time: now,
                reason: snapshot.reason,
                bytes: snapshot.text.len() as u64,
                hash,
                path: snapshot.path,
            };
            self.write_blob(&version, &snapshot.text)?;
            match latest.get(&version.path) {
                Some(ix) if versions[*ix].hash == version.hash => versions[*ix] = version,
                _ => {
                    latest.insert(version.path.clone(), versions.len());
                    versions.push(version);
                }
            }
        }
        versions.sort_by_key(Version::time);
        self.replace_index(versions, now)
    }

    /// `path` の版。新しい順。
    pub fn versions(&self, path: &Path, now: i64) -> io::Result<Vec<Version>> {
        let mut versions = self.read_index()?;
        versions.retain(|version| version.path == path && !self.is_expired(version, now));
        versions.reverse();
        Ok(versions)
    }

    /// `root` の中のファイルごとの、最も新しい版。新しい順。
    pub fn latest_in(&self, root: &Path, now: i64) -> io::Result<Vec<Version>> {
        let mut seen = HashSet::new();
        let mut versions = self.read_index()?;
        versions.reverse();
        versions.retain(|version| {
            version.path.starts_with(root)
                && !self.is_expired(version, now)
                && seen.insert(version.path.clone())
        });
        Ok(versions)
    }

    /// `version` の中身。
    pub fn text(&self, version: &Version) -> io::Result<String> {
        let broken = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                tr!(
                    "残してある内容が壊れています",
                    "The stored contents are damaged",
                    "저장된 내용이 손상되었습니다"
                ),
            )
        };
        if !is_hash(&version.hash) {
            return Err(broken());
        }
        let text = String::from_utf8(fs::read(self.blob(&version.hash))?).map_err(|_| broken())?;
        if hash_of(&text) == version.hash {
            Ok(text)
        } else {
            Err(broken())
        }
    }

    /// `from` が `to` に移ったので、`from` か、その中のファイルの版を付け替える。
    pub fn renamed(&self, from: &Path, to: &Path, now: i64) -> io::Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let mut versions = self.read_index()?;
        let mut moved = false;
        for version in &mut versions {
            if let Some(path) = rebase(&version.path, from, to) {
                version.path = path;
                moved = true;
            }
        }
        if moved {
            self.replace_index(versions, now)?;
        }
        Ok(())
    }

    fn is_expired(&self, version: &Version, now: i64) -> bool {
        now.saturating_sub(version.time) > self.limits.age
    }

    /// `versions`（古い順）のうち、上限に収まる新しいものだけを残す。
    fn within_limits(&self, versions: Vec<Version>, now: i64) -> Vec<Version> {
        let mut per_file: HashMap<PathBuf, usize> = HashMap::new();
        let mut hashes = HashSet::new();
        let mut bytes = 0;
        let mut kept = Vec::new();
        for version in versions.into_iter().rev() {
            if kept.len() == self.limits.versions || self.is_expired(&version, now) {
                break;
            }
            let count = per_file.entry(version.path.clone()).or_default();
            if *count == self.limits.versions_per_file {
                continue;
            }
            if !hashes.contains(&version.hash) {
                if bytes + version.bytes > self.limits.bytes {
                    break;
                }
                bytes += version.bytes;
                hashes.insert(version.hash.clone());
            }
            *count += 1;
            kept.push(version);
        }
        kept.reverse();
        kept
    }

    /// 上限に収めた `versions` を一覧として書き、要らなくなった中身を消す。
    fn replace_index(&self, versions: Vec<Version>, now: i64) -> io::Result<()> {
        let before = versions.len();
        let kept = self.within_limits(versions, now);
        let mut text = String::new();
        for version in &kept {
            text += &serde_json::to_string(version)?;
            text.push('\n');
        }
        write_atomically(&self.index(), &text)?;
        // 一覧を書いた後に消すので、途中で終わっても、中身のない版はできない。
        if kept.len() < before || !self.swept.swap(true, Ordering::Relaxed) {
            self.sweep(&kept)?;
        }
        Ok(())
    }

    /// どの版からも指されない中身と、書きかけのファイルを消す。
    fn sweep(&self, versions: &[Version]) -> io::Result<()> {
        let used: HashSet<&str> = versions
            .iter()
            .map(|version| version.hash.as_str())
            .collect();
        for entry in fs::read_dir(self.blobs())? {
            let entry = entry?;
            let is_used = entry
                .file_name()
                .to_str()
                .is_some_and(|name| used.contains(name));
            if !is_used {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    /// 一覧を読む。読めない行は飛ばす。
    fn read_index(&self) -> io::Result<Vec<Version>> {
        match fs::read(self.index()) {
            Ok(text) => Ok(text
                .split(|byte| *byte == b'\n')
                .filter_map(|line| serde_json::from_slice(line).ok())
                .collect()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    fn write_blob(&self, version: &Version, text: &str) -> io::Result<()> {
        let blob = self.blob(&version.hash);
        if fs::metadata(&blob).is_ok_and(|found| found.len() == version.bytes) {
            return Ok(());
        }
        write_atomically(&blob, text)
    }

    /// 置き場所を用意して、ほかが変えるのを待たせる。返したファイルを閉じると解ける。
    fn lock(&self) -> io::Result<File> {
        for dir in [self.dir.clone(), self.blobs()] {
            DirBuilder::new()
                .recursive(true)
                .mode(DIR_MODE)
                .create(&dir)?;
            if fs::metadata(&dir)?.permissions().mode() & 0o777 != DIR_MODE {
                fs::set_permissions(&dir, Permissions::from_mode(DIR_MODE))?;
            }
        }
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(FILE_MODE)
            .open(self.dir.join("lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn index(&self) -> PathBuf {
        self.dir.join("index")
    }

    fn blobs(&self) -> PathBuf {
        self.dir.join("blobs")
    }

    fn blob(&self, hash: &str) -> PathBuf {
        self.blobs().join(hash)
    }
}

fn hash_of(text: &str) -> String {
    let mut hash = String::new();
    for byte in Sha256::digest(text.as_bytes()) {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

/// 一覧が壊れていても、置き場所の外を読まないように確かめる。
fn is_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::{LIMITS, Limits, Reason, Snapshot, Store};

    fn store(dir: &tempfile::TempDir, limits: Limits) -> Store {
        Store::new(dir.path().join("local-history"), limits)
    }

    fn snapshot(path: &str, text: &str) -> Snapshot {
        Snapshot {
            path: path.into(),
            text: text.into(),
            reason: Reason::Save,
        }
    }

    fn texts(store: &Store, path: &str, now: i64) -> Vec<String> {
        let versions = store.versions(Path::new(path), now).unwrap();
        versions
            .iter()
            .map(|version| store.text(version).unwrap())
            .collect()
    }

    fn blobs(store: &Store) -> usize {
        fs::read_dir(store.blobs()).unwrap().count()
    }

    #[test]
    fn versions_survive_a_restart_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let first = store(&dir, LIMITS);
        assert_eq!(first.versions(Path::new("/p/a"), 0).unwrap().len(), 0);
        first.record([snapshot("/p/a", "one")], 1).unwrap();
        first
            .record([snapshot("/p/a", "two"), snapshot("/p/b", "b")], 2)
            .unwrap();

        let again = store(&dir, LIMITS);
        assert_eq!(texts(&again, "/p/a", 3), ["two", "one"]);
        let latest = again.latest_in(Path::new("/p"), 3).unwrap();
        assert_eq!(latest.len(), 2);
        assert!(latest.iter().all(|version| version.time() == 2));
        assert_eq!(again.latest_in(Path::new("/q"), 3).unwrap().len(), 0);
    }

    #[test]
    fn the_same_contents_are_stored_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir, LIMITS);
        store
            .record([snapshot("/p/a", "same"), snapshot("/p/b", "same")], 1)
            .unwrap();
        assert_eq!(blobs(&store), 1);

        // 直前の版と同じなら、時刻だけが新しくなる。
        store.record([snapshot("/p/a", "same")], 5).unwrap();
        let versions = store.versions(Path::new("/p/a"), 5).unwrap();
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].time(), 5);

        // 間に違う内容があれば、別の版になる。
        store.record([snapshot("/p/a", "other")], 6).unwrap();
        store.record([snapshot("/p/a", "same")], 7).unwrap();
        assert_eq!(texts(&store, "/p/a", 7), ["same", "other", "same"]);
        assert_eq!(blobs(&store), 2);
    }

    #[test]
    fn the_oldest_versions_go_when_a_limit_is_exceeded() {
        let small = Limits {
            versions: 4,
            versions_per_file: 3,
            bytes: 10,
            age: 100,
        };
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir, small);
        for n in 0..5 {
            store.record([snapshot("/p/a", &n.to_string())], n).unwrap();
        }
        assert_eq!(texts(&store, "/p/a", 5), ["4", "3", "2"]);
        assert_eq!(blobs(&store), 3);

        // 全体の数。
        store
            .record([snapshot("/p/b", "x"), snapshot("/p/c", "y")], 6)
            .unwrap();
        assert_eq!(texts(&store, "/p/a", 6), ["4", "3"]);

        // 合計の大きさ。
        store.record([snapshot("/p/d", "12345678")], 7).unwrap();
        assert_eq!(texts(&store, "/p/a", 7), [""; 0]);
        assert_eq!(texts(&store, "/p/c", 7), ["y"]);
        assert_eq!(blobs(&store), 3);

        // 期間。消す前でも、一覧には出さない。
        assert_eq!(texts(&store, "/p/d", 108), [""; 0]);
        store.record([snapshot("/p/a", "new")], 108).unwrap();
        assert_eq!(blobs(&store), 1);
    }

    #[test]
    fn renaming_carries_the_versions_along() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir, LIMITS);
        store
            .record([snapshot("/p/x/a", "a"), snapshot("/p/xy", "xy")], 1)
            .unwrap();
        store
            .renamed(Path::new("/p/x"), Path::new("/p/z"), 2)
            .unwrap();
        assert_eq!(texts(&store, "/p/x/a", 2), [""; 0]);
        assert_eq!(texts(&store, "/p/z/a", 2), ["a"]);
        assert_eq!(texts(&store, "/p/xy", 2), ["xy"]);
    }

    #[test]
    fn damaged_data_is_skipped_or_refused_and_leftovers_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let first = store(&dir, LIMITS);
        first.record([snapshot("/p/a", "good")], 1).unwrap();
        let mut index = fs::OpenOptions::new()
            .append(true)
            .open(first.index())
            .unwrap();
        index.write_all(b"{\"time\":\xff\nnot json\n").unwrap();
        fs::write(first.blobs().join("leftover.tmp"), "half").unwrap();

        let again = store(&dir, LIMITS);
        assert_eq!(texts(&again, "/p/a", 2), ["good"]);
        again.record([snapshot("/p/b", "b")], 2).unwrap();
        assert_eq!(blobs(&again), 2);

        let version = again.versions(Path::new("/p/a"), 2).unwrap().remove(0);
        fs::write(again.blob(&version.hash), "evil").unwrap();
        assert!(again.text(&version).is_err());
    }

    #[test]
    fn only_the_owner_can_read_what_is_stored() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir, LIMITS);
        fs::create_dir(&store.dir).unwrap();
        fs::set_permissions(&store.dir, fs::Permissions::from_mode(0o755)).unwrap();
        store.record([snapshot("/p/a", "a")], 1).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&store.dir), 0o700);
        assert_eq!(mode(&store.blobs()), 0o700);
        assert_eq!(mode(&store.index()), 0o600);
        for blob in fs::read_dir(store.blobs()).unwrap() {
            assert_eq!(mode(&blob.unwrap().path()), 0o600);
        }
    }

    #[test]
    fn recording_from_several_threads_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let stores = [store(&dir, LIMITS), store(&dir, LIMITS)];
        std::thread::scope(|scope| {
            for (ix, store) in stores.iter().enumerate() {
                scope.spawn(move || {
                    for n in 0..20 {
                        let path = format!("/p/{ix}-{n}");
                        store.record([snapshot(&path, &path)], 1).unwrap();
                    }
                });
            }
        });
        assert_eq!(stores[0].latest_in(Path::new("/p"), 1).unwrap().len(), 40);
    }
}

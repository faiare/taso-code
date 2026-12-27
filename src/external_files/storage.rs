//! 外部ファイルの置き場所と、その読み書き。
//!
//! 置き場所は `<データディレクトリ>/external-files/<プロジェクトのパスの SHA-256>/`。中には、取り込んだ
//! ファイルを置く `files/` と、どのプロジェクトのものかを書いた `project` がある。
//!
//! 取り込むのは中身の写しだけで、元の権限や拡張属性は引き継がない。ディスクを読み書きするので、
//! バックグラウンドで使う。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use serde::Deserialize;
use serde::de::IgnoredAny;
use sha2::{Digest as _, Sha256};

use crate::localization::{tr, tr_format};

/// 取り込めるファイルの大きさの上限。gql-taso-lsp が読むスキーマの上限と同じ。
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;

const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o600;

/// 書きかけのファイルの名前。途中でアプリが終わって残っても、次に取り込むときに消す。
const INCOMING: &str = "incoming";

/// 書き込みを 1 つずつにする。[`INCOMING`] の名前が 1 つしかないため。
static WRITING: Mutex<()> = Mutex::new(());

/// 1 つのプロジェクトの置き場所。
#[derive(Clone, Debug)]
pub struct Storage {
    base: PathBuf,
    project: PathBuf,
    files: PathBuf,
    root: PathBuf,
}

/// 置いてあるファイル。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalFile {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    /// GraphQL のスキーマとして、言語サーバーに渡すか。
    pub is_schema: bool,
    /// 置いた時刻。
    pub written: Option<SystemTime>,
}

/// 取り込んだファイル。
#[derive(Debug, PartialEq, Eq)]
pub struct Imported {
    pub path: PathBuf,
    /// 名前は JSON なのに、JSON として読めない。
    pub is_broken_json: bool,
}

#[derive(Debug)]
pub enum ImportError {
    /// 同じ名前のファイルがすでにある。
    Exists,
    /// 置けない名前。
    Name,
    Symlink,
    NotAFile,
    TooLarge,
    Io(io::Error),
}

impl From<io::Error> for ImportError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl ImportError {
    /// 利用者に見せる理由。
    pub fn message(&self) -> String {
        let limit = MAX_BYTES / 1024 / 1024;
        match self {
            Self::Exists => tr!(
                "同じ名前のファイルがすでにあります",
                "A file with the same name already exists",
                "같은 이름의 파일이 이미 있습니다"
            )
            .to_owned(),
            Self::Name => tr!(
                "「.」で始まる名前や、制御文字を含む名前のファイルは追加できません",
                "Files whose names start with “.” or contain control characters can't be added",
                "‘.’으로 시작하거나 제어 문자가 포함된 이름의 파일은 추가할 수 없습니다"
            )
            .to_owned(),
            Self::Symlink => tr!(
                "シンボリックリンクは追加できません。リンク先のファイルを選んでください",
                "Symbolic links can't be added. Choose the file it points to instead",
                "심볼릭 링크는 추가할 수 없습니다. 링크가 가리키는 파일을 선택하세요"
            )
            .to_owned(),
            Self::NotAFile => tr!(
                "ファイルではありません",
                "It is not a file",
                "파일이 아닙니다"
            )
            .to_owned(),
            Self::TooLarge => tr_format!(
                "{limit} MB を超えるファイルは追加できません",
                "Files over {limit} MB can't be added",
                "{limit} MB를 넘는 파일은 추가할 수 없습니다"
            ),
            Self::Io(error) => error.to_string(),
        }
    }
}

impl Storage {
    /// `base` の中の、`root` のプロジェクトの置き場所。ディスクには触れない。
    pub fn new(base: PathBuf, root: &Path) -> Self {
        let digest = Sha256::digest(root.as_os_str().as_bytes());
        let mut name = String::new();
        for byte in digest {
            let _ = write!(name, "{byte:02x}");
        }
        let project = base.join(name);
        Self {
            files: project.join("files"),
            project,
            base,
            root: root.to_path_buf(),
        }
    }

    /// 置いてあるファイル。名前の順。リンクやディレクトリなど、自分で置かないものは除く。
    pub fn list(&self) -> io::Result<Vec<ExternalFile>> {
        if !self.is_created()? {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.files)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_allowed_name(&name) || !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            let metadata = entry.metadata()?;
            files.push(ExternalFile {
                bytes: metadata.len(),
                written: metadata.modified().ok(),
                is_schema: is_schema(&path),
                name,
                path,
            });
        }
        files.sort_by_cached_key(|file| (file.name.to_lowercase(), file.name.clone()));
        Ok(files)
    }

    /// `source` の写しを置く。同じ名前のファイルは、`overwrite` のときだけ置き換える。
    pub fn import(&self, source: &Path, overwrite: bool) -> Result<Imported, ImportError> {
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| is_allowed_name(name))
            .ok_or(ImportError::Name)?;
        self.place(name, &read_source(source)?, overwrite)
    }

    /// `contents` を `name` のファイルとして置く。あれば置き換える。
    pub fn save(&self, name: &str, contents: &[u8]) -> Result<Imported, ImportError> {
        if !is_allowed_name(name) {
            return Err(ImportError::Name);
        }
        if contents.len() as u64 > MAX_BYTES {
            return Err(ImportError::TooLarge);
        }
        self.place(name, contents, true)
    }

    fn place(&self, name: &str, contents: &[u8], overwrite: bool) -> Result<Imported, ImportError> {
        let _turn = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
        self.create()?;
        let path = match self.existing(name)? {
            Some(_) if !overwrite => return Err(ImportError::Exists),
            Some(path) => path,
            None => self.files.join(name),
        };
        let incoming = self.project.join(INCOMING);
        remove_if_exists(&incoming)?;
        let placed = write_new(&incoming, contents).and_then(|()| fs::rename(&incoming, &path));
        if let Err(error) = placed {
            remove_if_exists(&incoming).ok();
            return Err(error.into());
        }
        Ok(Imported {
            is_broken_json: is_json(&path)
                && serde_json::from_slice::<IgnoredAny>(contents).is_err(),
            path,
        })
    }

    /// `name` のファイルを消す。リンクなら、リンクだけを消す。
    pub fn remove(&self, name: &str) -> io::Result<()> {
        if !is_allowed_name(name) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let _turn = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.is_created()? {
            return Ok(());
        }
        remove_if_exists(&self.files.join(name))
    }

    /// `name` で見つかるファイルの、置いてある名前でのパス。大文字と小文字を区別しない
    /// ファイルシステムでは、`name` と違うことがある。
    fn existing(&self, name: &str) -> io::Result<Option<PathBuf>> {
        let path = self.files.join(name);
        let found = match fs::symlink_metadata(&path) {
            Ok(found) => found,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut same = None;
        for entry in fs::read_dir(&self.files)? {
            let entry = entry?;
            if entry.file_name() == name {
                return Ok(Some(path));
            }
            if entry.metadata()?.ino() == found.ino() {
                same = Some(entry.path());
            }
        }
        Ok(Some(same.unwrap_or(path)))
    }

    /// 自分で作るディレクトリ。外側から順。
    fn dirs(&self) -> [&Path; 3] {
        [&self.base, &self.project, &self.files]
    }

    /// 置き場所ができているか。途中がリンクなどに替わっていたら、その先を触らないよう誤りにする。
    fn is_created(&self) -> io::Result<bool> {
        for dir in self.dirs() {
            match fs::symlink_metadata(dir) {
                Ok(found) if found.is_dir() => {}
                Ok(_) => return Err(not_a_directory(dir)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }

    /// 置き場所を、利用者だけが使える権限で作る。
    fn create(&self) -> io::Result<()> {
        if let Some(data_dir) = self.base.parent() {
            fs::create_dir_all(data_dir)?;
        }
        for dir in self.dirs() {
            match DirBuilder::new().mode(DIR_MODE).create(dir) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
                _ => {}
            }
            let found = fs::symlink_metadata(dir)?;
            if !found.is_dir() {
                return Err(not_a_directory(dir));
            }
            if found.permissions().mode() & 0o777 != DIR_MODE {
                fs::set_permissions(dir, Permissions::from_mode(DIR_MODE))?;
            }
        }
        let owner = self.project.join("project");
        if fs::symlink_metadata(&owner).is_err() {
            write_new(&owner, self.root.as_os_str().as_bytes())?;
        }
        Ok(())
    }
}

fn not_a_directory(path: &Path) -> io::Error {
    let path = path.display();
    io::Error::other(tr_format!(
        "{path} がディレクトリではありません",
        "{path} is not a directory",
        "{path}은(는) 디렉터리가 아닙니다"
    ))
}

/// `source` の中身。リンクをたどらず、開いたものがふつうのファイルかを確かめてから読む。
fn read_source(source: &Path) -> Result<Vec<u8>, ImportError> {
    // `O_NONBLOCK` がないと、名前付きパイプを開いたところで止まる。
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(source)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => ImportError::Symlink,
            // 開けない種類のもの（ソケット）。
            Some(libc::EOPNOTSUPP | libc::ENXIO) => ImportError::NotAFile,
            _ => ImportError::Io(error),
        })?;
    let found = file.metadata()?;
    if !found.is_file() {
        return Err(ImportError::NotAFile);
    }
    if found.len() > MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    let mut contents = Vec::new();
    // 読んでいる間に増えることもある。
    file.take(MAX_BYTES + 1).read_to_end(&mut contents)?;
    if contents.len() as u64 > MAX_BYTES {
        return Err(ImportError::TooLarge);
    }
    Ok(contents)
}

/// まだないファイルとして書く。リンクが置かれていても、その先には書かない。
fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(FILE_MODE)
        .open(path)?
        .write_all(contents)
}

fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// 置き場所の中の、1 つのファイルになる名前か。
fn is_allowed_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(|ch: char| ch == '/' || ch.is_control())
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "json")
}

/// GraphQL のスキーマか。JSON は、イントロスペクションの結果だけ。
fn is_schema(path: &Path) -> bool {
    let is_graphql = path.extension().is_some_and(|extension| {
        ["graphql", "graphqls", "gql"]
            .iter()
            .any(|it| extension == *it)
    });
    is_graphql
        || (is_json(path) && fs::read(path).is_ok_and(|contents| is_introspection(&contents)))
}

/// `{"data": {"__schema": …}}` か `{"__schema": …}` か。
#[expect(
    clippy::zero_sized_map_values,
    reason = "集合では、JSON のオブジェクトを読めない"
)]
fn is_introspection(contents: &[u8]) -> bool {
    type Object = HashMap<String, IgnoredAny>;
    #[derive(Deserialize)]
    struct Response {
        data: Object,
    }
    // `Response` は配列からも読めてしまうので、先にオブジェクトかを確かめる。
    serde_json::from_slice::<Object>(contents).is_ok_and(|object| {
        object.contains_key("__schema")
            || serde_json::from_slice::<Response>(contents)
                .is_ok_and(|response| response.data.contains_key("__schema"))
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fmt::Write as _;
    use std::fs::{self, File, Permissions};
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::Duration;

    use sha2::{Digest as _, Sha256};

    use super::{ImportError, MAX_BYTES, Storage};

    /// データディレクトリ・元のファイルを置くディレクトリ・プロジェクトのルートを持つ一時ディレクトリ。
    struct Fixture {
        /// 消えないよう持っておく。
        _dir: tempfile::TempDir,
        path: PathBuf,
        storage: Storage,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().canonicalize().unwrap();
            fs::create_dir(path.join("sources")).unwrap();
            let storage = Storage::new(path.join("data/external-files"), &path.join("project"));
            Self {
                _dir: dir,
                path,
                storage,
            }
        }

        fn source(&self, name: &str, contents: &str) -> PathBuf {
            let path = self.path.join("sources").join(name);
            fs::write(&path, contents).unwrap();
            path
        }

        fn base(&self) -> PathBuf {
            self.path.join("data/external-files")
        }

        /// このプロジェクトの置き場所。
        fn project(&self) -> PathBuf {
            let root = self.path.join("project");
            let mut hash = String::new();
            for byte in Sha256::digest(root.as_os_str().as_bytes()) {
                let _ = write!(hash, "{byte:02x}");
            }
            self.base().join(hash)
        }

        fn files(&self) -> PathBuf {
            self.project().join("files")
        }

        fn names(&self) -> Vec<String> {
            let files = self.storage.list().unwrap();
            files.into_iter().map(|file| file.name).collect()
        }

        fn import(&self, name: &str, contents: &str) -> PathBuf {
            let source = self.source(name, contents);
            self.storage.import(&source, false).unwrap().path
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// `dir` の中のすべてのパスと中身。リンクはたどらない。
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut found = BTreeMap::new();
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                found.insert(entry.path(), None);
                found.extend(snapshot(&entry.path()));
            } else {
                found.insert(entry.path(), Some(fs::read(entry.path()).unwrap()));
            }
        }
        found
    }

    #[test]
    fn saved_contents_are_placed_for_the_owner_only() {
        let fixture = Fixture::new();

        let saved = fixture.storage.save("a.graphql", b"type Query").unwrap();

        assert_eq!(saved.path, fixture.files().join("a.graphql"));
        assert_eq!(fs::read(&saved.path).unwrap(), b"type Query");
        assert_eq!(mode(&saved.path), 0o600);
        for dir in [fixture.base(), fixture.project(), fixture.files()] {
            assert_eq!(mode(&dir), 0o700, "{}", dir.display());
        }
        assert_eq!(fixture.names(), ["a.graphql"]);
        assert!(fixture.storage.list().unwrap()[0].written.is_some());
    }

    #[test]
    fn saving_the_same_name_replaces_the_file() {
        let fixture = Fixture::new();
        let path = fixture.storage.save("a.json", b"{}").unwrap().path;
        fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();

        fixture.storage.save("a.json", b"[1]").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"[1]");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fixture.names(), ["a.json"]);
    }

    #[test]
    fn saving_over_a_link_keeps_its_target() {
        let fixture = Fixture::new();
        fixture.import("seed.txt", "");
        let target = fixture.source("target.txt", "untouched");
        let link = fixture.files().join("a.json");
        symlink(&target, &link).unwrap();

        fixture.storage.save("a.json", b"{}").unwrap();

        assert_eq!(fs::read_to_string(target).unwrap(), "untouched");
        assert!(!fs::symlink_metadata(&link).unwrap().is_symlink());
    }

    #[test]
    fn saving_under_an_unusable_name_is_refused() {
        let fixture = Fixture::new();
        for name in ["", ".", "..", ".env", "a/b", "../a", "/tmp/a", "a\nb"] {
            let error = fixture.storage.save(name, b"x").unwrap_err();
            assert!(matches!(error, ImportError::Name), "{name:?}: {error:?}");
        }
        assert!(!fixture.base().exists());
    }

    #[test]
    fn saving_more_than_the_limit_is_refused_and_keeps_the_old_file() {
        let fixture = Fixture::new();
        let limit = usize::try_from(MAX_BYTES).unwrap();
        let path = fixture.storage.save("a.json", b"old").unwrap().path;

        let error = fixture
            .storage
            .save("a.json", &vec![b' '; limit + 1])
            .unwrap_err();
        assert!(matches!(error, ImportError::TooLarge), "{error:?}");
        assert_eq!(fs::read(&path).unwrap(), b"old");

        fixture.storage.save("a.json", &vec![b' '; limit]).unwrap();
        assert_eq!(fixture.storage.list().unwrap()[0].bytes, MAX_BYTES);
    }

    #[test]
    fn a_file_is_placed_under_the_hash_of_the_root_for_the_owner_only() {
        let fixture = Fixture::new();
        assert_eq!(fixture.names(), [] as [String; 0]);
        // 一覧を見ただけでは、何も作らない。
        assert!(!fixture.base().exists());

        let path = fixture.import("a.txt", "one\n");

        assert_eq!(path, fixture.files().join("a.txt"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\n");
        assert_eq!(mode(&path), 0o600);
        for dir in [fixture.base(), fixture.project(), fixture.files()] {
            assert_eq!(mode(&dir), 0o700, "{}", dir.display());
        }
        let owner = fixture.project().join("project");
        assert_eq!(mode(&owner), 0o600);
        assert_eq!(
            fs::read(owner).unwrap(),
            fixture.path.join("project").as_os_str().as_bytes()
        );
        let files = fixture.storage.list().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!((files[0].name.as_str(), files[0].bytes), ("a.txt", 4));
        assert_eq!(files[0].path, path);
    }

    #[test]
    fn only_the_contents_are_copied() {
        let fixture = Fixture::new();
        let source = fixture.source("run.sh", "#!/bin/sh\n");
        fs::set_permissions(&source, Permissions::from_mode(0o4755)).unwrap();

        let path = fixture.storage.import(&source, false).unwrap().path;
        fs::write(&source, "changed").unwrap();

        assert_eq!(mode(&path), 0o600);
        assert!(!fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(path).unwrap(), "#!/bin/sh\n");
    }

    #[test]
    fn links_and_directories_are_not_imported() {
        let fixture = Fixture::new();
        let target = fixture.source("target.txt", "secret");
        let link = fixture.path.join("sources/link.txt");
        symlink(&target, &link).unwrap();
        let dangling = fixture.path.join("sources/dangling.txt");
        symlink(fixture.path.join("gone"), &dangling).unwrap();
        let directory = fixture.path.join("sources/dir");
        fs::create_dir(&directory).unwrap();

        for link in [link, dangling] {
            let error = fixture.storage.import(&link, false).unwrap_err();
            assert!(matches!(error, ImportError::Symlink), "{error:?}");
        }
        let error = fixture.storage.import(&directory, false).unwrap_err();
        assert!(matches!(error, ImportError::NotAFile), "{error:?}");
        assert_eq!(fixture.names(), [] as [String; 0]);
    }

    #[test]
    fn a_named_pipe_is_refused_without_waiting_for_a_writer() {
        let fixture = Fixture::new();
        let pipe = fixture.path.join("sources/pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let (sender, receiver) = mpsc::channel();
        let storage = fixture.storage.clone();
        std::thread::spawn(move || sender.send(storage.import(&pipe, false)));

        let result = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("名前付きパイプの取り込みが止まらない");

        assert!(matches!(result, Err(ImportError::NotAFile)), "{result:?}");
        assert_eq!(fixture.names(), [] as [String; 0]);
    }

    #[test]
    fn a_file_of_exactly_the_limit_is_imported_and_a_larger_one_is_not() {
        assert_eq!(MAX_BYTES, 16 * 1024 * 1024);
        let fixture = Fixture::new();
        let sized = |name: &str, bytes: u64| {
            let path = fixture.path.join("sources").join(name);
            File::create(&path).unwrap().set_len(bytes).unwrap();
            path
        };
        let over = sized("over.txt", MAX_BYTES + 1);
        let limit = sized("limit.txt", MAX_BYTES);

        let error = fixture.storage.import(&over, false).unwrap_err();
        assert!(matches!(error, ImportError::TooLarge), "{error:?}");
        fixture.storage.import(&limit, false).unwrap();

        assert_eq!(fixture.names(), ["limit.txt"]);
        assert_eq!(fixture.storage.list().unwrap()[0].bytes, MAX_BYTES);
    }

    #[test]
    fn hidden_names_and_names_with_control_characters_are_refused() {
        let fixture = Fixture::new();
        for name in [".env", ".schema.graphql", "a\nb", "tab\t.txt", "del\u{7f}"] {
            let source = fixture.source(name, "x");
            let error = fixture.storage.import(&source, false).unwrap_err();
            assert!(matches!(error, ImportError::Name), "{name:?}: {error:?}");
        }
        assert_eq!(fixture.names(), [] as [String; 0]);
    }

    #[test]
    fn a_file_of_the_same_name_is_replaced_only_when_asked_to_overwrite() {
        let fixture = Fixture::new();
        let path = fixture.import("a.txt", "one");
        let source = fixture.source("a.txt", "two");

        let error = fixture.storage.import(&source, false).unwrap_err();
        assert!(matches!(error, ImportError::Exists), "{error:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "one");

        fixture.storage.import(&source, true).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(fixture.names(), ["a.txt"]);
    }

    #[test]
    fn a_leftover_of_an_interrupted_import_is_removed_without_being_written_through() {
        let fixture = Fixture::new();
        fixture.import("a.txt", "one");
        let incoming = fixture.project().join("incoming");
        let outside = fixture.source("outside.txt", "untouched");

        fs::write(&incoming, "half").unwrap();
        fixture.import("b.txt", "two");
        assert!(fs::symlink_metadata(&incoming).is_err());

        symlink(&outside, &incoming).unwrap();
        let path = fixture.import("c.txt", "three");
        assert!(fs::symlink_metadata(&incoming).is_err());
        assert_eq!(fs::read_to_string(&outside).unwrap(), "untouched");
        assert_eq!(fs::read_to_string(path).unwrap(), "three");
        assert_eq!(fixture.names(), ["a.txt", "b.txt", "c.txt"]);
    }

    #[test]
    fn a_directory_replaced_by_a_link_is_not_followed() {
        for level in ["external-files", "hash", "files"] {
            let fixture = Fixture::new();
            fixture.import("a.txt", "one");
            let replaced = match level {
                "external-files" => fixture.base(),
                "hash" => fixture.project(),
                _ => fixture.files(),
            };
            let elsewhere = fixture.path.join("elsewhere");
            fs::rename(&replaced, &elsewhere).unwrap();
            // 権限も、リンクの先は直さない。
            fs::set_permissions(&elsewhere, Permissions::from_mode(0o755)).unwrap();
            symlink(&elsewhere, &replaced).unwrap();
            let before = snapshot(&elsewhere);
            let new = fixture.source("b.txt", "two");
            let same = fixture.source("a.txt", "replaced");

            assert!(fixture.storage.list().is_err(), "{level}");
            assert!(fixture.storage.import(&new, false).is_err(), "{level}");
            assert!(fixture.storage.import(&same, true).is_err(), "{level}");
            assert!(fixture.storage.remove("a.txt").is_err(), "{level}");

            assert_eq!(snapshot(&elsewhere), before, "{level}");
            assert_eq!(mode(&elsewhere), 0o755, "{level}");
        }
    }

    #[test]
    fn links_among_the_files_are_not_listed_and_removing_one_keeps_its_target() {
        let fixture = Fixture::new();
        fixture.import("a.txt", "one");
        let target = fixture.source("target.graphql", "type Query { a: ID }");
        let directory = fixture.path.join("sources/dir");
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("inner.txt"), "inner").unwrap();
        let link = fixture.files().join("link.graphql");
        symlink(&target, &link).unwrap();
        let directory_link = fixture.files().join("dir-link");
        symlink(&directory, &directory_link).unwrap();
        fs::create_dir(fixture.files().join("subdirectory")).unwrap();

        assert_eq!(fixture.names(), ["a.txt"]);

        for name in ["link.graphql", "dir-link"] {
            fixture.storage.remove(name).unwrap();
        }
        assert!(fs::symlink_metadata(link).is_err());
        assert!(fs::symlink_metadata(directory_link).is_err());
        assert!(target.is_file());
        assert!(directory.join("inner.txt").is_file());
    }

    #[test]
    fn removing_takes_only_the_name_of_a_file_of_the_project() {
        let fixture = Fixture::new();
        fixture.import("a.txt", "one");
        let outside = fixture.project().join("x");
        fs::write(&outside, "keep").unwrap();

        for name in ["../x", "../project", "a/b", "/etc/hosts", "..", ".", ""] {
            assert!(fixture.storage.remove(name).is_err(), "{name:?}");
        }
        assert!(outside.is_file());
        assert_eq!(fixture.names(), ["a.txt"]);

        fixture.storage.remove("a.txt").unwrap();
        assert_eq!(fixture.names(), [] as [String; 0]);
    }

    #[test]
    fn loose_permissions_of_the_directories_are_tightened_on_import() {
        let fixture = Fixture::new();
        fixture.import("a.txt", "one");
        let dirs = [fixture.base(), fixture.project(), fixture.files()];
        for dir in &dirs {
            fs::set_permissions(dir, Permissions::from_mode(0o755)).unwrap();
        }

        fixture.import("b.txt", "two");

        for dir in &dirs {
            assert_eq!(mode(dir), 0o700, "{}", dir.display());
        }
    }

    #[test]
    fn each_root_has_its_own_files() {
        let fixture = Fixture::new();
        fixture.import("a.txt", "one");
        let other = Storage::new(fixture.base(), &fixture.path.join("project/inner"));
        assert_eq!(other.list().unwrap(), []);

        let source = fixture.source("a.txt", "two");
        let path = other.import(&source, false).unwrap().path;
        other.remove("a.txt").unwrap();

        assert!(!path.starts_with(fixture.project()));
        assert_eq!(fixture.names(), ["a.txt"]);
        assert_eq!(
            fs::read_to_string(fixture.files().join("a.txt")).unwrap(),
            "one"
        );
    }

    #[test]
    fn files_are_listed_in_the_order_of_their_names() {
        let fixture = Fixture::new();
        for name in ["c.txt", "a.txt", "d.graphql", "b.json"] {
            fixture.import(name, "{}");
        }
        assert_eq!(fixture.names(), ["a.txt", "b.json", "c.txt", "d.graphql"]);
    }

    /// `name` に `contents` を取り込んだとき、スキーマとして扱うか。
    fn is_schema(name: &str, contents: &str) -> bool {
        let fixture = Fixture::new();
        fixture.import(name, contents);
        fixture.storage.list().unwrap()[0].is_schema
    }

    #[test]
    fn graphql_files_and_introspection_results_are_schemas() {
        for (name, contents) in [
            ("a.graphql", "type Query { a: ID }"),
            ("a.graphqls", ""),
            ("a.gql", "not even GraphQL"),
            ("a.json", r#"{"__schema": {"types": []}}"#),
            ("a.json", r#"{"data": {"__schema": {"types": []}}}"#),
        ] {
            assert!(is_schema(name, contents), "{name}: {contents}");
        }
        for (name, contents) in [
            ("a.txt", "type Query { a: ID }"),
            ("a.txt", r#"{"__schema": {}}"#),
            ("graphql", "type Query { a: ID }"),
            ("a.json", "{}"),
            ("a.json", r#"{"data": {}}"#),
            ("a.json", r#"{"schema": {}}"#),
            ("a.json", r#"{"result": {"__schema": {}}}"#),
            ("a.json", r#"{"data": {"data": {"__schema": {}}}}"#),
            ("a.json", r#""__schema""#),
            ("a.json", r#"{"__schema": {}"#),
        ] {
            assert!(!is_schema(name, contents), "{name}: {contents}");
        }
    }

    #[test]
    fn replacing_under_a_name_in_another_case_returns_the_name_on_disk() {
        let fixture = Fixture::new();
        let first = fixture.source("a.txt", "one");
        fixture.storage.import(&first, false).unwrap();
        fs::remove_file(&first).unwrap();
        let second = fixture.source("A.txt", "two");
        let imported = fixture.storage.import(&second, true).unwrap();
        // 大文字と小文字を区別するファイルシステムでは、別のファイルになる。
        let listed = fixture.storage.list().unwrap();
        let file = listed.iter().find(|file| file.path == imported.path);
        assert_eq!(file.map(|file| file.bytes), Some(3), "{listed:?}");
        assert_eq!(fs::read_to_string(imported.path).unwrap(), "two");
    }

    #[test]
    fn a_json_array_is_not_an_introspection_result() {
        for contents in ["[1]", r#"[{"__schema": {}}]"#, r#"{"data": [1]}"#] {
            assert!(!is_schema("a.json", contents), "{contents}");
        }
    }

    #[test]
    fn a_json_file_that_cannot_be_parsed_is_imported_and_reported_as_broken() {
        let fixture = Fixture::new();
        for (name, contents, broken) in [
            ("broken.json", "{", true),
            ("empty.json", "", true),
            ("valid.json", r#"{"a": 1}"#, false),
            ("broken.txt", "{", false),
        ] {
            let source = fixture.source(name, contents);
            let imported = fixture.storage.import(&source, false).unwrap();
            assert_eq!(imported.is_broken_json, broken, "{name}");
            assert_eq!(fs::read_to_string(imported.path).unwrap(), contents);
        }
        assert_eq!(fixture.names().len(), 4);
    }
}

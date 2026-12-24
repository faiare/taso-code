//! ファイルとディレクトリの作成・名前の変更・移動・コピー・ゴミ箱への移動。
//!
//! どれも、すでにあるものを上書きしない。ディスクを触るので、[`check_name`] のほかは
//! バックグラウンドで呼ぶ。

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use crate::localization::{plural, tr, tr_format};
use crate::rewrite::Rewrite;

/// 同じディレクトリに並べられる、同じ名前のコピーの数。
const MAX_COPIES: usize = 10_000;

/// ファイルツリーから行う操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileOperation {
    CreateFile(PathBuf),
    CreateDirectory(PathBuf),
    /// 名前の変更と移動。
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    /// `from` を `into` の中にコピーする。同じ名前があれば、名前に `copy` を足す。
    CopyInto {
        from: PathBuf,
        into: PathBuf,
    },
    Trash(PathBuf),
    /// 移したファイルへの参照などの書き換え。
    Rewrite(Rewrite),
}

impl FileOperation {
    /// 実行する。結果としてできたもののパスを返す。ゴミ箱に移したなら、ゴミ箱の中のパス
    /// （分からなければ `None`）。
    pub fn run(&self) -> io::Result<Option<PathBuf>> {
        match self {
            Self::CreateFile(path) => {
                create_parent(path)?;
                fs::File::create_new(path)?;
                Ok(Some(path.clone()))
            }
            Self::CreateDirectory(path) => {
                create_parent(path)?;
                fs::create_dir(path)?;
                Ok(Some(path.clone()))
            }
            Self::Rename { from, to } => {
                rename(from, to)?;
                Ok(Some(to.clone()))
            }
            Self::CopyInto { from, into } => copy_into(from, into).map(Some),
            Self::Trash(path) => trash(path),
            Self::Rewrite(rewrite) => {
                rewrite.run()?;
                Ok(Some(rewrite.path().to_path_buf()))
            }
        }
    }

    /// 結果が `result` だった操作を、元に戻す操作。戻せなければ `None`。
    pub fn reverse(&self, result: Option<&Path>) -> Option<Self> {
        match self {
            Self::CreateFile(_) | Self::CreateDirectory(_) | Self::CopyInto { .. } => {
                result.map(|path| Self::Trash(path.to_path_buf()))
            }
            Self::Rename { from, to } => Some(Self::Rename {
                from: to.clone(),
                to: from.clone(),
            }),
            Self::Trash(path) => result.map(|trashed| Self::Rename {
                from: trashed.to_path_buf(),
                to: path.clone(),
            }),
            Self::Rewrite(rewrite) => Some(Self::Rewrite(rewrite.reversed())),
        }
    }

    /// 操作の対象の、いまの場所。
    fn subject(&self) -> &Path {
        match self {
            Self::CreateFile(path) | Self::CreateDirectory(path) | Self::Trash(path) => path,
            Self::Rename { from, .. } | Self::CopyInto { from, .. } => from,
            Self::Rewrite(rewrite) => rewrite.path(),
        }
    }

    /// まとめて行う `operations` の説明。
    pub fn label(operations: &[Self]) -> OperationLabel {
        let kind = match operations {
            [Self::CreateFile(_) | Self::CreateDirectory(_), ..] => OperationKind::Create,
            [Self::Rename { from, to }, ..] if from.parent() == to.parent() => {
                OperationKind::Rename
            }
            [Self::Rename { .. }, ..] => OperationKind::Move,
            [Self::CopyInto { .. }, ..] => OperationKind::Copy,
            [Self::Trash(_), ..] => OperationKind::Trash,
            [Self::Rewrite(_), ..] => OperationKind::Rewrite,
            [] => OperationKind::Other,
        };
        let subjects: Vec<&Path> = operations.iter().map(Self::subject).collect();
        OperationLabel::Files(kind, Subject::of(&subjects))
    }

    /// 失敗したときの通知の見出し。
    pub fn failure_title(&self) -> String {
        let name = display_name(self.subject());
        match self {
            Self::CreateFile(_) | Self::CreateDirectory(_) => tr_format!(
                "{name} を作れません",
                "Could not create {name}",
                "{name}을(를) 만들 수 없습니다"
            ),
            Self::Rename { from, to } if from.parent() == to.parent() => tr_format!(
                "{name} の名前を変えられません",
                "Could not rename {name}",
                "{name}의 이름을 변경할 수 없습니다"
            ),
            Self::Rename { .. } => tr_format!(
                "{name} を移動できません",
                "Could not move {name}",
                "{name}을(를) 이동할 수 없습니다"
            ),
            Self::CopyInto { .. } => tr_format!(
                "{name} をコピーできません",
                "Could not copy {name}",
                "{name}을(를) 복사할 수 없습니다"
            ),
            Self::Trash(_) => tr_format!(
                "{name} をゴミ箱に移せません",
                "Could not move {name} to the Trash",
                "{name}을(를) 휴지통으로 이동할 수 없습니다"
            ),
            Self::Rewrite(_) => tr_format!(
                "{name} を書き換えられません",
                "Could not edit {name}",
                "{name}을(를) 수정할 수 없습니다"
            ),
        }
    }
}

/// 操作の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationKind {
    Create,
    Rename,
    Move,
    Copy,
    Trash,
    Rewrite,
    Other,
}

/// 操作の対象。1 つなら名前で、ほかは数で呼ぶ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    One(String),
    Many(usize),
}

impl Subject {
    fn of<P: AsRef<Path>>(paths: &[P]) -> Self {
        match paths {
            [path] => Self::One(display_name(path.as_ref())),
            _ => Self::Many(paths.len()),
        }
    }
}

impl fmt::Display for Subject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            Self::One(name) => tr_format!("「{name}」", "“{name}”", "“{name}”"),
            Self::Many(count) => {
                let items = plural(*count, "item", "items");
                tr_format!("{count} 個の項目", "{count} {items}", "항목 {count}개")
            }
        })
    }
}

/// 取り消しのために覚える、操作の説明。「「a.rs」の作成」のような名詞になる。覚えている間に
/// 言語が変わるので、文にせずに持つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationLabel {
    Files(OperationKind, Subject),
    /// 全文検索での、この数の所の置換。
    Replacement(usize),
    /// ほかの操作の、作ったときの言語の説明。
    Text(String),
}

impl From<String> for OperationLabel {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl fmt::Display for OperationLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, subject) = match self {
            Self::Files(kind, subject) => (kind, subject),
            Self::Replacement(places) => {
                let matches = plural(*places, "match", "matches");
                return f.write_str(&tr_format!(
                    "{places} か所の置換",
                    "replacement of {places} {matches}",
                    "{places}곳 바꾸기"
                ));
            }
            Self::Text(text) => return f.write_str(text),
        };
        f.write_str(&match kind {
            OperationKind::Create => tr_format!(
                "{subject}の作成",
                "creation of {subject}",
                "{subject} 만들기"
            ),
            OperationKind::Rename => tr_format!(
                "{subject}の名前の変更",
                "rename of {subject}",
                "{subject} 이름 변경"
            ),
            OperationKind::Move => {
                tr_format!("{subject}の移動", "move of {subject}", "{subject} 이동")
            }
            OperationKind::Copy => {
                tr_format!("{subject}のコピー", "copy of {subject}", "{subject} 복사")
            }
            OperationKind::Trash => tr_format!(
                "{subject}のゴミ箱への移動",
                "move of {subject} to the Trash",
                "{subject} 휴지통으로 이동"
            ),
            OperationKind::Rewrite => {
                tr_format!("{subject}の書き換え", "edit of {subject}", "{subject} 수정")
            }
            OperationKind::Other => tr_format!(
                "{subject}の操作",
                "operation on {subject}",
                "{subject} 작업"
            ),
        })
    }
}

/// 済んだ操作と、その結果のパス。
pub type Done = Vec<(FileOperation, Option<PathBuf>)>;

/// できなかった操作と、その理由。
pub type Failed = Vec<(FileOperation, String)>;

/// 順に行い、済んだものと失敗したものに分ける。1 つが失敗しても残りは続ける。
///
/// 書き換えを含むときは、途中まで済んだ状態では参照が食い違うので、1 つでも失敗したら
/// 済んだものを戻してやめる。戻せなかったものは、済んだものと失敗したものの両方に残す。
pub fn run_all(operations: Vec<FileOperation>) -> (Done, Failed) {
    let together = operations
        .iter()
        .any(|operation| matches!(operation, FileOperation::Rewrite(_)));
    let mut done: Done = Vec::new();
    let mut failed = Vec::new();
    for operation in operations {
        match operation.run() {
            Ok(result) => done.push((operation, result)),
            Err(error) => {
                failed.push((operation, error.to_string()));
                if together {
                    done = roll_back(done, &mut failed);
                    break;
                }
            }
        }
    }
    (done, failed)
}

/// 互いに関わりのない `operations` を順に行う。1 つが失敗しても、ほかは行ったままにする。
pub fn run_each(operations: Vec<FileOperation>) -> (Done, Failed) {
    let mut done = Done::new();
    let mut failed = Failed::new();
    for operation in operations {
        match operation.run() {
            Ok(result) => done.push((operation, result)),
            Err(error) => failed.push((operation, error.to_string())),
        }
    }
    (done, failed)
}

/// `done` を新しいものから順に戻し、戻せなかったものを返す。
fn roll_back(done: Done, failed: &mut Failed) -> Done {
    let mut left: Done = done
        .into_iter()
        .rev()
        .filter(|(operation, result)| {
            let Some(reverse) = operation.reverse(result.as_deref()) else {
                return true;
            };
            match reverse.run() {
                Ok(_) => false,
                Err(error) => {
                    failed.push((reverse, error.to_string()));
                    true
                }
            }
        })
        .collect();
    left.reverse();
    left
}

/// `from` が `to` に移ったときの、`path` の新しいパス。`from` かその中でなければ `None`。
pub fn rebase(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(from).ok()?;
    // 空のパスをつなぐと、末尾に `/` が付いてしまう。
    Some(if relative.as_os_str().is_empty() {
        to.to_path_buf()
    } else {
        to.join(relative)
    })
}

pub fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// 通知や確認の文に出す、`paths` の呼び方。
pub fn describe_paths<P: AsRef<Path>>(paths: &[P]) -> String {
    Subject::of(paths).to_string()
}

/// `dir` の中に作る（または名前を変える）ときの、入力した名前を確かめる。使えれば、そのパスを返す。
///
/// `nested` なら `a/b.txt` のように、途中のディレクトリも含めて書ける。`dir` の外には出られない。
/// `current` は名前を変える元で、同じものを指す名前（大文字・小文字だけの違いなど）を許す。
pub fn check_name(
    dir: &Path,
    name: &str,
    nested: bool,
    current: Option<&Path>,
) -> Result<PathBuf, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err(tr!(
            "名前を入れてください",
            "Enter a name",
            "이름을 입력하세요"
        ));
    }
    if name.contains('\0') {
        return Err(tr!(
            "名前に使えない文字が含まれています",
            "The name contains a character that is not allowed",
            "이름에 사용할 수 없는 문자가 있습니다"
        ));
    }
    if !nested && name.contains('/') {
        return Err(tr!(
            "名前に「/」は使えません",
            "The name cannot contain “/”",
            "이름에 “/”를 사용할 수 없습니다"
        ));
    }
    let relative = Path::new(name);
    // `.`・`..`・絶対パスで、ほかの場所を指させない。
    let mut parts = name.trim_end_matches('/').split('/');
    if relative.is_absolute()
        || parts.any(|part| part.is_empty() || part == "." || part == "..")
        || !relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(tr!(
            "この名前は使えません",
            "This name cannot be used",
            "이 이름은 사용할 수 없습니다"
        ));
    }
    let path = dir.join(relative.components().collect::<PathBuf>());
    if exists(&path) && !current.is_some_and(|current| is_same_entry(current, &path)) {
        return Err(name_taken());
    }
    Ok(path)
}

/// `path` に何かあるか。リンク先のないシンボリックリンクも、あるとみなす。
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// `a` と `b` が同じディレクトリの同じエントリか。大文字・小文字を区別しないファイルシステムでは、
/// `Readme` と `README` が同じになる。
fn is_same_entry(a: &Path, b: &Path) -> bool {
    let same_name = |a: &Path, b: &Path| {
        let lower = |path: &Path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
        };
        lower(a) == lower(b)
    };
    a.parent() == b.parent()
        && same_name(a, b)
        && fs::symlink_metadata(a)
            .ok()
            .zip(fs::symlink_metadata(b).ok())
            .is_some_and(|(a, b)| (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

fn name_taken() -> &'static str {
    tr!(
        "同じ名前のファイルかディレクトリがすでにあります",
        "A file or directory with the same name already exists",
        "같은 이름의 파일이나 디렉터리가 이미 있습니다"
    )
}

fn already_exists() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, name_taken())
}

fn invalid_input(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

fn create_parent(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), fs::create_dir_all)
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    // `rename` は、行き先のファイルや空のディレクトリを黙って置き換える。
    if exists(to) && !is_same_entry(from, to) {
        return Err(already_exists());
    }
    refuse_inside_itself(from, to)?;
    fs::rename(from, to)
}

fn copy_into(from: &Path, into: &Path) -> io::Result<PathBuf> {
    let name = from.file_name().ok_or_else(|| {
        invalid_input(tr!(
            "コピーできないパスです",
            "This path cannot be copied",
            "복사할 수 없는 경로입니다"
        ))
    })?;
    refuse_inside_itself(from, into)?;
    let is_dir = fs::symlink_metadata(from)?.is_dir();
    let to = (0..MAX_COPIES)
        .map(|number| into.join(numbered_name(name, is_dir, number)))
        .find(|path| !exists(path))
        .ok_or_else(already_exists)?;
    copy(from, &to)?;
    Ok(to)
}

/// ディレクトリを、それ自身の中には移動もコピーもできない。
fn refuse_inside_itself(from: &Path, to: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(from)?.is_dir() {
        return Ok(());
    }
    // 行き先はまだないかもしれないので、ある所まで遡って実際のパスで比べる。
    let from = from.canonicalize()?;
    let inside = to
        .ancestors()
        .find_map(|ancestor| ancestor.canonicalize().ok())
        .is_some_and(|to| to.starts_with(&from));
    if inside {
        return Err(invalid_input(tr!(
            "ディレクトリを、それ自身の中には入れられません",
            "A directory cannot be placed inside itself",
            "디렉터리를 자기 자신 안에 넣을 수 없습니다"
        )));
    }
    Ok(())
}

/// `number` 番目の候補の名前。`a.rs`、`a copy.rs`、`a copy 2.rs`、…
fn numbered_name(name: &OsStr, is_dir: bool, number: usize) -> OsString {
    if number == 0 {
        return name.to_owned();
    }
    let path = Path::new(name);
    let (stem, extension) = match path.extension() {
        Some(extension) if !is_dir => (path.file_stem().unwrap_or(name), Some(extension)),
        _ => (name, None),
    };
    let mut result = stem.to_owned();
    result.push(" copy");
    if number > 1 {
        result.push(format!(" {number}"));
    }
    if let Some(extension) = extension {
        result.push(".");
        result.push(extension);
    }
    result
}

/// `from` を `to` にコピーする。シンボリックリンクは、リンクのままコピーする。
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(from)?;
    if metadata.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if metadata.is_dir() {
        fs::create_dir(to)?;
        // 書き込めないディレクトリもあるので、権限は中身の後に合わせる。
        let copied =
            copy_contents(from, to).and_then(|()| fs::set_permissions(to, metadata.permissions()));
        if copied.is_err() {
            // いま作ったばかりのディレクトリなので、途中までのコピーごと消してよい。
            fs::remove_dir_all(to).ok();
        }
        copied
    } else if metadata.is_file() {
        fs::copy(from, to).map(drop)
    } else {
        // 名前付きパイプなどを開くと、相手を待って止まってしまう。
        let name = display_name(from);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            tr_format!(
                "{name} は通常のファイルではありません",
                "{name} is not a regular file",
                "{name}은(는) 일반 파일이 아닙니다"
            ),
        ))
    }
}

fn copy_contents(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// ゴミ箱に移し、その中でのパスを返す。
#[cfg(target_os = "macos")]
fn trash(path: &Path) -> io::Result<Option<PathBuf>> {
    use objc2_foundation::{NSFileManager, NSURL};

    let url = NSURL::from_file_path(path).ok_or_else(|| {
        invalid_input(tr!(
            "正しくないパスです",
            "Invalid path",
            "잘못된 경로입니다"
        ))
    })?;
    let mut trashed = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut trashed))
        .map_err(|error| io::Error::other(error.localizedDescription().to_string()))?;
    Ok(trashed.and_then(|url| url.to_file_path()))
}

/// `gio` は GNOME 以外のデスクトップにも、GLib とともに入っている。移した先は知らせてこない。
#[cfg(not(target_os = "macos"))]
fn trash(path: &Path) -> io::Result<Option<PathBuf>> {
    let output = std::process::Command::new("gio")
        .args(["trash", "--"])
        .arg(path)
        .output()?;
    if output.status.success() {
        return Ok(None);
    }
    Err(io::Error::other(
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use super::{
        FileOperation, OperationLabel, check_name, describe_paths, rebase, run_all, run_each,
    };
    use crate::localization::{self, Language};
    use crate::rewrite::Rewrite;
    use crate::settings::Settings;

    /// ```text
    /// root
    ///   dir/
    ///     sub/
    ///       deep.txt
    ///   a.txt
    /// ```
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("dir/sub")).unwrap();
        fs::write(dir.path().join("dir/sub/deep.txt"), "deep").unwrap();
        fs::write(dir.path().join("a.txt"), "a").unwrap();
        dir
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn copy_into(from: PathBuf, into: PathBuf) -> std::io::Result<PathBuf> {
        FileOperation::CopyInto { from, into }
            .run()
            .map(Option::unwrap)
    }

    fn rename(from: PathBuf, to: PathBuf) -> std::io::Result<Option<PathBuf>> {
        FileOperation::Rename { from, to }.run()
    }

    #[test]
    fn check_name_accepts_a_new_name_and_trims_it() {
        let dir = project();
        let root = dir.path();

        for nested in [false, true] {
            assert_eq!(
                check_name(root, "  new.txt ", nested, None),
                Ok(root.join("new.txt"))
            );
        }
        assert_eq!(
            check_name(root, "x/y/z.txt", true, None),
            Ok(root.join("x/y/z.txt"))
        );
    }

    #[test]
    fn check_name_refuses_names_that_are_empty_or_point_elsewhere() {
        let dir = project();

        for nested in [false, true] {
            for name in [
                "",
                "  ",
                ".",
                "..",
                "../a",
                "/etc/passwd",
                "a/../../b",
                "a//b",
                "./a",
                "a/.",
                "a\0b",
            ] {
                assert!(
                    check_name(dir.path(), name, nested, None).is_err(),
                    "{name:?} nested={nested}"
                );
            }
        }
        // 途中のディレクトリを書けないときは、`/` を使えない。
        assert!(check_name(dir.path(), "x/y", false, None).is_err());
    }

    #[test]
    fn check_name_refuses_existing_entries_including_broken_links() {
        let dir = project();
        symlink("nowhere", dir.path().join("broken")).unwrap();

        for name in ["a.txt", "dir", "broken"] {
            assert!(check_name(dir.path(), name, false, None).is_err(), "{name}");
        }
        assert!(check_name(dir.path(), "dir/sub/deep.txt", true, None).is_err());
        // ほかのファイルの名前には変えられない。
        let current = dir.path().join("dir");
        assert!(check_name(dir.path(), "a.txt", false, Some(&current)).is_err());
    }

    #[test]
    fn a_rename_may_keep_the_name_or_change_only_its_case() {
        let dir = project();
        let current = dir.path().join("a.txt");

        assert_eq!(
            check_name(dir.path(), "a.txt", false, Some(&current)),
            Ok(current.clone())
        );
        let upper = check_name(dir.path(), "A.TXT", false, Some(&current)).unwrap();
        rename(current, upper).unwrap();

        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(names.iter().any(|name| name == "A.TXT"), "{names:?}");
        assert!(!names.iter().any(|name| name == "a.txt"), "{names:?}");
    }

    #[test]
    fn creating_makes_parent_directories_and_never_overwrites() {
        let dir = project();
        let file = dir.path().join("x/y/new.txt");
        let folder = dir.path().join("p/q");

        assert_eq!(
            FileOperation::CreateFile(file.clone()).run().unwrap(),
            Some(file.clone())
        );
        assert_eq!(
            FileOperation::CreateDirectory(folder.clone())
                .run()
                .unwrap(),
            Some(folder.clone())
        );

        assert_eq!(read(&file), "");
        assert!(folder.is_dir());
        let existing = dir.path().join("a.txt");
        assert!(FileOperation::CreateFile(existing.clone()).run().is_err());
        assert!(FileOperation::CreateDirectory(folder).run().is_err());
        assert_eq!(read(&existing), "a");
    }

    #[test]
    fn renaming_moves_but_never_replaces_an_entry() {
        let dir = project();
        let a = dir.path().join("a.txt");
        fs::write(dir.path().join("b.txt"), "b").unwrap();
        fs::create_dir(dir.path().join("empty")).unwrap();
        symlink("nowhere", dir.path().join("broken")).unwrap();

        for target in ["b.txt", "broken"] {
            assert!(
                rename(a.clone(), dir.path().join(target)).is_err(),
                "{target}"
            );
        }
        // `rename(2)` なら、空のディレクトリを置き換えてしまう。
        assert!(rename(dir.path().join("dir"), dir.path().join("empty")).is_err());
        assert_eq!(read(&a), "a");
        assert_eq!(read(&dir.path().join("b.txt")), "b");

        let moved = dir.path().join("dir/moved.txt");
        assert_eq!(
            rename(a.clone(), moved.clone()).unwrap(),
            Some(moved.clone())
        );
        assert!(!a.exists());
        assert_eq!(read(&moved), "a");
    }

    #[test]
    fn a_broken_link_can_be_renamed() {
        let dir = project();
        let from = dir.path().join("broken");
        let to = dir.path().join("renamed");
        symlink("nowhere", &from).unwrap();

        rename(from.clone(), to.clone()).unwrap();

        assert!(fs::symlink_metadata(&from).is_err());
        assert_eq!(fs::read_link(&to).unwrap(), Path::new("nowhere"));
    }

    #[test]
    fn a_directory_cannot_be_moved_or_copied_into_itself() {
        let dir = project();
        let source = dir.path().join("dir");
        symlink("dir/sub", dir.path().join("shortcut")).unwrap();

        for into in [
            source.clone(),
            source.join("sub"),
            dir.path().join("shortcut"),
        ] {
            assert!(copy_into(source.clone(), into.clone()).is_err(), "{into:?}");
            assert!(
                rename(source.clone(), into.join("dir")).is_err(),
                "{into:?}"
            );
        }
        assert_eq!(fs::read_dir(source.join("sub")).unwrap().count(), 1);
    }

    #[test]
    fn copies_get_numbered_names_that_keep_the_extension_of_files() {
        let dir = project();
        let root = dir.path().to_path_buf();
        fs::create_dir(root.join("v1.0")).unwrap();
        fs::write(root.join(".env"), "").unwrap();

        for (source, expected) in [
            ("a.txt", "a copy.txt"),
            ("a.txt", "a copy 2.txt"),
            ("a.txt", "a copy 3.txt"),
            ("v1.0", "v1.0 copy"),
            (".env", ".env copy"),
        ] {
            let copy = copy_into(root.join(source), root.clone()).unwrap();
            assert_eq!(copy, root.join(expected));
        }
        // 同じ名前がなければ、そのまま。
        let copy = copy_into(root.join("a.txt"), root.join("dir")).unwrap();
        assert_eq!(copy, root.join("dir/a.txt"));
        assert_eq!(read(&copy), "a");
    }

    #[test]
    fn copying_a_directory_copies_its_tree_and_keeps_links_as_links() {
        let dir = project();
        let source = dir.path().join("dir");
        symlink("sub/deep.txt", source.join("link")).unwrap();
        symlink("..", source.join("cycle")).unwrap();

        let copy = copy_into(source.clone(), dir.path().to_path_buf()).unwrap();

        assert_eq!(read(&copy.join("sub/deep.txt")), "deep");
        assert_eq!(
            fs::read_link(copy.join("link")).unwrap(),
            Path::new("sub/deep.txt")
        );
        assert_eq!(fs::read_link(copy.join("cycle")).unwrap(), Path::new(".."));
        // 元はそのまま残る。
        assert_eq!(read(&source.join("sub/deep.txt")), "deep");
    }

    #[test]
    fn a_directory_copy_that_fails_midway_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a");
        let into = dir.path().join("into");
        fs::create_dir_all(from.join("inner")).unwrap();
        fs::create_dir(&into).unwrap();
        // ソケットは通常のファイルではないので、コピーできない。
        let _socket = std::os::unix::net::UnixListener::bind(from.join("inner/s")).unwrap();

        let result = FileOperation::CopyInto {
            from,
            into: into.clone(),
        }
        .run();

        assert!(result.is_err());
        assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
    }

    // ---- 取り消しと説明 ----

    fn renaming(from: &str, to: &str) -> FileOperation {
        FileOperation::Rename {
            from: PathBuf::from(from),
            to: PathBuf::from(to),
        }
    }

    #[test]
    fn making_something_is_reversed_by_trashing_the_result() {
        let made = Path::new("/p/a copy");
        for operation in [
            FileOperation::CreateFile("/p/a".into()),
            FileOperation::CreateDirectory("/p/a".into()),
            FileOperation::CopyInto {
                from: "/q/a".into(),
                into: "/p".into(),
            },
        ] {
            assert_eq!(
                operation.reverse(Some(made)),
                Some(FileOperation::Trash(made.to_path_buf())),
                "{operation:?}"
            );
            assert_eq!(operation.reverse(None), None, "{operation:?}");
        }
    }

    #[test]
    fn renaming_and_trashing_are_reversed_by_renaming_back() {
        assert_eq!(
            renaming("/p/a", "/q/b").reverse(Some(Path::new("/q/b"))),
            Some(renaming("/q/b", "/p/a"))
        );
        let trash = FileOperation::Trash("/p/a".into());
        assert_eq!(
            trash.reverse(Some(Path::new("/trash/a 2"))),
            Some(renaming("/trash/a 2", "/p/a"))
        );
        // ゴミ箱の中の場所が分からなければ、戻せない。
        assert_eq!(trash.reverse(None), None);
    }

    #[test]
    fn running_the_reverse_of_a_rename_restores_the_entry() {
        let dir = project();
        for (from, to) in [
            ("a.txt", "b.txt"),
            ("a.txt", "A.TXT"),
            ("dir", "moved"),
            ("a.txt", "dir/sub/a.txt"),
        ] {
            let operation = FileOperation::Rename {
                from: dir.path().join(from),
                to: dir.path().join(to),
            };
            let result = operation.run().unwrap();

            let reverse = operation.reverse(result.as_deref()).unwrap();
            reverse.run().unwrap();

            let mut names: Vec<_> = fs::read_dir(dir.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            assert_eq!(names, ["a.txt", "dir"], "{from} -> {to}");
            assert_eq!(read(&dir.path().join("a.txt")), "a");
            assert_eq!(read(&dir.path().join("dir/sub/deep.txt")), "deep");
        }
    }

    #[test]
    fn paths_are_described_by_name_or_by_count() {
        assert_eq!(describe_paths(&["/p/a.rs"]), "「a.rs」");
        assert_eq!(describe_paths(&["/p/a.rs", "/p/b.rs"]), "2 個の項目");
    }

    #[test]
    fn a_label_names_the_kind_of_operation_and_its_subjects() {
        let copy = FileOperation::CopyInto {
            from: "/q/a".into(),
            into: "/p".into(),
        };
        for (operations, expected) in [
            (
                vec![FileOperation::CreateFile("/p/a".into())],
                "「a」の作成",
            ),
            (
                vec![FileOperation::CreateDirectory("/p/d".into())],
                "「d」の作成",
            ),
            (vec![renaming("/p/a", "/p/b")], "「a」の名前の変更"),
            (vec![renaming("/p/a", "/q/a")], "「a」の移動"),
            (
                vec![renaming("/p/a", "/q/a"), renaming("/p/b", "/q/b")],
                "2 個の項目の移動",
            ),
            (vec![copy], "「a」のコピー"),
            (
                vec![FileOperation::Trash("/p/a".into())],
                "「a」のゴミ箱への移動",
            ),
        ] {
            assert_eq!(FileOperation::label(&operations).to_string(), expected);
        }
    }

    /// 取り消しの項目は、操作した後に言語を変えても、いまの言語で出す。
    #[gpui_kit::test]
    fn a_label_follows_the_language(cx: &mut gpui_kit::TestAppContext) {
        let one = FileOperation::label(&[FileOperation::Trash("/p/a".into())]);
        let many = FileOperation::label(&[renaming("/p/a", "/q/a"), renaming("/p/b", "/q/b")]);
        let replaced = OperationLabel::Replacement(1);
        cx.update(|cx| {
            Settings::init_with_file(None, cx);
            localization::follow_settings(cx);
        });
        for (language, expected) in [
            (
                Some(Language::English),
                [
                    "move of “a” to the Trash",
                    "move of 2 items",
                    "replacement of 1 match",
                ],
            ),
            (
                Some(Language::Korean),
                ["“a” 휴지통으로 이동", "항목 2개 이동", "1곳 바꾸기"],
            ),
            // ほかのテストのために、元に戻しておく。
            (
                None,
                ["「a」のゴミ箱への移動", "2 個の項目の移動", "1 か所の置換"],
            ),
        ] {
            cx.update(|cx| Settings::set_language(language, cx));
            let shown = [&one, &many, &replaced].map(ToString::to_string);
            assert_eq!(shown, expected);
        }
    }

    /// `path`（中身は `text`）の全体を `new` にする書き換え。
    fn rewrite(path: PathBuf, text: &str, new: &str) -> FileOperation {
        let rewrite = Rewrite::new(path, text, vec![(0..text.len(), new.to_owned())]);
        FileOperation::Rewrite(rewrite.unwrap().unwrap())
    }

    fn moving(from: PathBuf, to: PathBuf) -> FileOperation {
        FileOperation::Rename { from, to }
    }

    #[test]
    fn a_failure_among_rewrites_rolls_everything_back_and_stops() {
        let dir = project();
        let root = dir.path();
        fs::write(root.join("b.txt"), "b").unwrap();
        let operations = vec![
            moving(root.join("a.txt"), root.join("moved.txt")),
            rewrite(root.join("moved.txt"), "a", "A"),
            // 中身が合わないので失敗する。
            rewrite(root.join("b.txt"), "other", "B"),
            moving(root.join("dir"), root.join("dir2")),
        ];

        let (done, failed) = run_all(operations.clone());

        assert!(done.is_empty(), "{done:?}");
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, operations[2]);
        assert_eq!(read(&root.join("a.txt")), "a");
        assert_eq!(read(&root.join("b.txt")), "b");
        assert!(!root.join("moved.txt").exists());
        assert!(root.join("dir").exists());
        assert!(!root.join("dir2").exists());
    }

    #[test]
    fn unrelated_rewrites_are_kept_when_another_fails() {
        let dir = project();
        let root = dir.path();
        fs::write(root.join("b.txt"), "b").unwrap();
        fs::write(root.join("c.txt"), "c").unwrap();
        let operations = vec![
            rewrite(root.join("a.txt"), "a", "A"),
            rewrite(root.join("b.txt"), "other", "B"),
            rewrite(root.join("c.txt"), "c", "C"),
        ];

        let (done, failed) = run_each(operations.clone());

        assert_eq!(done.len(), 2);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, operations[1]);
        let contents = ["a.txt", "b.txt", "c.txt"].map(|name| read(&root.join(name)));
        assert_eq!(contents, ["A", "b", "C"]);
    }

    #[test]
    fn a_failing_rename_in_a_batch_with_rewrites_also_rolls_back() {
        let dir = project();
        let root = dir.path();
        let operations = vec![
            moving(root.join("dir"), root.join("dir2")),
            moving(root.join("missing"), root.join("other")),
            rewrite(root.join("a.txt"), "a", "A"),
        ];

        let (done, failed) = run_all(operations);

        assert!(done.is_empty(), "{done:?}");
        assert_eq!(failed.len(), 1);
        assert_eq!(read(&root.join("dir/sub/deep.txt")), "deep");
        assert_eq!(read(&root.join("a.txt")), "a");
    }

    #[test]
    fn without_rewrites_a_failure_leaves_the_others_to_run() {
        let dir = project();
        let root = dir.path();
        let operations = vec![
            moving(root.join("a.txt"), root.join("b.txt")),
            moving(root.join("missing"), root.join("other")),
            moving(root.join("dir"), root.join("dir2")),
        ];

        let (done, failed) = run_all(operations);

        assert_eq!(done.len(), 2);
        assert_eq!(failed.len(), 1);
        assert_eq!(read(&root.join("b.txt")), "a");
        assert!(root.join("dir2/sub/deep.txt").exists());
    }

    #[test]
    fn a_rewrite_reports_its_path_and_its_reverse_restores_it() {
        let dir = project();
        let path = dir.path().join("a.txt");
        let operation = rewrite(path.clone(), "a", "longer text");

        let result = operation.run().unwrap();
        assert_eq!(result, Some(path.clone()));
        assert_eq!(read(&path), "longer text");

        let reverse = operation.reverse(result.as_deref()).unwrap();
        reverse.run().unwrap();
        assert_eq!(read(&path), "a");
        // もう一度逆にすると、やり直せる。
        reverse.reverse(Some(&path)).unwrap().run().unwrap();
        assert_eq!(read(&path), "longer text");
    }

    #[test]
    fn rebase_moves_the_path_and_what_is_inside_it() {
        let rebased = |path: &str| {
            rebase(Path::new(path), Path::new("/p/a"), Path::new("/p/b"))
                .map(|path| path.into_os_string().into_string().unwrap())
        };

        // 末尾に `/` を付けない。
        assert_eq!(rebased("/p/a"), Some("/p/b".to_owned()));
        assert_eq!(rebased("/p/a/c/d.ts"), Some("/p/b/c/d.ts".to_owned()));
        assert_eq!(rebased("/p/ab"), None);
        assert_eq!(rebased("/p"), None);
    }
}

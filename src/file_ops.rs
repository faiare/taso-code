//! ファイルとディレクトリの作成・名前の変更・移動・コピー・ゴミ箱への移動。
//!
//! どれも、すでにあるものを上書きしない。ディスクを触るので、[`check_name`] のほかは
//! バックグラウンドで呼ぶ。

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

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
}

impl FileOperation {
    /// 実行する。結果としてできたもののパスを返す（ゴミ箱に移したなら `None`）。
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
            Self::Trash(path) => trash(path).map(|()| None),
        }
    }

    /// 失敗したときの通知の見出し。
    pub fn failure_title(&self) -> String {
        match self {
            Self::CreateFile(path) | Self::CreateDirectory(path) => {
                format!("{} を作れません", display_name(path))
            }
            Self::Rename { from, to } if from.parent() == to.parent() => {
                format!("{} の名前を変えられません", display_name(from))
            }
            Self::Rename { from, .. } => format!("{} を移動できません", display_name(from)),
            Self::CopyInto { from, .. } => format!("{} をコピーできません", display_name(from)),
            Self::Trash(path) => format!("{} をゴミ箱に移せません", display_name(path)),
        }
    }
}

pub fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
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
        return Err("名前を入れてください");
    }
    if name.contains('\0') {
        return Err("名前に使えない文字が含まれています");
    }
    if !nested && name.contains('/') {
        return Err("名前に「/」は使えません");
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
        return Err("この名前は使えません");
    }
    let path = dir.join(relative.components().collect::<PathBuf>());
    if exists(&path) && !current.is_some_and(|current| is_same_entry(current, &path)) {
        return Err("同じ名前のファイルかディレクトリがすでにあります");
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

fn already_exists() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "同じ名前のファイルかディレクトリがすでにあります",
    )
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
    let name = from
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "コピーできないパスです"))?;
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
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ディレクトリを、それ自身の中には入れられません",
        ));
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
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
        // 書き込めないディレクトリもあるので、権限は中身の後に合わせる。
        fs::set_permissions(to, metadata.permissions())
    } else if metadata.is_file() {
        fs::copy(from, to).map(drop)
    } else {
        // 名前付きパイプなどを開くと、相手を待って止まってしまう。
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("{} は通常のファイルではありません", display_name(from)),
        ))
    }
}

#[cfg(target_os = "macos")]
fn trash(path: &Path) -> io::Result<()> {
    use objc2_foundation::{NSFileManager, NSURL};

    let url = NSURL::from_file_path(path)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "正しくないパスです"))?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| io::Error::other(error.localizedDescription().to_string()))
}

/// `gio` は GNOME 以外のデスクトップにも、GLib とともに入っている。
#[cfg(not(target_os = "macos"))]
fn trash(path: &Path) -> io::Result<()> {
    let output = std::process::Command::new("gio")
        .args(["trash", "--"])
        .arg(path)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(
        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    ))
}

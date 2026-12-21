//! ディレクトリの直下を 1 階層だけ読む。

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::Path;

/// ツリーに出さない名前。
const HIDDEN_NAMES: [&str; 2] = [".git", ".DS_Store"];

/// ディレクトリの直下にある 1 つのエントリ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedEntry {
    name: OsString,
    is_dir: bool,
}

impl ListedEntry {
    pub fn new(name: impl Into<OsString>, is_dir: bool) -> Self {
        Self {
            name: name.into(),
            is_dir,
        }
    }

    pub fn name(&self) -> &OsStr {
        &self.name
    }

    pub fn is_dir(&self) -> bool {
        self.is_dir
    }
}

/// ディレクトリの直下の一覧。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    entries: Vec<ListedEntry>,
    omitted: usize,
}

impl Listing {
    /// `entries` をディレクトリが先、名前の大文字・小文字を区別しない順に並べて持つ。
    /// `omitted` は上限を超えたために持たなかったエントリの数。
    pub fn new(mut entries: Vec<ListedEntry>, omitted: usize) -> Self {
        entries.sort_by_cached_key(|entry| {
            let name = entry.name.to_string_lossy();
            (!entry.is_dir, name.to_lowercase(), name.into_owned())
        });
        Self { entries, omitted }
    }

    pub fn into_parts(self) -> (Vec<ListedEntry>, usize) {
        (self.entries, self.omitted)
    }
}

/// `dir` の直下を読む。子孫には降りない。
///
/// 持つのは最初に見つかった `limit` 件までで、残りは数えるだけにする。
/// `node_modules` のように直下が膨大なディレクトリでも、使うメモリが `limit` で頭打ちになる。
/// 読めなかったエントリは飛ばす。
pub fn read_listing(dir: &Path, limit: usize) -> io::Result<Listing> {
    let mut entries = Vec::new();
    let mut omitted = 0;
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        if HIDDEN_NAMES.iter().any(|hidden| name == *hidden) {
            continue;
        }
        if entries.len() >= limit {
            omitted += 1;
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // 種類は readdir の結果から分かるので、stat するのはシンボリックリンクだけで済む。
        let is_dir = if file_type.is_symlink() {
            fs::metadata(entry.path()).is_ok_and(|metadata| metadata.is_dir())
        } else {
            file_type.is_dir()
        };
        entries.push(ListedEntry::new(name, is_dir));
    }
    Ok(Listing::new(entries, omitted))
}

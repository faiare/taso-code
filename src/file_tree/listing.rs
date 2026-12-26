//! ディレクトリの直下を 1 階層だけ読む。

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::Path;

/// ツリーに出さない名前。
const HIDDEN_NAMES: [&str; 2] = [".git", ".DS_Store"];

/// ツリーに出さない名前か。
pub fn is_hidden_name(name: &OsStr) -> bool {
    HIDDEN_NAMES.iter().any(|hidden| name == *hidden)
}

/// ディレクトリの直下にある 1 つのエントリ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedEntry {
    name: OsString,
    is_dir: bool,
    is_link: bool,
    /// 1 行にまとめて出す、下のディレクトリの名前（[`nest`](super::nesting::nest)）。
    nested: Vec<OsString>,
}

impl ListedEntry {
    pub fn new(name: impl Into<OsString>, is_dir: bool) -> Self {
        Self {
            name: name.into(),
            is_dir,
            is_link: false,
            nested: Vec::new(),
        }
    }

    pub fn name(&self) -> &OsStr {
        &self.name
    }

    pub fn is_dir(&self) -> bool {
        self.is_dir
    }

    /// シンボリックリンクか。`is_dir` は行き先の種類を表す。
    pub fn is_link(&self) -> bool {
        self.is_link
    }

    pub fn nested(&self) -> &[OsString] {
        &self.nested
    }

    pub fn set_nested(&mut self, nested: Vec<OsString>) {
        self.nested = nested;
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

    pub fn entries_mut(&mut self) -> impl Iterator<Item = &mut ListedEntry> {
        self.entries.iter_mut()
    }

    /// 直下にあるのが（リンクでない）ディレクトリ 1 つだけか。
    pub fn is_only_a_dir(&self) -> bool {
        self.omitted == 0 && matches!(&self.entries[..], [only] if only.is_dir && !only.is_link)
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
        if is_hidden_name(&name) {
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
        entries.push(ListedEntry {
            is_link: file_type.is_symlink(),
            ..ListedEntry::new(name, is_dir)
        });
    }
    Ok(Listing::new(entries, omitted))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{ListedEntry, Listing, read_listing};

    fn names(listing: Listing) -> (Vec<(String, bool)>, usize) {
        let (entries, omitted) = listing.into_parts();
        let entries = entries
            .iter()
            .map(|entry| (entry.name().to_string_lossy().into_owned(), entry.is_dir()))
            .collect();
        (entries, omitted)
    }

    #[test]
    fn listed_entry_keeps_name_and_kind() {
        let entry = ListedEntry::new("src", true);
        assert_eq!(entry.name(), "src");
        assert!(entry.is_dir());
        assert!(!ListedEntry::new("a.txt", false).is_dir());
    }

    #[test]
    fn new_puts_directories_first() {
        let listing = Listing::new(
            vec![
                ListedEntry::new("a.txt", false),
                ListedEntry::new("z", true),
                ListedEntry::new("b", true),
            ],
            0,
        );
        let (entries, _) = names(listing);
        assert_eq!(
            entries,
            [
                ("b".to_owned(), true),
                ("z".to_owned(), true),
                ("a.txt".to_owned(), false)
            ]
        );
    }

    #[test]
    fn new_sorts_names_case_insensitively_and_breaks_ties_by_exact_name() {
        let listing = Listing::new(
            vec![
                ListedEntry::new("b", false),
                ListedEntry::new("a", false),
                ListedEntry::new("B", false),
                ListedEntry::new("C", false),
            ],
            0,
        );
        let (entries, _) = names(listing);
        let order: Vec<_> = entries.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(order, ["a", "B", "b", "C"]);
    }

    #[test]
    fn into_parts_returns_the_omitted_count() {
        let (entries, omitted) = Listing::new(Vec::new(), 7).into_parts();
        assert_eq!(entries.len(), 0);
        assert_eq!(omitted, 7);
    }

    #[test]
    fn read_listing_reads_only_direct_children() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("sub/deep")).unwrap();
        fs::write(dir.path().join("sub/inner.txt"), "").unwrap();
        fs::write(dir.path().join("file.txt"), "").unwrap();

        let (entries, omitted) = names(read_listing(dir.path(), 100).unwrap());

        assert_eq!(
            entries,
            [("sub".to_owned(), true), ("file.txt".to_owned(), false)]
        );
        assert_eq!(omitted, 0);
    }

    #[test]
    fn read_listing_hides_git_and_ds_store_without_counting_them() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".DS_Store"), "").unwrap();
        fs::write(dir.path().join(".gitignore"), "").unwrap();

        let (entries, omitted) = names(read_listing(dir.path(), 1).unwrap());

        assert_eq!(entries, [(".gitignore".to_owned(), false)]);
        assert_eq!(omitted, 0);
    }

    #[test]
    fn read_listing_keeps_at_most_limit_entries_and_counts_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        for ix in 0..10 {
            fs::write(dir.path().join(format!("f{ix}")), "").unwrap();
        }

        let (entries, omitted) = names(read_listing(dir.path(), 3).unwrap());

        assert_eq!(entries.len(), 3);
        assert_eq!(omitted, 7);
    }

    #[test]
    fn read_listing_with_exactly_limit_entries_omits_nothing() {
        let dir = tempfile::tempdir().unwrap();
        for ix in 0..3 {
            fs::write(dir.path().join(format!("f{ix}")), "").unwrap();
        }

        let (entries, omitted) = names(read_listing(dir.path(), 3).unwrap());

        assert_eq!(entries.len(), 3);
        assert_eq!(omitted, 0);
    }

    #[test]
    fn read_listing_fails_for_a_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_listing(&dir.path().join("missing"), 10).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn read_listing_treats_a_symlink_to_a_directory_as_a_directory() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("real")).unwrap();
        symlink(dir.path().join("real"), dir.path().join("link")).unwrap();

        let (entries, _) = names(read_listing(dir.path(), 10).unwrap());

        assert_eq!(
            entries,
            [("link".to_owned(), true), ("real".to_owned(), true)]
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_listing_treats_a_broken_symlink_as_a_file() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        symlink(dir.path().join("gone"), dir.path().join("broken")).unwrap();

        let (entries, _) = names(read_listing(dir.path(), 10).unwrap());

        assert_eq!(entries, [("broken".to_owned(), false)]);
    }
}

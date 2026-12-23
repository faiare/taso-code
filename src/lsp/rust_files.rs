//! rust-analyzer に知らせる、プロジェクトのファイルの変更。
//!
//! rust-analyzer に自分で見張らせると、ディレクトリを 1 つずつ見張り、数が多いプロジェクトでは
//! 準備に数十秒かかる。そこで見張りを引き受け、変わったファイルをこちらから知らせる。
//! 知らせはファイルごとでないと効かない（ディレクトリのパスを渡しても、中を読み直さない）ので、
//! ディレクトリの移動や、どこが変わったか分からないときのために、ファイルの一覧を持つ。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::{FileChangeType, FileEvent};

use super::uri;
use crate::file_watcher::FileChanges;

/// プロジェクトの中の、rust-analyzer が読むファイル。ディスクを読むので、バックグラウンドで使う。
pub struct RustFiles {
    root: PathBuf,
    known: BTreeSet<PathBuf>,
}

impl RustFiles {
    pub fn scan(root: PathBuf) -> Self {
        let known = files_in(&root);
        Self { root, known }
    }

    /// `changes` を一覧に反映して、rust-analyzer に知らせる形にする。
    pub fn update(&mut self, changes: &FileChanges) -> Vec<FileEvent> {
        let mut reported = BTreeSet::new();
        if changes.needs_rescan() {
            reported.append(&mut self.files_changed_in(&self.root));
        }
        for path in changes.paths() {
            if is_ignored(path, &self.root) {
                continue;
            }
            if is_read(path) {
                reported.insert(path.clone());
            } else {
                reported.append(&mut self.files_changed_in(path));
            }
        }
        reported
            .into_iter()
            .filter_map(|path| {
                let uri = uri::from_path(&path);
                let change = if !path.is_file() {
                    self.known.remove(&path);
                    FileChangeType::DELETED
                } else if self.known.insert(path) {
                    FileChangeType::CREATED
                } else {
                    FileChangeType::CHANGED
                };
                Some(FileEvent::new(uri?, change))
            })
            .collect()
    }

    /// `dir` の中に、前にあったファイルと、いまあるファイル。
    fn files_changed_in(&self, dir: &Path) -> BTreeSet<PathBuf> {
        let mut files = files_in(dir);
        files.extend(
            self.known
                .range(dir.to_path_buf()..)
                .take_while(|path| path.starts_with(dir))
                .cloned(),
        );
        files
    }
}

/// rust-analyzer が読む種類のファイルか（rust-analyzer が見張りを求めてくるもの）。
fn is_read(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "rs" || extension == "md")
        || path.file_name().is_some_and(|name| {
            ["Cargo.toml", "Cargo.lock", "rust-analyzer.toml"]
                .iter()
                .any(|read| name == *read)
        })
}

/// 知らせなくてよいパスか。隠しディレクトリの中と、ビルドの出力（ビルドスクリプトが作った
/// ソースは除く）。
fn is_ignored(path: &Path, root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return true;
    };
    let mut dir = root.to_path_buf();
    let mut parts = relative.components();
    while let Some(part) = parts.next() {
        dir.push(part);
        if is_hidden(&dir) {
            return true;
        }
        if is_build_output(&dir) {
            let generated = parts
                .skip_while(|part| part.as_os_str() != "build")
                .any(|part| part.as_os_str() == "out");
            return !(generated && is_read(path));
        }
    }
    false
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

/// cargo の出力先か。同じ名前のモジュールのディレクトリと、`Cargo.toml` の隣かで見分ける。
fn is_build_output(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| name == "target")
        && dir.with_file_name("Cargo.toml").is_file()
}

/// `dir` の中の、rust-analyzer が読むファイル。`dir` がディレクトリでなければ空。
/// ディレクトリへのシンボリックリンクはたどらない（循環しうるため）。
fn files_in(dir: &Path) -> BTreeSet<PathBuf> {
    let mut files = BTreeSet::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_hidden(&path) {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if !is_build_output(&path) && !path.ends_with("node_modules") {
                    dirs.push(path);
                }
            } else if is_read(&path) {
                files.insert(path);
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    fn project(files: &[&str]) -> (tempfile::TempDir, PathBuf, RustFiles) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        for file in files {
            write(&root, file);
        }
        let files = RustFiles::scan(root.clone());
        (dir, root, files)
    }

    fn update(files: &mut RustFiles, changes: &FileChanges) -> Vec<(String, FileChangeType)> {
        let root = uri::from_path(&files.root).unwrap();
        files
            .update(changes)
            .into_iter()
            .map(|event| {
                let path = event.uri.as_str().strip_prefix(root.as_str()).unwrap();
                (path.trim_start_matches('/').to_owned(), event.typ)
            })
            .collect()
    }

    fn changed(root: &Path, paths: &[&str]) -> FileChanges {
        FileChanges::of(paths.iter().map(|path| root.join(path)))
    }

    fn rescan(root: &Path) -> FileChanges {
        let changes = FileChanges::of((0..3_000).map(|ix| root.join(format!("{ix}"))));
        assert!(changes.needs_rescan());
        changes
    }

    #[test]
    fn only_files_that_rust_analyzer_reads_are_reported() {
        let (_dir, root, mut files) = project(&[
            "Cargo.toml",
            "Cargo.lock",
            "README.md",
            "src/main.rs",
            "src/target/mod.rs",
            "src/logo.png",
            "target/debug/build/a/out/generated.rs",
            "target/debug/a.rs",
            ".git/a.rs",
            ".claude/worktrees/a/src/main.rs",
        ]);
        write(&root, "src/new.rs");
        fs::remove_file(root.join("README.md")).unwrap();

        let sent = update(
            &mut files,
            &changed(
                &root,
                &[
                    "Cargo.toml",
                    "Cargo.lock",
                    "README.md",
                    "src/main.rs",
                    "src/new.rs",
                    "src/target/mod.rs",
                    "src/logo.png",
                    "target",
                    "target/debug/build/a/out/generated.rs",
                    "target/debug/a.rs",
                    ".git/a.rs",
                    ".claude/worktrees/a/src/main.rs",
                    "/outside.rs",
                ],
            ),
        );

        let sent: Vec<_> = sent
            .iter()
            .map(|(path, typ)| (path.as_str(), *typ))
            .collect();
        assert_eq!(
            sent,
            [
                ("Cargo.lock", FileChangeType::CHANGED),
                ("Cargo.toml", FileChangeType::CHANGED),
                ("README.md", FileChangeType::DELETED),
                ("src/main.rs", FileChangeType::CHANGED),
                ("src/new.rs", FileChangeType::CREATED),
                ("src/target/mod.rs", FileChangeType::CHANGED),
                (
                    "target/debug/build/a/out/generated.rs",
                    FileChangeType::CREATED
                ),
            ]
        );
    }

    #[test]
    fn a_moved_directory_is_reported_as_the_files_in_it() {
        let (_dir, root, mut files) = project(&["Cargo.toml", "src/old/a.rs", "src/older.rs"]);
        fs::rename(root.join("src/old"), root.join("src/new")).unwrap();

        assert_eq!(
            update(&mut files, &changed(&root, &["src/old", "src/new"])),
            [
                ("src/new/a.rs".to_owned(), FileChangeType::CREATED),
                ("src/old/a.rs".to_owned(), FileChangeType::DELETED),
            ]
        );
        // 移動した先も覚えている。
        fs::remove_dir_all(root.join("src/new")).unwrap();
        assert_eq!(
            update(&mut files, &changed(&root, &["src/new"])),
            [("src/new/a.rs".to_owned(), FileChangeType::DELETED)]
        );
    }

    #[test]
    fn every_file_is_reported_when_the_changes_are_unknown() {
        let (_dir, root, mut files) = project(&[
            "Cargo.toml",
            "src/gone.rs",
            "src/main.rs",
            "target/debug/a.rs",
            "node_modules/a/README.md",
        ]);
        fs::remove_file(root.join("src/gone.rs")).unwrap();
        write(&root, "src/new.rs");

        assert_eq!(
            update(&mut files, &rescan(&root)),
            [
                ("Cargo.toml".to_owned(), FileChangeType::CHANGED),
                ("src/gone.rs".to_owned(), FileChangeType::DELETED),
                ("src/main.rs".to_owned(), FileChangeType::CHANGED),
                ("src/new.rs".to_owned(), FileChangeType::CREATED),
            ]
        );
    }
}

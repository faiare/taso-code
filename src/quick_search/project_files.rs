//! プロジェクトのファイルの一覧。
//!
//! 索引は持たず、検索を開くたびに調べる（開いていない間のメモリと、見張りの手間を使わない）。

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use crate::exclusions::ExcludedDirs;
use crate::git::{Repository, compose};

/// Git を使えないときに調べる、ファイルとディレクトリの数の上限。
const LIMIT: usize = 100_000;

/// `root` の中のファイルの、`root` からのパス。`excluded` の中のものは除く。`repository` があれば、
/// 無視しているものも除く。
pub fn list(root: &Path, repository: Option<&Repository>, excluded: &ExcludedDirs) -> Vec<String> {
    let Some(mut files) = repository.and_then(|repository| repository.files().ok()) else {
        return walk(root, excluded);
    };
    // `git` とディスクで、日本語の名前の正規化が違うことがある。
    let excluded: HashSet<String> = excluded
        .dirs()
        .filter_map(|dir| dir.strip_prefix(root).ok()?.to_str())
        .map(|dir| compose(dir).into_owned())
        .collect();
    if !excluded.is_empty() {
        files.retain(|file| {
            let file = compose(file);
            !file
                .match_indices('/')
                .any(|(end, _)| excluded.contains(&file[..end]))
        });
    }
    files
}

fn walk(root: &Path, excluded: &ExcludedDirs) -> Vec<String> {
    let mut files = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    let mut seen = 0;
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > LIMIT {
                return files;
            }
            // リンクの先のディレクトリには入らない（輪になっていることがある）。
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let path = entry.path();
                if entry.file_name() != ".git" && !excluded.is_excluded_dir(&path) {
                    dirs.push(path);
                }
            } else if let Some(path) = entry.path().strip_prefix(root).ok().and_then(Path::to_str) {
                files.push(path.to_owned());
            }
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::list;
    use crate::exclusions::ExcludedDirs;
    use crate::git::Repository;
    use crate::git::test_repo::{git, init};

    fn sorted(mut files: Vec<String>) -> Vec<String> {
        files.sort();
        files
    }

    #[test]
    fn without_git_excluded_directories_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "src/a.rs",
            "src/target.rs",
            "target/o",
            ".git/x",
            "日本.txt",
        ] {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let excluded = ExcludedDirs::of([dir.path().join("target")]);
        assert_eq!(
            sorted(list(dir.path(), None, &excluded)),
            ["src/a.rs", "src/target.rs", "日本.txt"]
        );
    }

    #[test]
    fn a_repository_lists_tracked_and_new_files_but_not_ignored_ones() {
        let dir = init();
        let root = dir.path().canonicalize().unwrap();
        for name in ["app/日本.txt", "app/new.txt", "app/out.log", "top.txt"] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        git(&root, &["add", "app/日本.txt"]);

        let repository = Repository::discover(&root).unwrap();
        assert_eq!(
            sorted(list(&root, Some(&repository), &ExcludedDirs::default())),
            [
                ".gitignore",
                "README.md",
                "app/new.txt",
                "app/日本.txt",
                "top.txt"
            ]
        );
        // サブディレクトリを開いたときは、その中だけを、そこからのパスで返す。
        let app = root.join("app");
        let repository = Repository::discover(&app).unwrap();
        assert_eq!(
            sorted(list(&app, Some(&repository), &ExcludedDirs::default())),
            ["new.txt", "日本.txt"]
        );
    }

    #[test]
    fn a_repository_leaves_out_tracked_files_in_excluded_directories() {
        let dir = init();
        let root = dir.path().canonicalize().unwrap();
        // 「デ」は、名前の形（NFC・NFD）で違うバイトになる。
        let decomposed = "テ\u{3099}ータ";
        for name in [
            "lib/a.txt",
            "library.txt",
            "src/lib/b.txt",
            &format!("{decomposed}/c.txt"),
        ] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        git(&root, &["add", "."]);
        let repository = Repository::discover(&root).unwrap();
        let excluded = ExcludedDirs::of([root.join("lib"), root.join(decomposed)]);
        assert_eq!(
            sorted(list(&root, Some(&repository), &excluded)),
            ["README.md", "library.txt", "src/lib/b.txt"]
        );
    }
}

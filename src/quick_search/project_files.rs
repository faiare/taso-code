//! プロジェクトのファイルの一覧。
//!
//! 索引は持たず、検索を開くたびに調べる（開いていない間のメモリと、見張りの手間を使わない）。

use std::fs;
use std::path::Path;

use crate::git::Repository;

/// Git を使えないときに、中を調べないディレクトリ。
const SKIPPED: [&str; 4] = [".git", "node_modules", "target", "vendor"];

/// Git を使えないときに調べる、ファイルとディレクトリの数の上限。
const LIMIT: usize = 100_000;

/// `root` の中のファイルの、`root` からのパス。`repository` があれば、無視しているものを除く。
pub fn list(root: &Path, repository: Option<&Repository>) -> Vec<String> {
    repository
        .and_then(|repository| repository.files().ok())
        .unwrap_or_else(|| walk(root))
}

fn walk(root: &Path) -> Vec<String> {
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
                if !SKIPPED.iter().any(|name| entry.file_name() == *name) {
                    dirs.push(entry.path());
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
    use crate::git::Repository;
    use crate::git::test_repo::{git, init};

    fn sorted(mut files: Vec<String>) -> Vec<String> {
        files.sort();
        files
    }

    #[test]
    fn without_git_dependencies_and_build_outputs_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["src/a.rs", "node_modules/x/i.js", "target/o", "日本.txt"] {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        assert_eq!(sorted(list(dir.path(), None)), ["src/a.rs", "日本.txt"]);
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
            sorted(list(&root, Some(&repository))),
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
            sorted(list(&app, Some(&repository))),
            ["new.txt", "日本.txt"]
        );
    }
}

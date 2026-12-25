//! php-taso-lsp に知らせる、ファイルの変更。

use std::path::Path;

use lsp_types::{FileChangeType, FileEvent};

use super::uri;

/// `root` の下の `path` の変更を知らせる形にする。索引に関わらないものは `None`。
///
/// 自分では見張らないので、知らせないと、作ったクラスも見つからないままになる。
pub fn file_event(path: &Path, root: &Path) -> Option<FileEvent> {
    let relative = path.strip_prefix(root).ok()?;
    let ignored = relative
        .components()
        .any(|part| part.as_os_str() == ".git" || part.as_os_str() == "node_modules")
        || relative
            .ancestors()
            .any(|dir| dir.ends_with("storage/framework"));
    let is_dir = path.is_dir();
    let concerns_index = match path.extension() {
        Some(extension) => extension == "php" || is_dir || is_schema_dump(path),
        // 消えたものは、もう種類を調べられないので、ディレクトリだったかもしれないものを含める。
        None => is_dir || !path.exists(),
    };
    if ignored || !concerns_index {
        return None;
    }
    let change = if is_dir {
        FileChangeType::CREATED
    } else if path.exists() {
        FileChangeType::CHANGED
    } else {
        FileChangeType::DELETED
    };
    Some(FileEvent::new(uri::from_path(path)?, change))
}

/// `php artisan schema:dump` が書き出すファイルか。モデルの列は、マイグレーションとここから分かる。
fn is_schema_dump(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with("-schema.sql") || name.ends_with("-schema.dump"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use lsp_types::FileChangeType;

    use super::file_event;
    use crate::lsp::uri;

    /// `root` の下に、`files` を置いたプロジェクト。
    fn project(files: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir_all(&root).unwrap();
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        (dir, root)
    }

    #[test]
    fn a_change_is_told_as_created_directory_changed_file_or_deleted() {
        let (_dir, root) = project(&[
            "app/User.php",
            "vendor/a/b/C.php",
            "database/schema/mysql-schema.sql",
            "database/schema/pgsql-schema.dump",
        ]);
        for (path, kind) in [
            ("app/User.php", FileChangeType::CHANGED),
            ("vendor/a/b/C.php", FileChangeType::CHANGED),
            ("app", FileChangeType::CREATED),
            ("app/Gone.php", FileChangeType::DELETED),
            ("database/schema/mysql-schema.sql", FileChangeType::CHANGED),
            ("database/schema/pgsql-schema.dump", FileChangeType::CHANGED),
            ("database/schema/sqlite-schema.sql", FileChangeType::DELETED),
            // 消えたものは、ディレクトリだったかを調べられない。
            ("app/Removed", FileChangeType::DELETED),
        ] {
            let event = file_event(&root.join(path), &root).expect(path);
            assert_eq!(event.typ, kind, "{path}");
            assert_eq!(
                event.uri,
                uri::from_path(&root.join(path)).unwrap(),
                "{path}"
            );
        }
    }

    #[test]
    fn changes_that_cannot_matter_to_the_index_are_not_told() {
        let files = [
            ".git/hooks/a.php",
            "node_modules/a/b.php",
            "front/node_modules/a.php",
            "storage/framework/views/a.php",
            "backend/storage/framework/views/a.php",
            "public/app.js",
            "composer.lock",
            "database/seed.sql",
            "backup.dump",
        ];
        let (dir, root) = project(&files);
        for path in files {
            assert!(file_event(&root.join(path), &root).is_none(), "{path}");
        }
        let outside = dir.path().canonicalize().unwrap().join("outside.php");
        assert!(file_event(&outside, &root).is_none());
    }

    #[test]
    fn existing_files_without_an_extension_that_are_not_php_are_not_told() {
        let files = [".env", "LICENSE", ".gitignore", "Dockerfile"];
        let (_dir, root) = project(&files);
        let told: Vec<_> = files
            .iter()
            .filter(|path| file_event(&root.join(path), &root).is_some())
            .collect();
        assert!(told.is_empty(), "{told:?}");
    }
}

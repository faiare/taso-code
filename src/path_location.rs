//! ファイルやディレクトリを見せる場所。プロジェクトの中ならファイルツリー、外なら OS の
//! ファイルマネージャー。
//!
//! 見せるのは `Workbench::show_path`。中身を開いたり、実行したりはしない。

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use crate::file_tree::{is_hidden_name, reveal_label};
use crate::localization::tr;

/// 実在するパスと、それを見せる場所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathLocation {
    /// ファイルツリーに出るもの。
    InTree(PathBuf),
    /// プロジェクトの外と、中にあってもツリーに出さないもの（`.git` など）。
    Outside(PathBuf),
}

impl PathLocation {
    /// 絶対パス `path` を、`root` のプロジェクトで見せる場所。実在しなければ `None`。
    ///
    /// ディスクを見るので、バックグラウンドで呼ぶ。
    pub fn find(path: &Path, root: &Path) -> Option<Self> {
        path.symlink_metadata().ok()?;
        // 書かれたままでプロジェクトの中なら、リンクをたどらない（ツリーには、リンクの名前で出る）。
        if let Some(path) = in_tree(path, root) {
            return Some(Self::InTree(path));
        }
        let real = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => parent.canonicalize().ok()?.join(name),
            _ => path.canonicalize().ok()?,
        };
        Some(match in_tree(&real, root) {
            Some(path) => Self::InTree(path),
            None => Self::Outside(real),
        })
    }

    pub fn path(&self) -> &Path {
        match self {
            Self::InTree(path) | Self::Outside(path) => path,
        }
    }

    /// 見せる操作の名前。
    pub fn show_label(&self) -> &'static str {
        match self {
            Self::InTree(_) => tr!(
                "ファイルツリーで表示",
                "Show in file tree",
                "파일 트리에서 보기"
            ),
            Self::Outside(_) => reveal_label(),
        }
    }
}

/// `path` が、`root` のツリーに出るものなら、余分な `/` や `.` を除いたパス。
fn in_tree(path: &Path, root: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(root).ok()?;
    let shown = relative.components().all(|component| match component {
        Component::Normal(name) => !is_hidden_name(name),
        Component::CurDir => true,
        _ => false,
    });
    shown.then(|| {
        root.components()
            .chain(relative.components())
            .map(Component::as_os_str)
            .collect::<Vec<&OsStr>>()
            .into_iter()
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::PathLocation::{InTree, Outside};
    use super::*;

    /// `project/src/main.rs` と、その隣の `outside.txt`。
    fn files() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        fs::create_dir_all(base.join("project/src")).unwrap();
        fs::create_dir_all(base.join("project/.git")).unwrap();
        fs::write(base.join("project/src/main.rs"), "").unwrap();
        fs::write(base.join("project/.git/config"), "").unwrap();
        fs::write(base.join("outside.txt"), "").unwrap();
        (dir, base)
    }

    #[test]
    fn paths_in_the_project_are_shown_in_the_tree() {
        let (_dir, base) = files();
        let root = base.join("project");
        let main = root.join("src/main.rs");
        for written in ["src/main.rs", "./src//main.rs", "src/../src/main.rs"] {
            let found = PathLocation::find(&root.join(written), &root);
            assert_eq!(found, Some(InTree(main.clone())), "{written}");
        }
        assert_eq!(PathLocation::find(&root, &root), Some(InTree(root.clone())));
        assert_eq!(PathLocation::find(&root.join("missing.rs"), &root), None);
    }

    #[test]
    fn other_paths_are_shown_outside() {
        let (_dir, base) = files();
        let root = base.join("project");
        let outside = base.join("outside.txt");
        assert_eq!(
            PathLocation::find(&root.join("../outside.txt"), &root),
            Some(Outside(outside))
        );
        // ツリーに出さないもの。
        let config = root.join(".git/config");
        assert_eq!(PathLocation::find(&config, &root), Some(Outside(config)));
    }

    #[test]
    fn links_are_shown_where_they_are() {
        let (_dir, base) = files();
        let root = base.join("project");
        // プロジェクトの中のリンクは、先が外でも、ツリーに出る。
        let link = root.join("link");
        std::os::unix::fs::symlink(base.join("outside.txt"), &link).unwrap();
        assert_eq!(PathLocation::find(&link, &root), Some(InTree(link)));
        // 外のリンクを通っても、中のファイルならツリーに出る。
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert_eq!(
            PathLocation::find(&alias.join("src/main.rs"), &root),
            Some(InTree(root.join("src/main.rs")))
        );
    }
}

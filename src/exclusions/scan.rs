//! 除外するディレクトリを探す走査。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::rules::{self, Names};

/// 調べるディレクトリの数の上限。超えたら、そこまでに見つけたもので済ませる。
const LIMIT: usize = 200_000;

/// `root` の中の、除外するディレクトリ。除外したものの中と `.git` には降りない。
///
/// `choices` は、利用者が決めた（`root` からのパスごとの）除外するかどうかで、表より優先する。
/// ディスクを読むので、バックグラウンドで呼ぶ。
pub fn scan(root: &Path, choices: &BTreeMap<PathBuf, bool>) -> BTreeSet<PathBuf> {
    let choice = |dir: &Path| {
        dir.strip_prefix(root)
            .ok()
            .and_then(|relative| choices.get(relative).copied())
    };
    let mut excluded = BTreeSet::new();
    // 浅いところから調べる。値は、隣に Gemfile があるか。
    let mut pending = VecDeque::from([(root.to_path_buf(), false)]);
    let mut seen = 0;
    while let Some((dir, gemfile_beside)) = pending.pop_front() {
        seen += 1;
        if seen > LIMIT {
            break;
        }
        let mut names = Names::new();
        let mut dirs = Vec::new();
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            // リンクの先には入らない（輪になっていることがある）。利用者の決めたリンクは除外する。
            let path = dir.join(&name);
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => dirs.push(name.clone()),
                Ok(kind) if kind.is_symlink() && choice(&path) == Some(true) => {
                    excluded.insert(path);
                }
                _ => {}
            }
            names.insert(name);
        }
        // 開いたディレクトリ自身は除外しない。利用者が解除したものは中を調べる。
        if dir != root && rules::excludes_by_contents(&names) && choice(&dir).is_none() {
            excluded.insert(dir);
            continue;
        }
        let parent = (dir != root).then(|| dir.file_name()).flatten();
        let has_gemfile = names.contains(OsStr::new(rules::GEMFILE));
        for name in dirs {
            let path = dir.join(&name);
            if choice(&path)
                .unwrap_or_else(|| rules::excludes(&name, &names, parent, gemfile_beside))
            {
                excluded.insert(path);
            } else {
                pending.push_back((path, has_gemfile));
            }
        }
    }
    excluded
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::scan;

    fn project(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        dir
    }

    fn found(root: &Path, choices: &[(&str, bool)]) -> Vec<String> {
        let choices: BTreeMap<PathBuf, bool> = choices
            .iter()
            .map(|(path, excluded)| (PathBuf::from(path), *excluded))
            .collect();
        scan(root, &choices)
            .iter()
            .map(|path| {
                path.strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn marked_directories_are_found_at_any_depth_but_not_inside_excluded_ones() {
        let dir = project(&[
            "Cargo.toml",
            "target/debug/x",
            "apps/web/package.json",
            "apps/web/node_modules/a/package.json",
            "apps/web/node_modules/a/node_modules/b.js",
            "docs/target/page.md",
            "tools/env/pyvenv.cfg",
            "tools/out/CMakeCache.txt",
            "ruby/Gemfile",
            "ruby/vendor/bundle/gem.rb",
            "ruby/vendor/own/a.rb",
            ".git/target/Cargo.toml",
        ]);
        assert_eq!(
            found(dir.path(), &[]),
            [
                "apps/web/node_modules",
                "ruby/vendor/bundle",
                "target",
                "tools/env",
                "tools/out",
            ]
        );
    }

    #[test]
    fn the_project_itself_is_never_excluded() {
        let dir = project(&["CMakeCache.txt", "pyvenv.cfg", "src/main.c"]);
        assert_eq!(found(dir.path(), &[]), Vec::<String>::new());
    }

    #[test]
    fn choices_win_over_the_table() {
        let dir = project(&[
            "package.json",
            "node_modules/a/package.json",
            "node_modules/a/node_modules/b.js",
            "legacy/deep/a.php",
            "env/pyvenv.cfg",
        ]);
        assert_eq!(
            found(
                dir.path(),
                &[
                    ("node_modules", false),
                    ("legacy", true),
                    ("env", false),
                    ("gone", true),
                ]
            ),
            ["legacy", "node_modules/a/node_modules"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let dir = project(&["a/b.txt"]);
        std::os::unix::fs::symlink(dir.path(), dir.path().join("a/loop")).unwrap();
        assert_eq!(found(dir.path(), &[]), Vec::<String>::new());
        assert_eq!(found(dir.path(), &[("a/loop", true)]), ["a/loop"]);
    }
}

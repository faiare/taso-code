//! 変更したファイルの一覧の行。ディレクトリの入れ子に並べる。

use std::collections::{BTreeMap, HashSet};

use gpui_kit::SharedString;

use super::api::ChangedFile;

/// 一覧の 1 行。
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Directory {
        /// リポジトリの最上位からのパス。`/` で終わるので、ファイルのパスとは重ならない。
        path: SharedString,
        /// 1 つ上の行からのパス。中が 1 つのディレクトリだけなら、1 行にまとめる。
        name: SharedString,
        depth: usize,
        collapsed: bool,
    },
    File {
        path: SharedString,
        /// 読んだファイルの中での位置。
        ix: usize,
        depth: usize,
    },
}

impl Row {
    /// 行を見分けるパス。
    pub fn path(&self) -> &SharedString {
        match self {
            Self::Directory { path, .. } | Self::File { path, .. } => path,
        }
    }
}

/// `files` を、ディレクトリ・ファイルの順に並べた行。`collapsed` は、畳んだディレクトリのパス。
pub fn rows(files: &[ChangedFile], collapsed: &HashSet<SharedString>) -> Vec<Row> {
    let mut rows = Vec::new();
    let all: Vec<usize> = (0..files.len()).collect();
    Builder { files, collapsed }.directory(&all, "", 0, &mut rows);
    rows
}

struct Builder<'a> {
    files: &'a [ChangedFile],
    collapsed: &'a HashSet<SharedString>,
}

impl<'a> Builder<'a> {
    fn directory(&self, members: &[usize], path: &str, depth: usize, rows: &mut Vec<Row>) {
        let (directories, mut direct) = self.split(members, path);
        for (name, mut members) in directories {
            let mut inner = format!("{path}{name}/");
            loop {
                let (mut inside, direct) = self.split(&members, &inner);
                if !direct.is_empty() || inside.len() != 1 {
                    break;
                }
                let Some((name, only)) = inside.pop_first() else {
                    break;
                };
                inner.push_str(name);
                inner.push('/');
                members = only;
            }
            let name = inner[path.len()..].trim_end_matches('/').to_owned().into();
            let collapsed = self.collapsed.contains(inner.as_str());
            rows.push(Row::Directory {
                path: inner.clone().into(),
                name,
                depth,
                collapsed,
            });
            if !collapsed {
                self.directory(&members, &inner, depth + 1, rows);
            }
        }
        direct.sort_by_key(|ix| &self.files[*ix].path);
        rows.extend(direct.into_iter().map(|ix| Row::File {
            path: self.files[ix].path.clone(),
            ix,
            depth,
        }));
    }

    /// `path` の中の `members` を、その下のディレクトリの名前ごとのものと、直下のものに分ける。
    fn split(&self, members: &[usize], path: &str) -> (BTreeMap<&'a str, Vec<usize>>, Vec<usize>) {
        let mut directories: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        let mut direct = Vec::new();
        for &ix in members {
            match self.files[ix].path[path.len()..].split_once('/') {
                Some((name, _)) => directories.entry(name).or_default().push(ix),
                None => direct.push(ix),
            }
        }
        (directories, direct)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{Row, rows};
    use crate::github::changes::api::ChangedFile;

    fn shown(paths: &[&str], collapsed: &[&'static str]) -> Vec<String> {
        let files: Vec<ChangedFile> = paths
            .iter()
            .map(|path| ChangedFile {
                path: (*path).to_owned().into(),
                old_path: None,
                kind: None,
                additions: 0,
                deletions: 0,
                patch: None,
            })
            .collect();
        let collapsed: HashSet<_> = collapsed.iter().map(|path| (*path).into()).collect();
        rows(&files, &collapsed)
            .iter()
            .map(|row| match row {
                Row::Directory { name, depth, .. } => format!("{}{name}/", " ".repeat(*depth)),
                Row::File { path, depth, .. } => format!("{}{path}", " ".repeat(*depth)),
            })
            .collect()
    }

    const PATHS: [&str; 4] = ["z.txt", "a/b/c/1", "a/b/d/2", "e/f/3"];

    #[test]
    fn files_are_nested_and_lone_directories_are_joined() {
        assert_eq!(
            shown(&PATHS, &[]),
            [
                "a/b/",
                " c/",
                "  a/b/c/1",
                " d/",
                "  a/b/d/2",
                "e/f/",
                " e/f/3",
                "z.txt"
            ]
        );
    }

    #[test]
    fn a_collapsed_directory_hides_what_is_inside() {
        assert_eq!(
            shown(&PATHS, &["a/b/"]),
            ["a/b/", "e/f/", " e/f/3", "z.txt"]
        );
    }
}

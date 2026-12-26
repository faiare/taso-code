//! 変更の一覧に並べる行。見出しの下に、ファイルを平らに、またはディレクトリごとに並べる。

use std::collections::{BTreeMap, HashSet};

use gpui_kit::SharedString;

use super::change_list::{Section, SectionKind};
use crate::git::Comparison;

/// 見出しの下のファイルの並べ方。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChangeLayout {
    /// 平らに並べる。
    #[default]
    Groups,
    /// ディレクトリの入れ子にする。
    Tree,
}

/// 一覧の 1 行。
#[derive(Debug)]
pub(super) enum ChangeRow {
    Heading {
        kind: SectionKind,
        /// 下に出しているファイル。畳んだディレクトリの中も含む。
        comparisons: Vec<Comparison>,
    },
    Directory {
        id: SharedString,
        section: SectionKind,
        /// リポジトリの最上位からのパス。`/` で終わる。
        path: String,
        /// 1 つ上の行からのパス。間にほかのファイルのないディレクトリは 1 行にまとめる。
        name: SharedString,
        depth: usize,
        collapsed: bool,
    },
    File {
        id: SharedString,
        /// 上にある見出し。
        section: SectionKind,
        comparison: Comparison,
        depth: usize,
        /// 同じファイルの変更が、ステージ済みとそうでないものに分かれているか。
        partial: bool,
    },
}

impl ChangeRow {
    /// 選べる行の id と見出し。
    pub fn selectable(&self) -> Option<(&SharedString, SectionKind)> {
        match self {
            Self::Heading { .. } => None,
            Self::Directory { id, section, .. } | Self::File { id, section, .. } => {
                Some((id, *section))
            }
        }
    }
}

/// `sections` のうち、パスが `terms` をすべて含むファイルの行。`collapsed` は畳んだディレクトリの
/// 行の id。絞り込んでいる間は、見つけたものを隠さないように開いて出す。
pub(super) fn rows(
    sections: &[Section],
    terms: &[&str],
    layout: ChangeLayout,
    collapsed: &HashSet<SharedString>,
) -> Vec<ChangeRow> {
    let nothing = HashSet::new();
    let paths_of = |kind| -> HashSet<&str> {
        sections
            .iter()
            .filter(|section| section.kind == kind)
            .flat_map(|section| section.files.iter().map(crate::git::ChangedFile::path))
            .collect()
    };
    let staged = paths_of(SectionKind::Staged);
    let partial: HashSet<&str> = paths_of(SectionKind::Unstaged)
        .intersection(&staged)
        .copied()
        .collect();
    let mut builder = Builder {
        rows: Vec::new(),
        collapsed: if terms.is_empty() {
            collapsed
        } else {
            &nothing
        },
        partial,
    };
    for section in sections {
        let comparisons: Vec<Comparison> = section
            .files
            .iter()
            .filter(|file| {
                let path = file.path().to_lowercase();
                terms.iter().all(|term| path.contains(term))
            })
            .map(|file| Comparison::new(section.revisions.clone(), file.clone()))
            .collect();
        if comparisons.is_empty() {
            continue;
        }
        builder.rows.push(ChangeRow::Heading {
            kind: section.kind,
            comparisons: comparisons.clone(),
        });
        let files: Vec<&Comparison> = comparisons.iter().collect();
        match layout {
            ChangeLayout::Groups => builder.files(section.kind, &files, 0),
            ChangeLayout::Tree => builder.directory(section.kind, &files, "", 0),
        }
    }
    builder.rows
}

/// ファイルの行の id。
pub(super) fn file_id(section: SectionKind, path: &str) -> SharedString {
    format!("change:{}:{path}", section.key()).into()
}

fn directory_id(section: SectionKind, path: &str) -> SharedString {
    format!("changes:{}:{path}", section.key()).into()
}

/// `id` が、見出し `section` の下で `path` のファイルを中に持つディレクトリの行か。
pub(super) fn is_directory_of(id: &str, section: SectionKind, path: &str) -> bool {
    id.strip_prefix(&*directory_id(section, ""))
        .is_some_and(|directory| path.starts_with(directory))
}

struct Builder<'a> {
    rows: Vec<ChangeRow>,
    collapsed: &'a HashSet<SharedString>,
    partial: HashSet<&'a str>,
}

impl Builder<'_> {
    fn files(&mut self, section: SectionKind, files: &[&Comparison], depth: usize) {
        self.rows.extend(files.iter().map(|comparison| {
            let path = comparison.file().path();
            ChangeRow::File {
                id: file_id(section, path),
                section,
                comparison: (*comparison).clone(),
                depth,
                partial: self.partial.contains(path),
            }
        }));
    }

    /// `path` の中の `files` を、ディレクトリ・ファイルの順に並べる。
    fn directory(&mut self, section: SectionKind, files: &[&Comparison], path: &str, depth: usize) {
        let (directories, mut direct) = split(files, path);
        for (name, files) in directories {
            let mut inner = format!("{path}{name}/");
            // 中が 1 つのディレクトリだけなら、続けて 1 行に書く。
            while let (inside, true) = {
                let (inside, direct) = split(&files, &inner);
                let single = direct.is_empty() && inside.len() == 1;
                (inside, single)
            } {
                for name in inside.keys() {
                    inner.push_str(name);
                    inner.push('/');
                }
            }
            let id = directory_id(section, &inner);
            let collapsed = self.collapsed.contains(&id);
            self.rows.push(ChangeRow::Directory {
                id,
                section,
                name: inner[path.len()..].trim_end_matches('/').to_owned().into(),
                path: inner.clone(),
                depth,
                collapsed,
            });
            if !collapsed {
                self.directory(section, &files, &inner, depth + 1);
            }
        }
        direct.sort_by_key(|comparison| comparison.file().path());
        self.files(section, &direct, depth);
    }
}

/// `path` の中の `files` を、その下のディレクトリの名前ごとのものと、直下のものに分ける。
fn split<'a>(
    files: &[&'a Comparison],
    path: &str,
) -> (BTreeMap<&'a str, Vec<&'a Comparison>>, Vec<&'a Comparison>) {
    let mut directories: BTreeMap<&str, Vec<&Comparison>> = BTreeMap::new();
    let mut direct = Vec::new();
    for &comparison in files {
        match comparison.file().path()[path.len()..].split_once('/') {
            // 入れ子のリポジトリは `/` で終わる。
            Some((name, rest)) if !rest.is_empty() => {
                directories.entry(name).or_default().push(comparison);
            }
            _ => direct.push(comparison),
        }
    }
    (directories, direct)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{ChangeLayout, ChangeRow, rows};
    use crate::git::Revisions;
    use crate::git::test_repo::{git, init};
    use crate::git_log::change_list::{Section, SectionKind};

    /// `paths` に追跡していないファイルを置いた、ステージしていない変更。
    fn unstaged(paths: &[&str]) -> Vec<Section> {
        let dir = init();
        for path in paths {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        sections(dir.path())
    }

    fn sections(dir: &std::path::Path) -> Vec<Section> {
        let changes = crate::git::Repository::discover(dir)
            .unwrap()
            .changes()
            .unwrap();
        [
            (SectionKind::Staged, Revisions::Staged, changes.staged()),
            (
                SectionKind::Unstaged,
                Revisions::Unstaged,
                changes.unstaged(),
            ),
        ]
        .map(|(kind, revisions, files)| Section {
            kind,
            revisions,
            files: files.to_vec(),
        })
        .into()
    }

    /// 行を、深さだけ字下げした名前で書く。
    fn shown(rows: &[ChangeRow]) -> Vec<String> {
        rows.iter()
            .filter_map(|row| match row {
                ChangeRow::Heading { .. } => None,
                ChangeRow::Directory {
                    name,
                    depth,
                    collapsed,
                    ..
                } => {
                    let mark = if *collapsed { "+" } else { "/" };
                    Some(format!("{}{name}{mark}", " ".repeat(*depth)))
                }
                ChangeRow::File {
                    comparison, depth, ..
                } => {
                    let (_, name) = comparison.file().dir_and_name();
                    Some(format!("{}{name}", " ".repeat(*depth)))
                }
            })
            .collect()
    }

    const PATHS: [&str; 5] = ["z.txt", "a/b/c/1.txt", "a/b/c/2.txt", "a/b/d/3.txt", "e/4"];

    #[test]
    fn a_tree_nests_directories_and_joins_those_with_nothing_beside_them() {
        let sections = unstaged(&PATHS);
        let tree = rows(&sections, &[], ChangeLayout::Tree, &HashSet::new());
        assert_eq!(
            shown(&tree),
            [
                "a/b/", " c/", "  1.txt", "  2.txt", " d/", "  3.txt", "e/", " 4", "z.txt"
            ]
        );
        let groups = rows(&sections, &[], ChangeLayout::Groups, &HashSet::new());
        assert_eq!(shown(&groups), ["1.txt", "2.txt", "3.txt", "4", "z.txt"]);
    }

    #[test]
    fn a_collapsed_directory_hides_its_files_except_while_searching() {
        let sections = unstaged(&PATHS);
        let collapsed = HashSet::from(["changes:unstaged:a/b/".into()]);

        let tree = rows(&sections, &[], ChangeLayout::Tree, &collapsed);
        assert_eq!(shown(&tree), ["a/b+", "e/", " 4", "z.txt"]);
        let ChangeRow::Heading { comparisons, .. } = &tree[0] else {
            panic!("a heading comes first");
        };
        assert_eq!(comparisons.len(), PATHS.len());

        let found = rows(&sections, &["3"], ChangeLayout::Tree, &collapsed);
        assert_eq!(shown(&found), ["a/b/d/", " 3.txt"]);
    }

    #[test]
    fn a_file_changed_on_both_sides_is_marked_as_partly_staged() {
        let dir = init();
        std::fs::write(dir.path().join("README.md"), "staged\n").unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        git(dir.path(), &["add", "."]);
        std::fs::write(dir.path().join("README.md"), "work\n").unwrap();

        let rows = rows(
            &sections(dir.path()),
            &[],
            ChangeLayout::Groups,
            &HashSet::new(),
        );

        let marked: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                ChangeRow::File { id, partial, .. } => Some((id.to_string(), *partial)),
                _ => None,
            })
            .collect();
        assert_eq!(
            marked,
            [
                ("change:staged:README.md".to_owned(), true),
                ("change:staged:a.txt".to_owned(), false),
                ("change:unstaged:README.md".to_owned(), true),
            ]
        );
    }
}

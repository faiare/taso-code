//! ファイルツリーの、いま見えている行。
//!
//! 持つのは見えている行だけで、折りたたんだディレクトリの子は捨てる。
//! 展開すると直下を読み直すので、使うメモリは開いているディレクトリの直下の数で決まる。

use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::SharedString;

use super::listing::Listing;

/// ディレクトリの開閉の状態。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirState {
    Collapsed,
    /// 展開を求められ、直下を読んでいる。
    Loading,
    Expanded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowKind {
    Directory {
        path: PathBuf,
        name: SharedString,
        state: DirState,
    },
    File {
        path: PathBuf,
        name: SharedString,
    },
    /// 上限を超えたために `dir` の直下で出さなかったエントリの数。
    Omitted {
        dir: PathBuf,
        count: usize,
    },
    /// `dir` の直下を読めなかった理由。
    Unreadable {
        dir: PathBuf,
        message: SharedString,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    depth: usize,
    kind: RowKind,
}

impl Row {
    pub fn depth(&self) -> usize {
        self.depth
    }

    pub fn kind(&self) -> &RowKind {
        &self.kind
    }

    /// 選べる行か。ディレクトリとファイルだけが選べる。
    pub fn is_selectable(&self) -> bool {
        matches!(self.kind, RowKind::Directory { .. } | RowKind::File { .. })
    }

    fn dir_state(&self) -> Option<DirState> {
        match self.kind {
            RowKind::Directory { state, .. } => Some(state),
            _ => None,
        }
    }
}

/// ルートのディレクトリから始まる、見えている行の並びと選択。
pub struct VisibleRows {
    rows: Vec<Row>,
    selected: Option<usize>,
}

impl VisibleRows {
    /// 折りたたんだ `root` の 1 行だけを持つ。
    pub fn new(root: PathBuf) -> Self {
        let name = root.file_name().map_or_else(
            || root.to_string_lossy().into_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self {
            rows: vec![Row {
                depth: 0,
                kind: RowKind::Directory {
                    path: root,
                    name: name.into(),
                    state: DirState::Collapsed,
                },
            }],
            selected: None,
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn row(&self, ix: usize) -> Option<&Row> {
        self.rows.get(ix)
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// `ix` の行を選ぶ。選べない行や範囲外なら何もしない。
    pub fn select(&mut self, ix: usize) {
        if self.rows.get(ix).is_some_and(Row::is_selectable) {
            self.selected = Some(ix);
        }
    }

    /// 次の選べる行を選ぶ。何も選んでいなければ先頭。末尾では止まる。
    pub fn select_next(&mut self) {
        let start = self.selected.map_or(0, |ix| ix + 1);
        if let Some(ix) = (start..self.rows.len()).find(|ix| self.rows[*ix].is_selectable()) {
            self.selected = Some(ix);
        }
    }

    /// 前の選べる行を選ぶ。何も選んでいなければ末尾。先頭では止まる。
    pub fn select_previous(&mut self) {
        let end = self.selected.unwrap_or(self.rows.len());
        if let Some(ix) = (0..end).rev().find(|ix| self.rows[*ix].is_selectable()) {
            self.selected = Some(ix);
        }
    }

    /// `ix` が折りたたんだディレクトリなら読み込み中にし、直下を読むべきパスを返す。
    pub fn expand(&mut self, ix: usize) -> Option<PathBuf> {
        let row = self.rows.get_mut(ix)?;
        let RowKind::Directory { path, state, .. } = &mut row.kind else {
            return None;
        };
        if *state != DirState::Collapsed {
            return None;
        }
        *state = DirState::Loading;
        Some(path.clone())
    }

    /// `ix` のディレクトリを折りたたみ、子孫の行を捨てる。
    /// 捨てた行を選んでいたら、選択は `ix` に移る。
    pub fn collapse(&mut self, ix: usize) {
        let Some(Row {
            depth,
            kind: RowKind::Directory { state, .. },
        }) = self.rows.get_mut(ix)
        else {
            return;
        };
        *state = DirState::Collapsed;
        let depth = *depth;
        let end = self.subtree_end(ix, depth);
        self.rows.drain(ix + 1..end);
        self.selected = self.selected.map(|selected| {
            if selected >= end {
                selected - (end - ix - 1)
            } else if selected > ix {
                ix
            } else {
                selected
            }
        });
    }

    /// `ix` のディレクトリが折りたたまれていれば展開し（読むべきパスを返す）、
    /// 開いて（読み込み中も含む）いれば折りたたむ。
    pub fn toggle(&mut self, ix: usize) -> Option<PathBuf> {
        match self.rows.get(ix)?.dir_state()? {
            DirState::Collapsed => self.expand(ix),
            DirState::Loading | DirState::Expanded => {
                self.collapse(ix);
                None
            }
        }
    }

    /// 読み込み中の `dir` に、読んだ結果を子の行として差し込む。
    ///
    /// 読んでいる間に折りたたまれていたら、結果は捨てる。
    pub fn finish_loading(&mut self, dir: &Path, result: io::Result<Listing>) {
        let Some(ix) = self.rows.iter().position(|row| {
            matches!(
                &row.kind,
                RowKind::Directory { path, state: DirState::Loading, .. } if path == dir
            )
        }) else {
            return;
        };
        let depth = self.rows[ix].depth + 1;
        let children: Vec<Row> = match result {
            Ok(listing) => {
                let (entries, omitted) = listing.into_parts();
                let mut children: Vec<Row> = entries
                    .into_iter()
                    .map(|entry| {
                        let path = dir.join(entry.name());
                        let name = SharedString::from(entry.name().to_string_lossy().into_owned());
                        let kind = if entry.is_dir() {
                            RowKind::Directory {
                                path,
                                name,
                                state: DirState::Collapsed,
                            }
                        } else {
                            RowKind::File { path, name }
                        };
                        Row { depth, kind }
                    })
                    .collect();
                if omitted > 0 {
                    children.push(Row {
                        depth,
                        kind: RowKind::Omitted {
                            dir: dir.to_path_buf(),
                            count: omitted,
                        },
                    });
                }
                children
            }
            Err(error) => vec![Row {
                depth,
                kind: RowKind::Unreadable {
                    dir: dir.to_path_buf(),
                    message: error.to_string().into(),
                },
            }],
        };
        if let RowKind::Directory { state, .. } = &mut self.rows[ix].kind {
            *state = DirState::Expanded;
        }
        let inserted = children.len();
        let at = ix + 1;
        self.rows.splice(at..at, children);
        if let Some(selected) = self.selected.as_mut()
            && *selected > ix
        {
            *selected += inserted;
        }
    }

    /// 選んでいるディレクトリが折りたたまれていれば展開し（読むべきパスを返す）、
    /// 開いていれば最初の子を選ぶ。
    pub fn expand_or_descend(&mut self) -> Option<PathBuf> {
        let ix = self.selected?;
        match self.rows[ix].dir_state()? {
            DirState::Collapsed => self.expand(ix),
            DirState::Loading => None,
            DirState::Expanded => {
                let child = ix + 1;
                if self
                    .rows
                    .get(child)
                    .is_some_and(|row| row.depth > self.rows[ix].depth)
                {
                    self.select(child);
                }
                None
            }
        }
    }

    /// 選んでいるディレクトリが開いていれば（読み込み中も含む）折りたたみ、
    /// そうでなければ親のディレクトリを選ぶ。
    pub fn collapse_or_ascend(&mut self) {
        let Some(ix) = self.selected else { return };
        match self.rows[ix].dir_state() {
            Some(DirState::Loading | DirState::Expanded) => self.collapse(ix),
            Some(DirState::Collapsed) | None => {
                if let Some(parent) = self.parent(ix) {
                    self.selected = Some(parent);
                }
            }
        }
    }

    /// `ix` の行の親のディレクトリの行。
    pub fn parent(&self, ix: usize) -> Option<usize> {
        let depth = self.rows.get(ix)?.depth;
        (0..ix)
            .rev()
            .find(|candidate| self.rows[*candidate].depth < depth)
    }

    /// `ix`（深さ `depth`）の子孫の行の、末尾の次の位置。
    fn subtree_end(&self, ix: usize, depth: usize) -> usize {
        self.rows[ix + 1..]
            .iter()
            .position(|row| row.depth <= depth)
            .map_or(self.rows.len(), |offset| ix + 1 + offset)
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::{Path, PathBuf};

    use super::super::listing::{ListedEntry, Listing};
    use super::{DirState, RowKind, VisibleRows};

    fn root() -> PathBuf {
        PathBuf::from("/proj")
    }

    fn listing(entries: &[(&str, bool)], omitted: usize) -> Listing {
        Listing::new(
            entries
                .iter()
                .map(|(name, is_dir)| ListedEntry::new(*name, *is_dir))
                .collect(),
            omitted,
        )
    }

    /// `dir` を展開して `entries` を読み終えた状態にする。
    fn load(rows: &mut VisibleRows, ix: usize, entries: &[(&str, bool)], omitted: usize) {
        let dir = rows.expand(ix).expect("expandable directory");
        rows.finish_loading(&dir, Ok(listing(entries, omitted)));
    }

    /// 行の名前（お知らせ行は種類名）と深さを並べたもの。
    fn outline(rows: &VisibleRows) -> Vec<(usize, String)> {
        (0..rows.len())
            .map(|ix| {
                let row = rows.row(ix).unwrap();
                let label = match row.kind() {
                    RowKind::Directory { name, .. } | RowKind::File { name, .. } => {
                        name.to_string()
                    }
                    RowKind::Omitted { count, .. } => format!("omitted:{count}"),
                    RowKind::Unreadable { .. } => "unreadable".to_owned(),
                };
                (row.depth(), label)
            })
            .collect()
    }

    fn state(rows: &VisibleRows, ix: usize) -> DirState {
        match rows.row(ix).unwrap().kind() {
            RowKind::Directory { state, .. } => *state,
            other => panic!("not a directory: {other:?}"),
        }
    }

    /// proj
    ///   a (dir, expanded)
    ///     x.txt
    ///   b.txt
    fn sample() -> VisibleRows {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("b.txt", false)], 0);
        load(&mut rows, 1, &[("x.txt", false)], 0);
        rows
    }

    #[test]
    fn new_has_one_collapsed_root_row() {
        let rows = VisibleRows::new(PathBuf::from("/home/me/proj"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows.selected(), None);
        let row = rows.row(0).unwrap();
        assert_eq!(row.depth(), 0);
        assert_eq!(
            row.kind(),
            &RowKind::Directory {
                path: PathBuf::from("/home/me/proj"),
                name: "proj".into(),
                state: DirState::Collapsed,
            }
        );
        assert!(rows.row(1).is_none());
    }

    #[test]
    fn only_directories_and_files_are_selectable() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("f", false)], 3);
        assert!(rows.row(0).unwrap().is_selectable());
        assert!(rows.row(1).unwrap().is_selectable());
        assert!(!rows.row(2).unwrap().is_selectable());

        let mut rows = VisibleRows::new(root());
        let dir = rows.expand(0).unwrap();
        rows.finish_loading(&dir, Err(io::Error::other("boom")));
        assert!(!rows.row(1).unwrap().is_selectable());
    }

    #[test]
    fn select_ignores_unselectable_and_out_of_range_rows() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("f", false)], 1);
        rows.select(1);
        rows.select(2);
        assert_eq!(rows.selected(), Some(1));
        rows.select(99);
        assert_eq!(rows.selected(), Some(1));
    }

    #[test]
    fn expand_marks_loading_once_and_returns_the_path() {
        let mut rows = VisibleRows::new(root());
        assert_eq!(rows.expand(0), Some(root()));
        assert_eq!(state(&rows, 0), DirState::Loading);
        assert_eq!(rows.expand(0), None);
    }

    #[test]
    fn expand_ignores_files_and_out_of_range() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("f", false)], 0);
        assert_eq!(rows.expand(1), None);
        assert_eq!(rows.expand(9), None);
        assert_eq!(rows.expand(0), None);
    }

    #[test]
    fn finish_loading_inserts_sorted_children_after_the_directory() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("b.txt", false), ("a", true)], 0);
        assert_eq!(
            outline(&rows),
            [(0, "proj".into()), (1, "a".into()), (1, "b.txt".into())]
        );
        assert_eq!(state(&rows, 0), DirState::Expanded);
        assert_eq!(state(&rows, 1), DirState::Collapsed);
        assert_eq!(
            rows.row(2).unwrap().kind(),
            &RowKind::File {
                path: PathBuf::from("/proj/b.txt"),
                name: "b.txt".into()
            }
        );
    }

    #[test]
    fn finish_loading_appends_an_omitted_row() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("f", false)], 42);
        assert_eq!(
            outline(&rows),
            [
                (0, "proj".into()),
                (1, "f".into()),
                (1, "omitted:42".into())
            ]
        );
        assert_eq!(
            rows.row(2).unwrap().kind(),
            &RowKind::Omitted {
                dir: root(),
                count: 42
            }
        );
    }

    #[test]
    fn finish_loading_without_omitted_adds_no_notice() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[], 0);
        assert_eq!(rows.len(), 1);
        assert_eq!(state(&rows, 0), DirState::Expanded);
    }

    #[test]
    fn finish_loading_error_inserts_an_unreadable_row_and_expands() {
        let mut rows = VisibleRows::new(root());
        let dir = rows.expand(0).unwrap();
        rows.finish_loading(&dir, Err(io::Error::other("boom")));
        assert_eq!(rows.len(), 2);
        assert_eq!(state(&rows, 0), DirState::Expanded);
        let RowKind::Unreadable { dir, message } = rows.row(1).unwrap().kind() else {
            panic!("expected unreadable row");
        };
        assert_eq!(dir, &root());
        assert!(message.contains("boom"), "{message}");
        assert_eq!(rows.row(1).unwrap().depth(), 1);
    }

    #[test]
    fn finish_loading_is_ignored_when_not_loading() {
        let mut rows = VisibleRows::new(root());
        // 展開を求めていない。
        rows.finish_loading(&root(), Ok(listing(&[("f", false)], 0)));
        assert_eq!(rows.len(), 1);

        // 読んでいる間に折りたたまれた。
        let dir = rows.expand(0).unwrap();
        rows.collapse(0);
        rows.finish_loading(&dir, Ok(listing(&[("f", false)], 0)));
        assert_eq!(rows.len(), 1);
        assert_eq!(state(&rows, 0), DirState::Collapsed);

        // 別のパス。
        rows.expand(0);
        rows.finish_loading(Path::new("/other"), Ok(listing(&[("f", false)], 0)));
        assert_eq!(rows.len(), 1);
        assert_eq!(state(&rows, 0), DirState::Loading);
    }

    #[test]
    fn finish_loading_keeps_a_later_selection_on_the_same_row() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("b.txt", false)], 0);
        rows.select(2); // b.txt
        load(&mut rows, 1, &[("x", false), ("y", false)], 0);
        assert_eq!(rows.selected(), Some(4));
        assert_eq!(outline(&rows)[4].1, "b.txt");
    }

    #[test]
    fn finish_loading_keeps_an_earlier_selection() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true)], 0);
        rows.select(0);
        load(&mut rows, 1, &[("x", false)], 0);
        assert_eq!(rows.selected(), Some(0));
    }

    #[test]
    fn select_next_and_previous_start_at_the_ends_and_stop_there() {
        let mut rows = sample();
        rows.select_previous();
        assert_eq!(rows.selected(), Some(3));
        rows.select_previous();
        assert_eq!(rows.selected(), Some(2));

        let mut rows = sample();
        rows.select_next();
        assert_eq!(rows.selected(), Some(0));
        for _ in 0..10 {
            rows.select_next();
        }
        assert_eq!(rows.selected(), Some(3));

        for _ in 0..10 {
            rows.select_previous();
        }
        assert_eq!(rows.selected(), Some(0));
    }

    #[test]
    fn selection_skips_notice_rows() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true)], 5);
        load(&mut rows, 1, &[], 0);
        // proj, a, (omitted of proj)
        rows.select(1);
        rows.select_next();
        assert_eq!(rows.selected(), Some(1));

        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("b", false)], 1);
        // proj, a, b, omitted
        rows.select_next();
        rows.select_next();
        rows.select_next();
        assert_eq!(rows.selected(), Some(2));
        rows.select_next();
        assert_eq!(rows.selected(), Some(2));
        rows.select_previous();
        assert_eq!(rows.selected(), Some(1));
    }

    #[test]
    fn collapse_drops_all_descendants() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("b.txt", false)], 0);
        load(&mut rows, 1, &[("c", true)], 0);
        load(&mut rows, 2, &[("deep.txt", false)], 0);
        assert_eq!(rows.len(), 5);

        rows.collapse(1);

        assert_eq!(
            outline(&rows),
            [(0, "proj".into()), (1, "a".into()), (1, "b.txt".into())]
        );
        assert_eq!(state(&rows, 1), DirState::Collapsed);

        // 再び展開すると、孫は閉じた状態から始まる。
        load(&mut rows, 1, &[("c", true)], 0);
        assert_eq!(state(&rows, 2), DirState::Collapsed);
        assert_eq!(rows.len(), 4);
    }

    #[test]
    fn collapse_moves_a_selection_inside_the_removed_range_to_the_directory() {
        let mut rows = sample();
        rows.select(2); // x.txt
        rows.collapse(1);
        assert_eq!(rows.selected(), Some(1));
    }

    #[test]
    fn collapse_shifts_a_later_selection_back() {
        let mut rows = sample();
        rows.select(3); // b.txt
        rows.collapse(1);
        assert_eq!(rows.selected(), Some(2));
        assert_eq!(outline(&rows)[2].1, "b.txt");
    }

    #[test]
    fn collapse_keeps_an_earlier_selection_and_ignores_files() {
        let mut rows = sample();
        rows.select(0);
        rows.collapse(1);
        assert_eq!(rows.selected(), Some(0));

        let before = rows.len();
        rows.collapse(2); // b.txt
        rows.collapse(99);
        assert_eq!(rows.len(), before);
    }

    #[test]
    fn collapse_a_loading_directory_returns_it_to_collapsed() {
        let mut rows = VisibleRows::new(root());
        rows.expand(0);
        rows.collapse(0);
        assert_eq!(state(&rows, 0), DirState::Collapsed);
    }

    #[test]
    fn toggle_expands_then_collapses() {
        let mut rows = VisibleRows::new(root());
        assert_eq!(rows.toggle(0), Some(root()));
        assert_eq!(state(&rows, 0), DirState::Loading);
        assert_eq!(rows.toggle(0), None);
        assert_eq!(state(&rows, 0), DirState::Collapsed);

        load(&mut rows, 0, &[("f", false)], 0);
        assert_eq!(rows.toggle(0), None);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn toggle_does_nothing_for_files_and_out_of_range() {
        let mut rows = sample();
        let before = outline(&rows);
        assert_eq!(rows.toggle(2), None);
        assert_eq!(rows.toggle(99), None);
        assert_eq!(outline(&rows), before);
    }

    #[test]
    fn expand_or_descend_expands_a_collapsed_directory() {
        let mut rows = VisibleRows::new(root());
        rows.select(0);
        assert_eq!(rows.expand_or_descend(), Some(root()));
        assert_eq!(state(&rows, 0), DirState::Loading);
        // 読み込み中は何もしない。
        assert_eq!(rows.expand_or_descend(), None);
        assert_eq!(rows.selected(), Some(0));
    }

    #[test]
    fn expand_or_descend_selects_the_first_child_of_an_open_directory() {
        let mut rows = sample();
        rows.select(1);
        assert_eq!(rows.expand_or_descend(), None);
        assert_eq!(rows.selected(), Some(2));
    }

    #[test]
    fn expand_or_descend_does_nothing_for_empty_directories_files_and_no_selection() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("f", false)], 0);
        load(&mut rows, 1, &[], 0);
        assert_eq!(rows.expand_or_descend(), None); // 選択なし
        rows.select(1); // 空の a。次の行 f は兄弟。
        assert_eq!(rows.expand_or_descend(), None);
        assert_eq!(rows.selected(), Some(1));
        rows.select(2);
        assert_eq!(rows.expand_or_descend(), None);
        assert_eq!(rows.selected(), Some(2));
    }

    #[test]
    fn collapse_or_ascend_collapses_an_open_directory() {
        let mut rows = sample();
        rows.select(1);
        rows.collapse_or_ascend();
        assert_eq!(state(&rows, 1), DirState::Collapsed);
        assert_eq!(rows.selected(), Some(1));
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn collapse_or_ascend_collapses_a_loading_directory() {
        let mut rows = VisibleRows::new(root());
        rows.expand(0);
        rows.select(0);
        rows.collapse_or_ascend();
        assert_eq!(state(&rows, 0), DirState::Collapsed);
    }

    #[test]
    fn collapse_or_ascend_selects_the_parent_of_a_file_or_collapsed_directory() {
        let mut rows = sample();
        rows.select(2); // x.txt
        rows.collapse_or_ascend();
        assert_eq!(rows.selected(), Some(1));

        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true)], 0);
        rows.select(1); // 折りたたんだ a
        rows.collapse_or_ascend();
        assert_eq!(rows.selected(), Some(0));
    }

    #[test]
    fn collapse_or_ascend_does_nothing_at_a_collapsed_root_or_without_selection() {
        let mut rows = VisibleRows::new(root());
        rows.collapse_or_ascend();
        assert_eq!(rows.selected(), None);
        rows.select(0);
        rows.collapse_or_ascend();
        assert_eq!(rows.selected(), Some(0));
        assert_eq!(state(&rows, 0), DirState::Collapsed);
    }

    #[test]
    fn parent_finds_the_nearest_shallower_row() {
        let rows = sample();
        assert_eq!(rows.parent(0), None);
        assert_eq!(rows.parent(1), Some(0));
        assert_eq!(rows.parent(2), Some(1));
        assert_eq!(rows.parent(3), Some(0));
        assert_eq!(rows.parent(99), None);
    }
}

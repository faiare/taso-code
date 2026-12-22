//! ファイルツリーの、いま見えている行。
//!
//! 持つのは見えている行だけで、折りたたんだディレクトリの子は捨てる。
//! 展開すると直下を読み直すので、使うメモリは開いているディレクトリの直下の数で決まる。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;
use std::ops::Range;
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

    /// ディレクトリかファイルのパス。お知らせの行なら `None`。
    pub fn path(&self) -> Option<&Path> {
        match &self.kind {
            RowKind::Directory { path, .. } | RowKind::File { path, .. } => Some(path),
            RowKind::Omitted { .. } | RowKind::Unreadable { .. } => None,
        }
    }

    /// ディレクトリの開閉の状態。ディレクトリでなければ `None`。
    pub fn dir_state(&self) -> Option<DirState> {
        match self.kind {
            RowKind::Directory { state, .. } => Some(state),
            _ => None,
        }
    }

    /// 開いている（読み込み中も含む）ディレクトリか。
    fn is_open(&self) -> bool {
        matches!(
            self.dir_state(),
            Some(DirState::Loading | DirState::Expanded)
        )
    }
}

/// ルートのディレクトリから始まる、見えている行の並びと選択。
pub struct VisibleRows {
    rows: Vec<Row>,
    /// 選択の中心の行。矢印キーで動き、1 つを対象にする操作はこれに効く。
    selected: Option<usize>,
    /// 複数を選んでいるときの、選んでいるすべてのパス（`selected` の行も含む）。1 つなら空。
    /// 見えている行のものだけを持つ。
    marked: HashSet<PathBuf>,
    /// 範囲で選ぶときの起点。1 つを選び直すと、その行になる。
    anchor: Option<PathBuf>,
    /// 開いておきたいが、まだ行に出ていないディレクトリ。前に開いていた状態に戻している途中か、
    /// 開いたまま消えたもの。行に出たら開く（`take_reopenable`）。
    reopen: BTreeSet<PathBuf>,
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
            marked: HashSet::new(),
            anchor: None,
            reopen: BTreeSet::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn row(&self, ix: usize) -> Option<&Row> {
        self.rows.get(ix)
    }

    /// `path` のディレクトリかファイルの行。
    pub fn position(&self, path: &Path) -> Option<usize> {
        self.rows.iter().position(|row| row.path() == Some(path))
    }

    /// 開いている（読み終えた）ディレクトリ。
    pub fn expanded_dirs(&self) -> impl Iterator<Item = &Path> {
        self.rows
            .iter()
            .filter(|row| row.dir_state() == Some(DirState::Expanded))
            .filter_map(Row::path)
    }

    /// 利用者が開いている、ルートより下のディレクトリ。読み込み中のものと、`reopen` も含む。
    pub fn wanted_dirs(&self) -> BTreeSet<PathBuf> {
        self.open_rows(1..self.rows.len())
            .chain(self.reopen.iter().cloned())
            .collect()
    }

    /// `range` の行のうち、閉じていないディレクトリ。
    fn open_rows(&self, range: Range<usize>) -> impl Iterator<Item = PathBuf> {
        self.rows[range]
            .iter()
            .filter(|row| row.is_open())
            .filter_map(|row| row.path().map(Path::to_path_buf))
    }

    /// `dirs` を開いておくようにし、ほかに開いているディレクトリは閉じる。
    /// 続けて `take_reopenable` を呼び、行に出ているものから開く。
    pub fn set_wanted_dirs(&mut self, dirs: BTreeSet<PathBuf>) {
        let mut ix = 1;
        while ix < self.rows.len() {
            if self.rows[ix]
                .path()
                .is_some_and(|path| !dirs.contains(path))
            {
                self.collapse(ix);
            }
            ix += 1;
        }
        self.reopen = dirs;
        for open in self.open_rows(0..self.rows.len()).collect::<Vec<_>>() {
            self.reopen.remove(&open);
        }
    }

    /// 開いておきたいディレクトリのうち、行に出ているものを読み込み中にし、読むべきパスを返す。
    pub fn take_reopenable(&mut self) -> Vec<PathBuf> {
        if self.reopen.is_empty() {
            return Vec::new();
        }
        let mut dirs = Vec::new();
        for row in &mut self.rows {
            if let RowKind::Directory { path, state, .. } = &mut row.kind
                && *state == DirState::Collapsed
                && self.reopen.remove(path)
            {
                *state = DirState::Loading;
                dirs.push(path.clone());
            }
        }
        dirs
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    /// `ix` の行を選んでいるか。複数を選んでいれば、そのどれでも `true`。
    pub fn is_selected(&self, ix: usize) -> bool {
        self.selected == Some(ix)
            || (!self.marked.is_empty()
                && self
                    .rows
                    .get(ix)
                    .and_then(Row::path)
                    .is_some_and(|path| self.marked.contains(path)))
    }

    /// 選んでいるすべての行。上から順に並ぶ。
    pub fn selected_rows(&self) -> impl Iterator<Item = &Row> {
        // 1 つだけなら、すべての行を調べずに済ませる。
        let range = match self.selected {
            Some(ix) if self.marked.is_empty() => ix..ix + 1,
            None => 0..0,
            Some(_) => 0..self.rows.len(),
        };
        range
            .filter(|ix| self.is_selected(*ix))
            .filter_map(|ix| self.rows.get(ix))
    }

    /// 2 つ以上を選んでいるか。
    pub fn has_multiple_selected(&self) -> bool {
        self.marked.len() > 1
    }

    /// `ix` の行だけを選ぶ。選べない行や範囲外なら何もしない。
    pub fn select(&mut self, ix: usize) {
        if self.rows.get(ix).is_some_and(Row::is_selectable) {
            self.selected = Some(ix);
            self.marked.clear();
            self.anchor = None;
        }
    }

    /// 選んでいる行のうち、`ix` を中心にする。ほかの選択は残す。
    pub fn focus_selected(&mut self, ix: usize) {
        if self.is_selected(ix) {
            self.selected = Some(ix);
        }
    }

    /// 複数の選択を、中心の行だけに戻す。
    pub fn select_only_current(&mut self) {
        if let Some(ix) = self.selected {
            self.select(ix);
        }
    }

    /// 起点から `ix` までのすべての行を選ぶ。起点は動かない。
    pub fn extend_to(&mut self, ix: usize) {
        if !self.rows.get(ix).is_some_and(Row::is_selectable) {
            return;
        }
        let anchor = self
            .anchor
            .as_deref()
            .and_then(|path| self.position(path))
            .or(self.selected)
            .unwrap_or(ix);
        self.anchor = self.path_at(anchor);
        self.marked = self.rows[anchor.min(ix)..=anchor.max(ix)]
            .iter()
            .filter_map(|row| row.path().map(Path::to_path_buf))
            .collect();
        self.selected = Some(ix);
    }

    /// 選択を、次の選べる行まで広げる（起点より上なら縮める）。
    pub fn extend_next(&mut self) {
        if let Some(ix) = self.next_selectable() {
            self.extend_to(ix);
        }
    }

    /// 選択を、前の選べる行まで広げる（起点より下なら縮める）。
    pub fn extend_previous(&mut self) {
        if let Some(ix) = self.previous_selectable() {
            self.extend_to(ix);
        }
    }

    /// `ix` の行を選択に足すか、選んでいれば外す。最後の 1 つは外さない。
    pub fn toggle_selected(&mut self, ix: usize) {
        let Some(path) = self.path_at(ix) else { return };
        if self.marked.is_empty() {
            self.marked
                .extend(self.selected.and_then(|ix| self.path_at(ix)));
        }
        if !self.marked.remove(&path) {
            self.marked.insert(path.clone());
            self.selected = Some(ix);
        } else if self.marked.is_empty() {
            self.marked.insert(path.clone());
        } else if self.selected == Some(ix) {
            self.selected = self.marked_near(ix);
        }
        self.anchor = Some(path);
    }

    /// ルートを除く、見えているすべての行を選ぶ。
    pub fn select_all(&mut self) {
        let marked: HashSet<PathBuf> = self.rows[1..]
            .iter()
            .filter_map(|row| row.path().map(Path::to_path_buf))
            .collect();
        if marked.is_empty() {
            return;
        }
        self.marked = marked;
        if self.selected.is_none_or(|ix| ix == 0) {
            self.selected = self.marked_near(0);
        }
        self.anchor = None;
    }

    fn path_at(&self, ix: usize) -> Option<PathBuf> {
        self.rows.get(ix)?.path().map(Path::to_path_buf)
    }

    /// 複数選んでいる行のうち、`ix` に最も近いもの。
    fn marked_near(&self, ix: usize) -> Option<usize> {
        (0..self.rows.len())
            .filter(|candidate| {
                self.rows[*candidate]
                    .path()
                    .is_some_and(|path| self.marked.contains(path))
            })
            .min_by_key(|candidate| candidate.abs_diff(ix))
    }

    /// 見えなくなった行を、複数の選択から外す。
    fn forget_hidden(&mut self) {
        if self.marked.is_empty() {
            return;
        }
        let mut marked = std::mem::take(&mut self.marked);
        self.marked = self
            .rows
            .iter()
            .filter_map(|row| marked.take(row.path()?))
            .collect();
    }

    /// 次の選べる行を選ぶ。何も選んでいなければ先頭。末尾では止まる。
    pub fn select_next(&mut self) {
        if let Some(ix) = self.next_selectable() {
            self.select(ix);
        }
    }

    fn next_selectable(&self) -> Option<usize> {
        let start = self.selected.map_or(0, |ix| ix + 1);
        (start..self.rows.len()).find(|ix| self.rows[*ix].is_selectable())
    }

    /// 前の選べる行を選ぶ。何も選んでいなければ末尾。先頭では止まる。
    pub fn select_previous(&mut self) {
        if let Some(ix) = self.previous_selectable() {
            self.select(ix);
        }
    }

    fn previous_selectable(&self) -> Option<usize> {
        let end = self.selected.unwrap_or(self.rows.len());
        (0..end).rev().find(|ix| self.rows[*ix].is_selectable())
    }

    /// 最初の行（ルート）を選ぶ。
    pub fn select_first(&mut self) {
        self.select(0);
    }

    /// 最後の選べる行を選ぶ。
    pub fn select_last(&mut self) {
        if let Some(ix) = self.rows.iter().rposition(Row::is_selectable) {
            self.select(ix);
        }
    }

    /// 名前が `prefix` で始まる行を、`from` の行から下へ（末尾まで行ったら先頭から）探して選ぶ。
    /// 大文字・小文字は区別しない。
    pub fn select_by_prefix(&mut self, prefix: &str, from: usize) {
        let prefix = prefix.to_lowercase();
        let found = (from..self.rows.len())
            .chain(0..from.min(self.rows.len()))
            .find(|ix| match &self.rows[*ix].kind {
                RowKind::Directory { name, .. } | RowKind::File { name, .. } => {
                    name.to_lowercase().starts_with(&prefix)
                }
                RowKind::Omitted { .. } | RowKind::Unreadable { .. } => false,
            });
        if let Some(ix) = found {
            self.select(ix);
        }
    }

    /// ルートの直下より深い行をすべて閉じる。
    pub fn collapse_all(&mut self) {
        self.reopen.clear();
        let mut ix = 1;
        while ix < self.rows.len() {
            self.collapse(ix);
            ix += 1;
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
    /// 捨てた行を選んでいたら、選択は `ix` に移る。複数を選んでいて中心の行を捨てたら、
    /// `ix` だけを選ぶ（選んでいないディレクトリが、ほかの選択に混ざらないように）。
    pub fn collapse(&mut self, ix: usize) {
        let Some(Row {
            depth,
            kind: RowKind::Directory { path, state, .. },
        }) = self.rows.get_mut(ix)
        else {
            return;
        };
        *state = DirState::Collapsed;
        self.reopen.retain(|dir| !dir.starts_with(&*path));
        let depth = *depth;
        let end = self.subtree_end(ix, depth);
        self.rows.drain(ix + 1..end);
        match self.selected {
            Some(selected) if selected >= end => self.selected = Some(selected - (end - ix - 1)),
            Some(selected) if selected > ix => self.select(ix),
            _ => {}
        }
        self.forget_hidden();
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

    /// 開いているか読み込み中の `dir` の直下を、読んだ結果に合わせる。行が変わったら `true`。
    ///
    /// 読み直しなら、残っているサブディレクトリは開いたままにし、選択も同じパスに保つ。
    /// 開いたまま消えたものは覚えておき、また現れたら開く（ブランチを行き来したときなど）。
    /// 選んでいたパスが消えたら、同じ位置に来た行（なければ `dir`）を選ぶ。複数を選んでいて
    /// ほかが残っていれば、その中から選ぶ。
    /// 読んでいる間に折りたたまれていたら、結果は捨てる。
    pub fn apply_listing(&mut self, dir: &Path, result: io::Result<Listing>) -> bool {
        let Some(ix) = self.position(dir) else {
            return false;
        };
        let was_loading = match self.rows[ix].dir_state() {
            Some(DirState::Loading) => true,
            Some(DirState::Expanded) => false,
            Some(DirState::Collapsed) | None => return false,
        };
        let depth = self.rows[ix].depth;
        let start = ix + 1;
        let end = self.subtree_end(ix, depth);
        let mut open = self.open_subtrees(start, end, depth + 1);
        let rows: Vec<Row> = child_rows(dir, depth + 1, result)
            .into_iter()
            .flat_map(|row| {
                row.dir_state()
                    .and(row.path())
                    .and_then(|path| open.remove(path))
                    .unwrap_or_else(|| vec![row])
            })
            .collect();
        // 残っているのは、一覧から消えたもの。
        self.reopen.extend(
            open.into_values()
                .flatten()
                .filter(Row::is_open)
                .filter_map(|row| row.path().map(Path::to_path_buf)),
        );
        if let RowKind::Directory { state, .. } = &mut self.rows[ix].kind {
            *state = DirState::Expanded;
        }
        if self.rows[start..end] == rows[..] {
            return was_loading;
        }
        let new_end = start + rows.len();
        let selected = self.selected;
        let selected_path = selected
            .filter(|selected| (start..end).contains(selected))
            .and_then(|selected| self.rows[selected].path().map(Path::to_path_buf));
        self.rows.splice(start..end, rows);
        self.selected = match (selected, selected_path) {
            (Some(selected), Some(path)) => Some(
                (start..new_end)
                    .find(|ix| self.rows[*ix].path() == Some(&path))
                    .or_else(|| {
                        (start..new_end.min(selected + 1))
                            .rev()
                            .find(|ix| self.rows[*ix].is_selectable())
                    })
                    .unwrap_or(ix),
            ),
            (Some(selected), None) if selected >= end => Some(selected - end + new_end),
            (selected, _) => selected,
        };
        self.forget_hidden();
        // 位置で選び直した行が、選んでいなかったものなら、残っている選択に混ぜない。
        if let Some(ix) = self.selected
            && !self.marked.is_empty()
            && !self
                .path_at(ix)
                .is_some_and(|path| self.marked.contains(&path))
        {
            self.selected = self.marked_near(ix);
        }
        true
    }

    /// `start..end` にある深さ `depth` のディレクトリのうち、閉じていないものの行と子孫。
    fn open_subtrees(&self, start: usize, end: usize, depth: usize) -> HashMap<PathBuf, Vec<Row>> {
        (start..end)
            .filter(|ix| self.rows[*ix].depth == depth)
            .filter_map(|ix| {
                let row = &self.rows[ix];
                if row.dir_state()? == DirState::Collapsed {
                    return None;
                }
                let rows = self.rows[ix..self.subtree_end(ix, depth)].to_vec();
                Some((row.path()?.to_path_buf(), rows))
            })
            .collect()
    }

    /// 選んでいるディレクトリが折りたたまれていれば展開し（読むべきパスを返す）、
    /// 開いていれば最初の子を選ぶ。
    pub fn expand_or_descend(&mut self) -> Option<PathBuf> {
        let ix = self.selected?;
        self.select(ix);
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
        self.select(ix);
        match self.rows[ix].dir_state() {
            Some(DirState::Loading | DirState::Expanded) => self.collapse(ix),
            Some(DirState::Collapsed) | None => {
                if let Some(parent) = self.parent(ix) {
                    self.select(parent);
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

/// `dir` の直下を読んだ結果を、深さ `depth` の行にしたもの。
fn child_rows(dir: &Path, depth: usize, result: io::Result<Listing>) -> Vec<Row> {
    let listing = match result {
        Ok(listing) => listing,
        Err(error) => {
            return vec![Row {
                depth,
                kind: RowKind::Unreadable {
                    dir: dir.to_path_buf(),
                    message: error.to_string().into(),
                },
            }];
        }
    };
    let (entries, omitted) = listing.into_parts();
    let mut rows: Vec<Row> = entries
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
        rows.push(Row {
            depth,
            kind: RowKind::Omitted {
                dir: dir.to_path_buf(),
                count: omitted,
            },
        });
    }
    rows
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
        rows.apply_listing(&dir, Ok(listing(entries, omitted)));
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
        rows.apply_listing(&dir, Err(io::Error::other("boom")));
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
        rows.apply_listing(&dir, Err(io::Error::other("boom")));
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
        rows.apply_listing(&root(), Ok(listing(&[("f", false)], 0)));
        assert_eq!(rows.len(), 1);

        // 読んでいる間に折りたたまれた。
        let dir = rows.expand(0).unwrap();
        rows.collapse(0);
        rows.apply_listing(&dir, Ok(listing(&[("f", false)], 0)));
        assert_eq!(rows.len(), 1);
        assert_eq!(state(&rows, 0), DirState::Collapsed);

        // 別のパス。
        rows.expand(0);
        rows.apply_listing(Path::new("/other"), Ok(listing(&[("f", false)], 0)));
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

    // ---- 開いているディレクトリの読み直し ----

    /// `dir` を読み直した結果を反映し、行が変わったかを返す。
    fn reread(rows: &mut VisibleRows, dir: &str, entries: &[(&str, bool)]) -> bool {
        rows.apply_listing(Path::new(dir), Ok(listing(entries, 0)))
    }

    /// 深さと名前の組を、`outline` と比べられる形にする。
    fn labels(expected: &[(usize, &str)]) -> Vec<(usize, String)> {
        expected
            .iter()
            .map(|(depth, name)| (*depth, (*name).to_owned()))
            .collect()
    }

    #[test]
    fn the_first_listing_of_an_empty_directory_reports_a_change() {
        let mut rows = VisibleRows::new(root());
        rows.expand(0);
        assert!(reread(&mut rows, "/proj", &[]));
    }

    #[test]
    fn rereading_adds_new_entries_in_order() {
        let mut rows = sample();

        let changed = reread(
            &mut rows,
            "/proj",
            &[("a", true), ("b.txt", false), ("aa.txt", false)],
        );

        assert!(changed);
        assert_eq!(
            outline(&rows),
            labels(&[
                (0, "proj"),
                (1, "a"),
                (2, "x.txt"),
                (1, "aa.txt"),
                (1, "b.txt")
            ])
        );
    }

    #[test]
    fn rereading_removes_deleted_entries() {
        let mut rows = sample();

        assert!(reread(&mut rows, "/proj", &[("a", true)]));

        assert_eq!(
            outline(&rows),
            labels(&[(0, "proj"), (1, "a"), (2, "x.txt")])
        );
    }

    #[test]
    fn rereading_an_unchanged_directory_reports_no_change() {
        let mut rows = sample();
        rows.select(2);
        let before = outline(&rows);

        let changed = reread(&mut rows, "/proj", &[("a", true), ("b.txt", false)]);

        assert!(!changed);
        assert_eq!(outline(&rows), before);
        assert_eq!(rows.selected(), Some(2));
    }

    #[test]
    fn rereading_keeps_open_and_loading_subdirectories_and_their_descendants() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("z", true)], 0);
        load(&mut rows, 1, &[("c", true)], 0);
        load(&mut rows, 2, &[("deep.txt", false)], 0);
        rows.expand(4); // z は読み込み中。

        assert!(reread(
            &mut rows,
            "/proj",
            &[("a", true), ("z", true), ("new", false)]
        ));

        assert_eq!(
            outline(&rows),
            labels(&[
                (0, "proj"),
                (1, "a"),
                (2, "c"),
                (3, "deep.txt"),
                (1, "z"),
                (1, "new")
            ])
        );
        assert_eq!(state(&rows, 1), DirState::Expanded);
        assert_eq!(state(&rows, 2), DirState::Expanded);
        assert_eq!(state(&rows, 4), DirState::Loading);
    }

    #[test]
    fn rereading_drops_the_descendants_of_a_directory_that_became_a_file() {
        let mut rows = sample();

        assert!(reread(
            &mut rows,
            "/proj",
            &[("a", false), ("b.txt", false)]
        ));

        assert_eq!(
            outline(&rows),
            labels(&[(0, "proj"), (1, "a"), (1, "b.txt")])
        );
        assert_eq!(rows.row(1).unwrap().dir_state(), None);
    }

    #[test]
    fn rereading_keeps_the_selection_on_the_same_path() {
        let mut rows = sample();
        rows.select(2); // a/x.txt

        reread(&mut rows, "/proj", &[("0", true), ("a", true)]);

        assert_eq!(rows.selected(), rows.position(Path::new("/proj/a/x.txt")));
        assert_eq!(rows.selected(), Some(3));
    }

    #[test]
    fn rereading_selects_the_row_that_took_the_place_of_a_removed_selection() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", false), ("b", false), ("c", false)], 0);
        rows.select(2); // b

        reread(&mut rows, "/proj", &[("a", false), ("c", false)]);

        assert_eq!(rows.selected(), rows.position(Path::new("/proj/c")));
    }

    #[test]
    fn rereading_selects_the_directory_when_no_row_can_take_the_removed_selection() {
        let mut rows = sample();
        rows.select(2); // a/x.txt

        reread(&mut rows, "/proj/a", &[]);

        assert_eq!(rows.selected(), Some(1));
    }

    #[test]
    fn rereading_shifts_a_selection_that_follows_the_directory() {
        let mut rows = sample();
        rows.select(3); // b.txt

        reread(&mut rows, "/proj/a", &[("x.txt", false), ("y.txt", false)]);
        assert_eq!(rows.selected(), Some(4));

        reread(&mut rows, "/proj/a", &[]);
        assert_eq!(rows.selected(), Some(2));
        assert_eq!(outline(&rows)[2].1, "b.txt");
    }

    #[test]
    fn rereading_a_collapsed_directory_is_ignored() {
        let mut rows = sample();
        rows.collapse(1);
        let before = outline(&rows);

        let changed = reread(&mut rows, "/proj/a", &[("y.txt", false)]);

        assert!(!changed);
        assert_eq!(outline(&rows), before);
        assert_eq!(state(&rows, 1), DirState::Collapsed);
    }

    #[test]
    fn a_directory_that_became_unreadable_shows_a_notice_instead_of_its_children() {
        let mut rows = sample();
        rows.select(2); // a/x.txt

        let changed = rows.apply_listing(Path::new("/proj/a"), Err(io::Error::other("boom")));

        assert!(changed);
        assert_eq!(
            outline(&rows),
            labels(&[(0, "proj"), (1, "a"), (2, "unreadable"), (1, "b.txt")])
        );
        assert_eq!(rows.selected(), Some(1));
    }

    #[test]
    fn position_finds_only_visible_paths() {
        let mut rows = sample();
        assert_eq!(rows.position(Path::new("/proj/a/x.txt")), Some(2));
        rows.collapse(1);
        assert_eq!(rows.position(Path::new("/proj/a/x.txt")), None);
    }

    #[test]
    fn expanded_dirs_lists_only_directories_that_finished_loading() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("b", true), ("c", true)], 0);
        load(&mut rows, 1, &[], 0);
        rows.expand(2); // b は読み込み中。

        assert_eq!(
            rows.expanded_dirs().collect::<Vec<_>>(),
            [Path::new("/proj"), Path::new("/proj/a")]
        );
    }

    #[test]
    fn select_first_and_last_skip_notice_rows() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", false), ("b", false)], 3);

        rows.select_last();
        assert_eq!(rows.selected(), Some(2));
        rows.select_first();
        assert_eq!(rows.selected(), Some(0));
    }

    #[test]
    fn select_by_prefix_searches_downwards_wraps_and_ignores_case() {
        let mut rows = VisibleRows::new(root());
        // proj, Alpha, alps, beta, お知らせ（一覧は名前順に並ぶ）
        let entries = [("Alpha", false), ("alps", false), ("beta", false)];
        load(&mut rows, 0, &entries, 1);

        rows.select_by_prefix("AL", 0);
        assert_eq!(rows.selected(), Some(1));
        rows.select_by_prefix("al", 2);
        assert_eq!(rows.selected(), Some(2));
        rows.select_by_prefix("al", 3);
        assert_eq!(rows.selected(), Some(1));
        rows.select_by_prefix("be", 0);
        assert_eq!(rows.selected(), Some(3));
        // 範囲を超えた開始位置でも、先頭から探す。
        rows.select_by_prefix("p", 99);
        assert_eq!(rows.selected(), Some(0));
        // 見つからなければ、選択はそのまま。お知らせの行は名前で選べない。
        for prefix in ["zzz", "ほか"] {
            rows.select_by_prefix(prefix, 0);
            assert_eq!(rows.selected(), Some(0), "{prefix}");
        }
    }

    #[test]
    fn collapse_all_leaves_the_root_open_and_moves_the_selection_up() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("b", true), ("c", false)], 0);
        load(&mut rows, 2, &[("y", false)], 0);
        load(&mut rows, 1, &[("x", true)], 0);
        load(&mut rows, 2, &[("deep", false)], 0);
        // a/x/deep を選んでおく。
        rows.select(3);

        rows.collapse_all();

        assert_eq!(
            outline(&rows),
            [
                (0, "proj".into()),
                (1, "a".into()),
                (1, "b".into()),
                (1, "c".into())
            ]
        );
        assert_eq!(state(&rows, 0), DirState::Expanded);
        assert_eq!(state(&rows, 1), DirState::Collapsed);
        assert_eq!(state(&rows, 2), DirState::Collapsed);
        assert_eq!(rows.selected(), Some(1));
    }

    // ---- 複数の選択 ----

    /// proj
    ///   a.txt, b.txt, c.txt, d.txt
    ///   （ほか 2 件のお知らせ）
    fn flat() -> VisibleRows {
        let mut rows = VisibleRows::new(root());
        load(
            &mut rows,
            0,
            &[
                ("a.txt", false),
                ("b.txt", false),
                ("c.txt", false),
                ("d.txt", false),
            ],
            2,
        );
        rows
    }

    /// 選んでいる行の名前を、上から並べたもの。
    fn chosen(rows: &VisibleRows) -> Vec<String> {
        rows.selected_rows()
            .map(|row| {
                let name = row.path().unwrap().file_name().unwrap();
                name.to_string_lossy().into_owned()
            })
            .collect()
    }

    /// 中心の行の名前。
    fn center(rows: &VisibleRows) -> String {
        outline(rows)[rows.selected().unwrap()].1.clone()
    }

    #[test]
    fn extending_keeps_the_anchor_and_shrinks_when_the_direction_turns() {
        let mut rows = flat();
        rows.select(2); // b
        rows.extend_next();
        rows.extend_next();
        assert_eq!(chosen(&rows), ["b.txt", "c.txt", "d.txt"]);
        assert_eq!(center(&rows), "d.txt");
        assert!(rows.has_multiple_selected());

        rows.extend_previous();
        assert_eq!(chosen(&rows), ["b.txt", "c.txt"]);
        rows.extend_previous();
        rows.extend_previous();
        assert_eq!(chosen(&rows), ["a.txt", "b.txt"]);
        assert_eq!(center(&rows), "a.txt");

        rows.extend_to(4);
        assert_eq!(chosen(&rows), ["b.txt", "c.txt", "d.txt"]);
    }

    #[test]
    fn a_range_never_contains_a_notice_row() {
        let mut rows = flat();
        rows.select(3); // c
        rows.extend_to(5); // お知らせの行
        assert_eq!(chosen(&rows), ["c.txt"]);
        rows.extend_next();
        rows.extend_next();
        assert_eq!(chosen(&rows), ["c.txt", "d.txt"]);
        assert_eq!(center(&rows), "d.txt");
        assert!(!rows.is_selected(5));
    }

    #[test]
    fn toggling_adds_a_row_and_removes_a_selected_one() {
        let mut rows = flat();
        rows.select(1);
        rows.toggle_selected(3);
        assert_eq!(chosen(&rows), ["a.txt", "c.txt"]);
        assert_eq!(center(&rows), "c.txt");

        // 中心でない行を外しても、中心は動かない。
        rows.toggle_selected(1);
        assert_eq!(chosen(&rows), ["c.txt"]);
        assert_eq!(center(&rows), "c.txt");

        rows.toggle_selected(5); // お知らせの行
        assert_eq!(chosen(&rows), ["c.txt"]);
    }

    #[test]
    fn toggling_off_the_center_moves_it_to_the_nearest_selected_row() {
        let mut rows = flat();
        rows.select(1); // a
        rows.toggle_selected(4); // d
        rows.toggle_selected(3); // c

        rows.toggle_selected(3);

        assert_eq!(chosen(&rows), ["a.txt", "d.txt"]);
        assert_eq!(center(&rows), "d.txt");
    }

    #[test]
    fn the_last_selected_row_cannot_be_toggled_off() {
        let mut rows = flat();
        rows.select(2);
        rows.toggle_selected(2);
        assert_eq!(chosen(&rows), ["b.txt"]);
        assert_eq!(rows.selected(), Some(2));
    }

    #[test]
    fn select_all_takes_every_entry_except_the_root() {
        for start in [None, Some(0), Some(3)] {
            let mut rows = flat();
            if let Some(ix) = start {
                rows.select(ix);
            }

            rows.select_all();

            assert_eq!(chosen(&rows), ["a.txt", "b.txt", "c.txt", "d.txt"]);
            assert!(!rows.is_selected(0), "{start:?}");
            // 中心は、ルートでなければ動かない。
            let expected = if start == Some(3) { 3 } else { 1 };
            assert_eq!(rows.selected(), Some(expected), "{start:?}");
        }

        // ルートしかなければ、何も変わらない。
        let mut rows = VisibleRows::new(root());
        rows.select_all();
        assert_eq!(rows.selected(), None);
    }

    #[test]
    fn moving_or_selecting_returns_to_a_single_row() {
        type Move = fn(&mut VisibleRows);
        let moves: [(&str, Move, &str); 4] = [
            ("select", |rows| rows.select(1), "a.txt"),
            ("next", VisibleRows::select_next, "d.txt"),
            ("previous", VisibleRows::select_previous, "b.txt"),
            ("only current", VisibleRows::select_only_current, "c.txt"),
        ];
        for (what, act, expected) in moves {
            let mut rows = flat();
            rows.select(1);
            rows.extend_to(3); // a..c、中心は c

            act(&mut rows);

            assert_eq!(chosen(&rows), [expected], "{what}");
            assert!(!rows.has_multiple_selected(), "{what}");
            // 次の範囲は、選び直した行から始まる。
            let ix = rows.selected().unwrap();
            rows.extend_to(ix);
            assert_eq!(chosen(&rows), [expected], "{what}");
        }
    }

    #[test]
    fn focus_selected_moves_the_center_only_within_the_selection() {
        let mut rows = flat();
        rows.select(1);
        rows.extend_to(3);

        rows.focus_selected(2);
        assert_eq!(rows.selected(), Some(2));
        rows.focus_selected(4);
        assert_eq!(rows.selected(), Some(2));
        assert_eq!(chosen(&rows), ["a.txt", "b.txt", "c.txt"]);
    }

    #[test]
    fn rereading_keeps_the_selection_and_drops_only_removed_paths() {
        let mut rows = flat();
        rows.select(1);
        rows.toggle_selected(2);
        rows.toggle_selected(4); // a, b, d、中心は d

        reread(
            &mut rows,
            "/proj",
            &[
                ("0.txt", false),
                ("a.txt", false),
                ("c.txt", false),
                ("d.txt", false),
            ],
        );

        assert_eq!(chosen(&rows), ["a.txt", "d.txt"]);
        assert_eq!(center(&rows), "d.txt");
    }

    #[test]
    fn losing_the_center_on_reread_does_not_select_another_row() {
        let mut rows = flat();
        rows.select(1);
        rows.toggle_selected(3); // a, c、中心は c

        // c の位置には、選んでいなかった d が来る。
        reread(
            &mut rows,
            "/proj",
            &[("a.txt", false), ("b.txt", false), ("d.txt", false)],
        );

        assert_eq!(chosen(&rows), ["a.txt"]);
        assert_eq!(center(&rows), "a.txt");
    }

    #[test]
    fn collapsing_drops_the_selection_inside_the_directory() {
        // proj, a, x.txt, b.txt
        let mut rows = sample();
        rows.select(2); // x
        rows.toggle_selected(3); // x, b、中心は b

        rows.collapse(1);

        assert_eq!(chosen(&rows), ["b.txt"]);
        assert_eq!(center(&rows), "b.txt");
    }

    #[test]
    fn collapsing_over_the_center_selects_only_the_directory() {
        let mut rows = sample();
        rows.select(3); // b
        rows.toggle_selected(2); // x, b、中心は x

        rows.collapse(1);

        assert_eq!(chosen(&rows), ["a"]);
        assert_eq!(rows.selected(), Some(1));
    }

    // ---- 開いておくディレクトリ ----

    fn dirs(paths: &[&str]) -> std::collections::BTreeSet<PathBuf> {
        paths.iter().map(PathBuf::from).collect()
    }

    /// proj
    ///   src
    ///     sub
    ///       x.txt
    ///   b.txt
    fn nested() -> VisibleRows {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("src", true), ("b.txt", false)], 0);
        load(&mut rows, 1, &[("sub", true)], 0);
        load(&mut rows, 2, &[("x.txt", false)], 0);
        rows
    }

    #[test]
    fn wanted_dirs_are_the_open_and_loading_directories_below_the_root() {
        let mut rows = VisibleRows::new(root());
        load(&mut rows, 0, &[("a", true), ("b", true), ("c", true)], 0);
        load(&mut rows, 1, &[], 0);
        rows.expand(2).unwrap();

        assert_eq!(rows.wanted_dirs(), dirs(&["/proj/a", "/proj/b"]));
    }

    #[test]
    fn wanted_directories_are_opened_level_by_level_as_listings_arrive() {
        let mut rows = VisibleRows::new(root());
        rows.expand(0).unwrap();
        rows.set_wanted_dirs(dirs(&["/proj/src", "/proj/src/sub"]));
        assert_eq!(rows.take_reopenable(), Vec::<PathBuf>::new());
        // 読む前のものも、覚えておく対象に含む。
        assert_eq!(rows.wanted_dirs(), dirs(&["/proj/src", "/proj/src/sub"]));

        reread(&mut rows, "/proj", &[("src", true)]);
        assert_eq!(rows.take_reopenable(), [PathBuf::from("/proj/src")]);
        assert_eq!(state(&rows, 1), DirState::Loading);

        reread(&mut rows, "/proj/src", &[("sub", true)]);
        assert_eq!(rows.take_reopenable(), [PathBuf::from("/proj/src/sub")]);
        assert_eq!(rows.take_reopenable(), Vec::<PathBuf>::new());
    }

    #[test]
    fn setting_wanted_dirs_closes_the_other_open_directories() {
        let mut rows = nested();

        rows.set_wanted_dirs(dirs(&[]));

        assert_eq!(
            outline(&rows),
            labels(&[(0, "proj"), (1, "src"), (1, "b.txt")])
        );
        assert_eq!(rows.wanted_dirs(), dirs(&[]));
    }

    #[test]
    fn a_directory_removed_while_open_reopens_with_its_descendants_when_it_returns() {
        let mut rows = nested();

        reread(&mut rows, "/proj", &[("b.txt", false)]);
        assert_eq!(rows.wanted_dirs(), dirs(&["/proj/src", "/proj/src/sub"]));

        reread(&mut rows, "/proj", &[("src", true), ("b.txt", false)]);
        assert_eq!(rows.take_reopenable(), [PathBuf::from("/proj/src")]);
        reread(&mut rows, "/proj/src", &[("sub", true)]);
        assert_eq!(rows.take_reopenable(), [PathBuf::from("/proj/src/sub")]);
    }

    #[test]
    fn descendants_stay_wanted_when_the_failed_listing_of_a_removed_directory_arrives_first() {
        let mut rows = nested();

        rows.apply_listing(Path::new("/proj/src"), Err(io::Error::other("gone")));
        reread(&mut rows, "/proj", &[("b.txt", false)]);

        assert_eq!(rows.wanted_dirs(), dirs(&["/proj/src", "/proj/src/sub"]));
    }

    #[test]
    fn a_directory_the_user_collapsed_does_not_reopen_when_it_returns() {
        let mut rows = nested();
        rows.collapse(1);

        reread(&mut rows, "/proj", &[("b.txt", false)]);
        reread(&mut rows, "/proj", &[("src", true), ("b.txt", false)]);

        assert_eq!(rows.take_reopenable(), Vec::<PathBuf>::new());
        assert_eq!(rows.wanted_dirs(), dirs(&[]));
    }

    #[test]
    fn collapsing_a_parent_forgets_the_missing_directories_inside_it() {
        let mut rows = nested();
        reread(&mut rows, "/proj/src", &[]);
        assert_eq!(rows.wanted_dirs(), dirs(&["/proj/src", "/proj/src/sub"]));

        rows.collapse(1);

        assert_eq!(rows.wanted_dirs(), dirs(&[]));
    }

    #[test]
    fn collapse_all_forgets_the_missing_directories() {
        let mut rows = nested();
        reread(&mut rows, "/proj", &[("b.txt", false)]);

        rows.collapse_all();
        reread(&mut rows, "/proj", &[("src", true), ("b.txt", false)]);

        assert_eq!(rows.take_reopenable(), Vec::<PathBuf>::new());
        assert_eq!(rows.wanted_dirs(), dirs(&[]));
    }
}

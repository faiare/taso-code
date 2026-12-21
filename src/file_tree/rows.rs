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

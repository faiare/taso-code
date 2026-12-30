//! 利用者がブックマークした行と、その保存。
//!
//! プロジェクトごとに 1 つのエンティティが持ち、エディタの印と一覧が、変化を受け取って合わせる。
//! vim のマークとは別のもの。行は 1 から数える。
//!
//! 行と一緒に、その行の文も覚える。開いているファイルでは編集に付いていき、開いていない間に外で
//! 変わったファイルでは、次に開いたときに、同じ文のいちばん近い行を探す。見つからなければ、前の行に
//! 残す（ブランチを替えて戻ったときに、元の行を指せるように）。

pub mod panel;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputEditsEvent, Rope};
use gpui_kit::{App, Context};
use serde::{Deserialize, Serialize};

use crate::file_ops::rebase;
use crate::line_anchor;
use crate::line_edit::LineEdit;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとのブックマーク。
pub type BookmarkStore = ProjectStateStore<SavedBookmarks>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Bookmark {
    pub line: u32,
    /// 行の文（[`line_anchor::text_of`]）。
    pub text: String,
}

impl Bookmark {
    /// 0 から数えた行。
    fn row(&self) -> usize {
        usize::try_from(self.line).map_or(0, |line| line.saturating_sub(1))
    }

    fn at(row: usize, text: String) -> Self {
        let line = u32::try_from(row).unwrap_or(u32::MAX).saturating_add(1);
        Self { line, text }
    }

    /// `text` の中の、いまの行（0 から数える）。同じ文の行がなければ、覚えている行。
    pub fn row_in(&self, text: &Rope) -> usize {
        line_anchor::find(text, self.row(), &self.text).unwrap_or(self.row())
    }

    /// `edit` をして `text` になった後のブックマーク。行を消したら `None`。`by_disk`（外での変更の
    /// 読み直し）なら、元の行に戻ることがあるので、消えた行のものも、元の文のまま残す。
    fn after(self, edit: &LineEdit, text: &Rope, by_disk: bool) -> Option<Self> {
        let changed = edit.changed_rows();
        // 行の入れ替えや、まとめての書き換えでは、書き換わった中の、同じ文の行に付いていく。
        let find = |near| {
            let (start, end) = (*changed.start(), changed.end().saturating_add(1));
            line_anchor::find_between(text, start, end, near, &self.text)
        };
        let Some(line) = edit.moved(self.line) else {
            let row = find(self.row()).or(by_disk.then_some(*changed.start()))?;
            return Some(Self::at(row, self.text));
        };
        let row = usize::try_from(line).map_or(0, |line| line.saturating_sub(1));
        let now = line_anchor::text_at(text, row);
        if now == self.text {
            return Some(Self { line, ..self });
        }
        // 書き換わっていない行と文が違うのは、元の行を見失って残したもの。戻ってきたら、そこに移す。
        let lost = !changed.contains(&row);
        if (lost || edit.changes_lines())
            && let Some(row) = find(row)
        {
            return Some(Self::at(row, self.text));
        }
        let text = if lost || by_disk { self.text } else { now };
        Some(Self { line, text })
    }
}

/// ファイルごとの、行の順に並べたブックマーク。空の並びは持たない。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBookmarks(BTreeMap<PathBuf, Vec<Bookmark>>);

impl SavedBookmarks {
    /// 変わったかを返す。
    fn set(&mut self, path: &Path, mut bookmarks: Vec<Bookmark>) -> bool {
        // 行がつながって重なったら、1 つにする。見失って同じ行に残したものは、文が違うので残る。
        bookmarks.sort();
        bookmarks.dedup();
        if self.0.get(path).map_or(&[][..], Vec::as_slice) == bookmarks {
            return false;
        }
        if bookmarks.is_empty() {
            self.0.remove(path);
        } else {
            self.0.insert(path.to_path_buf(), bookmarks);
        }
        true
    }
}

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for SavedBookmarks {
    const FILE_NAME: &'static str = "bookmarks";
    const WHAT: &'static str = "ブックマーク";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        // UTF-8 でないパスは JSON に書けないので、そのファイルのものだけを保存しない。
        let writable: BTreeMap<&Path, &Vec<Bookmark>> = self
            .0
            .iter()
            .filter(|(path, _)| path.to_str().is_some())
            .map(|(path, items)| (path.as_path(), items))
            .collect();
        serde_json::to_string(&writable).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

/// 1 つのプロジェクトのブックマーク。
pub struct Bookmarks {
    root: PathBuf,
    files: SavedBookmarks,
    /// ディスクの中身に合わせて書き換えているファイル。
    reloading: Vec<PathBuf>,
}

impl Bookmarks {
    /// `root` のプロジェクトで覚えているものを読む。
    pub fn new(root: PathBuf, cx: &App) -> Self {
        let files = BookmarkStore::get(&root, cx).cloned().unwrap_or_default();
        Self {
            root,
            files,
            reloading: Vec::new(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn of(&self, path: &Path) -> &[Bookmark] {
        self.files.0.get(path).map_or(&[], Vec::as_slice)
    }

    /// ブックマークのあるファイルと、その並び。
    pub fn files(&self) -> impl Iterator<Item = (&Path, &[Bookmark])> {
        let files = self.files.0.iter();
        files.map(|(path, items)| (path.as_path(), items.as_slice()))
    }

    /// `path` の `line` 行（文は `text`）に、なければ付け、あれば外す。
    pub fn toggle(&mut self, path: &Path, line: u32, text: String, cx: &mut Context<Self>) {
        let mut items = self.of(path).to_vec();
        let count = items.len();
        items.retain(|item| item.line != line);
        if items.len() == count {
            items.push(Bookmark { line, text });
        }
        self.set(path, items, cx);
    }

    pub fn remove(&mut self, path: &Path, bookmark: &Bookmark, cx: &mut Context<Self>) {
        let mut items = self.of(path).to_vec();
        items.retain(|item| item != bookmark);
        self.set(path, items, cx);
    }

    /// `path` を開いて、本文が `text` だと分かった。閉じている間に行がずれていたら、合わせる。
    pub fn opened(&mut self, path: &Path, text: &Rope, cx: &mut Context<Self>) {
        let items = self.of(path).iter();
        let items = items
            .map(|item| Bookmark::at(item.row_in(text), item.text.clone()))
            .collect();
        self.set(path, items, cx);
    }

    /// `path` の本文を編集した。
    pub fn edited(&mut self, path: &Path, event: &InputEditsEvent, cx: &mut Context<Self>) {
        let items = self.of(path);
        if items.is_empty() {
            return;
        }
        let by_disk = self.reloading.iter().any(|reloading| reloading == path);
        let items = items
            .iter()
            .filter_map(|item| {
                LineEdit::each(event).try_fold(item.clone(), |item, (edit, text)| {
                    item.after(&edit, text, by_disk)
                })
            })
            .collect();
        self.set(path, items, cx);
    }

    /// `path` の本文を、ディスクの中身に合わせ始めるか、合わせ終えた。
    pub fn set_reloading(&mut self, path: &Path, reloading: bool) {
        self.reloading.retain(|other| other != path);
        if reloading {
            self.reloading.push(path.to_path_buf());
        }
    }

    /// アプリの中で、`from` を `to` に移した。
    pub fn renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let old = std::mem::take(&mut self.files.0);
        let (moved, mut files): (BTreeMap<_, _>, BTreeMap<_, _>) = old
            .into_iter()
            .partition(|(path, _)| rebase(path, from, to).is_some());
        let changed = !moved.is_empty();
        // 移した先に前からあったものは、上書きされたファイルのもの。
        files.extend(
            moved
                .into_iter()
                .filter_map(|(path, items)| Some((rebase(&path, from, to)?, items))),
        );
        self.files.0 = files;
        if changed {
            self.changed(cx);
        }
    }

    /// アプリの中で、`gone` に当たるファイルを消した。
    pub fn forget(&mut self, gone: impl Fn(&Path) -> bool, cx: &mut Context<Self>) {
        let count = self.files.0.len();
        self.files.0.retain(|path, _| !gone(path));
        if self.files.0.len() != count {
            self.changed(cx);
        }
    }

    fn set(&mut self, path: &Path, items: Vec<Bookmark>, cx: &mut Context<Self>) {
        if self.files.set(path, items) {
            self.changed(cx);
        }
    }

    fn changed(&self, cx: &mut Context<Self>) {
        BookmarkStore::record(self.root.clone(), self.files.clone(), cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests;

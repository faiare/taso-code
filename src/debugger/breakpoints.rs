//! 利用者の置いたブレークポイントと、その保存。
//!
//! プロジェクトごとに 1 つのエンティティが持ち、エディタの印・一覧・動いているデバッグが、
//! 変化を受け取って合わせる。行は 1 から数える。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Context, EventEmitter};
use serde::{Deserialize, Serialize};

use super::protocol::SourceBreakpoint;
use super::session::FileBreakpoints;
use crate::file_ops::rebase;
use crate::project_states::{ProjectState, ProjectStateStore};

/// アプリ全体で 1 つの、プロジェクトごとのブレークポイント。
pub type BreakpointStore = ProjectStateStore<SavedBreakpoints>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Breakpoint {
    #[serde(flatten)]
    pub at: SourceBreakpoint,
    pub enabled: bool,
}

impl Breakpoint {
    fn new(line: u32) -> Self {
        Self {
            at: SourceBreakpoint {
                line,
                ..Default::default()
            },
            enabled: true,
        }
    }

    /// 条件などを付けていない。
    pub fn is_plain(&self) -> bool {
        let at = &self.at;
        at.condition.is_none() && at.hit_condition.is_none() && at.log_message.is_none()
    }
}

/// ファイルごとの、行の順に並べたブレークポイント。空の並びは持たない。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBreakpoints(BTreeMap<PathBuf, Vec<Breakpoint>>);

impl SavedBreakpoints {
    fn set(&mut self, path: &Path, mut breakpoints: Vec<Breakpoint>) -> bool {
        // 行が消えて同じ行に重なったら、1 つにする。
        breakpoints.sort_by_key(|breakpoint| breakpoint.at.line);
        breakpoints.dedup_by_key(|breakpoint| breakpoint.at.line);
        if self.0.get(path).map_or(&[][..], Vec::as_slice) == breakpoints {
            return false;
        }
        if breakpoints.is_empty() {
            self.0.remove(path);
        } else {
            self.0.insert(path.to_path_buf(), breakpoints);
        }
        true
    }

    /// `from` が `to` に移った。変わったファイルを返す。
    fn renamed(&mut self, from: &Path, to: &Path) -> Vec<PathBuf> {
        let moved: Vec<(PathBuf, PathBuf)> = self
            .0
            .keys()
            .filter_map(|path| Some((path.clone(), rebase(path, from, to)?)))
            .collect();
        let mut taken = Vec::new();
        for (old, new) in &moved {
            taken.extend(self.0.remove(old).map(|items| (new.clone(), items)));
        }
        // 移した先に前からあったものは、上書きされたファイルのもの。
        self.0.extend(taken);
        moved
            .into_iter()
            .flat_map(|(old, new)| [old, new])
            .collect()
    }

    /// `gone` と、その中のファイルのものを忘れる。変わったファイルを返す。
    fn forget(&mut self, gone: &Path) -> Vec<PathBuf> {
        let forgotten: Vec<PathBuf> = self
            .0
            .keys()
            .filter(|path| path.starts_with(gone))
            .cloned()
            .collect();
        for path in &forgotten {
            self.0.remove(path);
        }
        forgotten
    }
}

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for SavedBreakpoints {
    const FILE_NAME: &'static str = "breakpoints";
    const WHAT: &'static str = "ブレークポイント";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        // UTF-8 でないパスは JSON に書けないので、そのファイルのものだけを保存しない。
        let writable: BTreeMap<&Path, &Vec<Breakpoint>> = self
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

/// 1 か所の編集。行は 0 から、桁はバイトで数える。
#[derive(Clone, Copy, Debug)]
pub struct LineEdit {
    pub start: (u32, usize),
    pub old_end: (u32, usize),
    pub new_end: (u32, usize),
}

impl LineEdit {
    /// 行の数か、行の頭からの編集で、行がずれうるか。1 行の中で打つだけなら `false`。
    pub fn changes_lines(&self) -> bool {
        self.start.0 != self.old_end.0 || self.start.0 != self.new_end.0
    }

    /// `line`（1 から数える）の、編集した後の行。消えたら `None`。
    fn moved(&self, line: u32) -> Option<u32> {
        let row = line - 1;
        let (start, old_end, new_end) = (self.start, self.old_end, self.new_end);
        // 行の頭より前か、その行の途中から後ろだけの編集なら、行の中身は残る。
        let keeps_head = row < start.0 || row == start.0 && start.1 > 0;
        // 編集の終わりが行の頭か途中なら、残りは編集の終わった行に続く。
        let keeps_tail = row >= old_end.0;
        let moved = if keeps_head {
            row
        } else if keeps_tail {
            row - old_end.0 + new_end.0
        } else if new_end == start {
            // 行ごと消した。
            return None;
        } else {
            // 書き換えた。同じ順の行に残す。
            row.min(new_end.0)
        };
        Some(moved + 1)
    }
}

/// ファイルのブレークポイントが変わった。
#[derive(Debug, PartialEq, Eq)]
pub struct BreakpointsChanged {
    pub path: PathBuf,
    /// 本文の編集で、行がずれただけ。
    pub by_edit: bool,
}

/// 1 つのプロジェクトのブレークポイント。
pub struct Breakpoints {
    root: PathBuf,
    files: SavedBreakpoints,
}

impl EventEmitter<BreakpointsChanged> for Breakpoints {}

impl Breakpoints {
    /// `root` のプロジェクトで覚えているものを読む。
    pub fn new(root: PathBuf, cx: &App) -> Self {
        let files = BreakpointStore::get(&root, cx).cloned().unwrap_or_default();
        Self { root, files }
    }

    pub fn of(&self, path: &Path) -> &[Breakpoint] {
        self.files.0.get(path).map_or(&[], Vec::as_slice)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Path, &Breakpoint)> {
        self.files
            .0
            .iter()
            .flat_map(|(path, items)| items.iter().map(move |item| (path.as_path(), item)))
    }

    /// アダプタに渡す、`path` の有効なもの。
    pub fn enabled(&self, path: &Path) -> Vec<SourceBreakpoint> {
        let items = self.of(path).iter().filter(|item| item.enabled);
        items.map(|item| item.at.clone()).collect()
    }

    /// アダプタに渡す、すべてのファイルの有効なもの。
    pub fn all_enabled(&self) -> FileBreakpoints {
        let files = self.files.0.keys();
        files
            .map(|path| (path.clone(), self.enabled(path)))
            .filter(|(_, items)| !items.is_empty())
            .collect()
    }

    /// `path` の `line` 行に、なければ置き、あれば取り除く。
    pub fn toggle(&mut self, path: &Path, line: u32, cx: &mut Context<Self>) {
        let mut items = self.of(path).to_vec();
        let count = items.len();
        items.retain(|item| item.at.line != line);
        if items.len() == count {
            items.push(Breakpoint::new(line));
        }
        self.set(path, items, cx);
    }

    /// `path` のものを置き換える。
    pub fn set(&mut self, path: &Path, items: Vec<Breakpoint>, cx: &mut Context<Self>) {
        if self.files.set(path, items) {
            self.changed(vec![path.to_path_buf()], false, cx);
        }
    }

    /// `at` と同じ行のものを、`at` に置き換える。
    pub fn replace(&mut self, path: &Path, at: Breakpoint, cx: &mut Context<Self>) {
        let mut items = self.of(path).to_vec();
        items.retain(|item| item.at.line != at.at.line);
        items.push(at);
        self.set(path, items, cx);
    }

    pub fn remove(&mut self, path: &Path, line: u32, cx: &mut Context<Self>) {
        let mut items = self.of(path).to_vec();
        items.retain(|item| item.at.line != line);
        self.set(path, items, cx);
    }

    /// `path` の本文を編集した。行がずれたものを、付いていかせる。
    pub fn edited(&mut self, path: &Path, edits: &[LineEdit], cx: &mut Context<Self>) {
        let items = self.of(path);
        if items.is_empty() {
            return;
        }
        let items = items
            .iter()
            .filter_map(|item| {
                let mut item = item.clone();
                for edit in edits {
                    item.at.line = edit.moved(item.at.line)?;
                }
                Some(item)
            })
            .collect();
        if self.files.set(path, items) {
            self.changed(vec![path.to_path_buf()], true, cx);
        }
    }

    pub fn renamed(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let changed = self.files.renamed(from, to);
        self.changed(changed, false, cx);
    }

    pub fn forget(&mut self, gone: &Path, cx: &mut Context<Self>) {
        let changed = self.files.forget(gone);
        self.changed(changed, false, cx);
    }

    fn changed(&mut self, paths: Vec<PathBuf>, by_edit: bool, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        BreakpointStore::record(self.root.clone(), self.files.clone(), cx);
        for path in paths {
            cx.emit(BreakpointsChanged { path, by_edit });
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, Entity, TestAppContext};

    use super::{
        Breakpoint, BreakpointStore, Breakpoints, BreakpointsChanged, LineEdit, SavedBreakpoints,
    };
    use crate::project_states::ProjectState as _;

    fn setup(cx: &mut TestAppContext) -> (Entity<Breakpoints>, Rc<RefCell<Vec<PathBuf>>>) {
        cx.update(|cx| {
            BreakpointStore::init_with_file(None, cx);
            let breakpoints = cx.new(|cx| Breakpoints::new("/p".into(), cx));
            let changed = Rc::new(RefCell::new(Vec::new()));
            cx.subscribe(&breakpoints, {
                let changed = changed.clone();
                move |_, event: &BreakpointsChanged, _| {
                    changed.borrow_mut().push(event.path.clone());
                }
            })
            .detach();
            (breakpoints, changed)
        })
    }

    fn lines(breakpoints: &Entity<Breakpoints>, cx: &TestAppContext, path: &str) -> Vec<u32> {
        breakpoints.read_with(cx, |breakpoints, _| {
            let items = breakpoints.of(Path::new(path)).iter();
            items.map(|item| item.at.line).collect()
        })
    }

    #[gpui_kit::test]
    fn toggling_places_in_line_order_removes_and_is_remembered(cx: &mut TestAppContext) {
        let (breakpoints, changed) = setup(cx);
        let path = Path::new("/p/a.rs");
        for line in [7, 3, 5, 5] {
            breakpoints.update(cx, |breakpoints, cx| breakpoints.toggle(path, line, cx));
        }
        assert_eq!(lines(&breakpoints, cx, "/p/a.rs"), [3, 7]);
        assert_eq!(changed.borrow().len(), 4);

        let reopened = cx.update(|cx| cx.new(|cx| Breakpoints::new("/p".into(), cx)));
        assert_eq!(lines(&reopened, cx, "/p/a.rs"), [3, 7]);
    }

    #[gpui_kit::test]
    fn only_enabled_breakpoints_are_sent(cx: &mut TestAppContext) {
        let (breakpoints, _) = setup(cx);
        let off = Breakpoint {
            enabled: false,
            ..Breakpoint::new(2)
        };
        breakpoints.update(cx, |breakpoints, cx| {
            breakpoints.set(Path::new("/p/a"), vec![Breakpoint::new(1), off.clone()], cx);
            breakpoints.set(Path::new("/p/b"), vec![off], cx);
            let all = breakpoints.all_enabled();
            assert_eq!(all.len(), 1);
            assert_eq!(all[Path::new("/p/a")], [Breakpoint::new(1).at]);
        });
    }

    #[gpui_kit::test]
    fn setting_the_same_breakpoints_reports_no_change(cx: &mut TestAppContext) {
        let (breakpoints, changed) = setup(cx);
        for _ in 0..2 {
            breakpoints.update(cx, |breakpoints, cx| {
                // 行が重なったら 1 つにする。
                let items = vec![Breakpoint::new(4), Breakpoint::new(4)];
                breakpoints.set(Path::new("/p/a"), items, cx);
            });
        }
        assert_eq!(lines(&breakpoints, cx, "/p/a"), [4]);
        assert_eq!(changed.borrow().len(), 1);
    }

    #[gpui_kit::test]
    fn breakpoints_follow_moved_and_removed_files(cx: &mut TestAppContext) {
        let (breakpoints, changed) = setup(cx);
        breakpoints.update(cx, |breakpoints, cx| {
            breakpoints.toggle(Path::new("/p/src/a"), 1, cx);
            breakpoints.toggle(Path::new("/p/lib/a"), 9, cx);
        });
        changed.borrow_mut().clear();
        breakpoints.update(cx, |breakpoints, cx| {
            breakpoints.renamed(Path::new("/p/src"), Path::new("/p/lib"), cx);
        });
        assert_eq!(lines(&breakpoints, cx, "/p/src/a"), [] as [u32; 0]);
        assert_eq!(lines(&breakpoints, cx, "/p/lib/a"), [1]);
        assert_eq!(
            *changed.borrow(),
            [PathBuf::from("/p/src/a"), PathBuf::from("/p/lib/a")]
        );
        breakpoints.update(cx, |breakpoints, cx| {
            breakpoints.forget(Path::new("/p/lib"), cx);
            assert_eq!(breakpoints.iter().count(), 0);
        });
    }

    #[test]
    fn lines_follow_edits() {
        for (start, old_end, new_end, line, moved) in [
            // 前の行に、1 行足す。
            ((0, 3), (0, 3), (1, 0), 3, Some(4)),
            // 行の頭で改行すると、下に押される。
            ((2, 0), (2, 0), (3, 0), 3, Some(4)),
            // 行の途中で改行しても、残る。
            ((2, 5), (2, 5), (3, 2), 3, Some(3)),
            // 後の行の編集では、動かない。
            ((4, 0), (5, 0), (4, 0), 3, Some(3)),
            // その行ごと消す。
            ((2, 0), (3, 0), (2, 0), 3, None),
            // 消した行のすぐ後ろは、詰まる。
            ((1, 0), (2, 0), (1, 0), 3, Some(2)),
            // 前の行の終わりから消すと、前の行につながる。
            ((1, 4), (2, 0), (1, 4), 3, Some(2)),
            // まとめて書き換えたら、同じ順の行に残す。
            ((0, 0), (9, 0), (9, 0), 3, Some(3)),
            ((0, 0), (9, 0), (1, 0), 3, Some(2)),
        ] {
            let edit = LineEdit {
                start,
                old_end,
                new_end,
            };
            assert_eq!(edit.moved(line), moved, "{edit:?}");
        }
    }

    #[test]
    fn saved_breakpoints_round_trip_through_one_line() {
        let mut saved = SavedBreakpoints::default();
        let mut breakpoint = Breakpoint::new(3);
        breakpoint.at.condition = Some("a\t== \"b\"\n".into());
        breakpoint.enabled = false;
        saved.set(Path::new("/p/with\ttab"), vec![breakpoint]);
        let text = saved.serialize();
        assert!(!text.contains(['\t', '\n']));
        assert_eq!(SavedBreakpoints::parse(&[&text]), Some(saved));
    }
}

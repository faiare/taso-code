//! エディタの分割と、それぞれのタブの並び。
//!
//! 分割ごとに持つのは、タブの並びと前面だけ。1 つのファイルのタブは、すべての分割を通して 1 つに
//! 限る（本文・取り消しの履歴・スクロール・カーソルは、部品の `EditorState` が 1 つにまとめて持ち、
//! 2 か所には描けない）。ファイルを扱う処理は、分割を意識せずに、すべてのタブを巡るもの
//! （[`Panes::iter`]・[`Panes::position`]）と、最後に使った分割の前面（[`Panes::active_item`]）を使う。

use std::path::{Path, PathBuf};

use gpui_kit::Axis;
use serde::{Deserialize, Serialize};

use crate::tabs::Tabs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PaneId(u64);

impl PaneId {
    /// 要素の ID などに使う番号。
    pub fn number(self) -> u64 {
        self.0
    }
}

/// 境界の番号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SplitId(u64);

impl SplitId {
    pub fn number(self) -> u64 {
        self.0
    }
}

/// タブのある分割と、その中での位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TabAt {
    pub pane: PaneId,
    pub ix: usize,
}

/// 新しい分割を、どちらに作るか。保存にも使うので、名前を変えない。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    Right,
    Down,
}

impl Direction {
    pub fn axis(self) -> Axis {
        match self {
            Self::Right => Axis::Horizontal,
            Self::Down => Axis::Vertical,
        }
    }
}

/// 分割の中の、新しい分割を作る側。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    fn direction(self) -> Direction {
        match self {
            Self::Left | Self::Right => Direction::Right,
            Self::Up | Self::Down => Direction::Down,
        }
    }

    /// 新しい分割が、元の分割より前（左か上）に来るか。
    fn is_before(self) -> bool {
        matches!(self, Self::Left | Self::Up)
    }
}

/// 分割の形。
pub(super) enum Shape {
    Pane(PaneId),
    Split(Box<Split>),
}

/// 2 つに分けたところ。
pub(super) struct Split {
    pub id: SplitId,
    pub direction: Direction,
    /// 左（上）の割合。
    pub ratio: f32,
    pub first: Shape,
    pub second: Shape,
}

impl Shape {
    fn first_pane(&self) -> PaneId {
        match self {
            Self::Pane(id) => *id,
            Self::Split(split) => split.first.first_pane(),
        }
    }

    fn last_pane(&self) -> PaneId {
        match self {
            Self::Pane(id) => *id,
            Self::Split(split) => split.second.last_pane(),
        }
    }

    /// `pane` を、`f` が作る形に替える。
    fn replace(&mut self, pane: PaneId, f: impl FnOnce(PaneId) -> Self) {
        match self {
            Self::Pane(id) if *id == pane => *self = f(pane),
            Self::Pane(_) => {}
            Self::Split(split) if split.first.contains(pane) => split.first.replace(pane, f),
            Self::Split(split) => split.second.replace(pane, f),
        }
    }

    fn contains(&self, pane: PaneId) -> bool {
        match self {
            Self::Pane(id) => *id == pane,
            Self::Split(split) => split.first.contains(pane) || split.second.contains(pane),
        }
    }

    /// `pane` を除いて隣に広げさせ、その場所に最も近い分割を返す。1 つだけの分割は除けない。
    fn remove(&mut self, pane: PaneId) -> Option<PaneId> {
        let Self::Split(split) = self else {
            return None;
        };
        let is_gone = |shape: &Self| matches!(shape, Self::Pane(id) if *id == pane);
        let (rest, heir) = if is_gone(&split.first) {
            let heir = split.second.first_pane();
            (&mut split.second, heir)
        } else if is_gone(&split.second) {
            let heir = split.first.last_pane();
            (&mut split.first, heir)
        } else {
            return split
                .first
                .remove(pane)
                .or_else(|| split.second.remove(pane));
        };
        *self = std::mem::replace(rest, Self::Pane(pane));
        Some(heir)
    }

    fn split_mut(&mut self, id: SplitId) -> Option<&mut Split> {
        let Self::Split(split) = self else {
            return None;
        };
        if split.id == id {
            return Some(split);
        }
        let split = &mut **split;
        split
            .first
            .split_mut(id)
            .or_else(|| split.second.split_mut(id))
    }

    /// `direction` に最も多く並ぶところの、分割の数。
    fn span(&self, direction: Direction) -> f32 {
        match self {
            Self::Pane(_) => 1.,
            Self::Split(split) => {
                let (first, second) = (split.first.span(direction), split.second.span(direction));
                if split.direction == direction {
                    first + second
                } else {
                    first.max(second)
                }
            }
        }
    }
}

/// 分割の形と、それぞれに並ぶファイルの、保存しておける形。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedPanes {
    Pane {
        files: Vec<PathBuf>,
        active: Option<PathBuf>,
    },
    Split {
        direction: Direction,
        ratio: f32,
        first: Box<SavedPanes>,
        second: Box<SavedPanes>,
    },
}

impl SavedPanes {
    /// `keep` を満たさないファイルを除く。
    pub fn retain(&mut self, keep: &impl Fn(&Path) -> bool) {
        match self {
            Self::Pane { files, active } => {
                files.retain(|path| keep(path));
                active.take_if(|path| !keep(path));
            }
            Self::Split { first, second, .. } => {
                first.retain(keep);
                second.retain(keep);
            }
        }
    }
}

pub(super) struct Panes<T> {
    /// 必ず 1 つ以上ある。左上から順（`shape` をたどる順と同じ）。
    leaves: Vec<(PaneId, Tabs<T>)>,
    shape: Shape,
    /// 最後に使った分割。
    active: PaneId,
    /// 次に作る分割と境界の番号。使い回さない。
    next: u64,
}

impl<T> Panes<T> {
    pub fn new() -> Self {
        let id = PaneId(0);
        Self {
            leaves: vec![(id, Tabs::new())],
            shape: Shape::Pane(id),
            active: id,
            next: 1,
        }
    }

    fn next(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    pub fn is_split(&self) -> bool {
        self.leaves.len() > 1
    }

    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    /// 最後に使った分割。
    pub fn active_pane(&self) -> PaneId {
        self.active
    }

    pub fn pane_ids(&self) -> impl Iterator<Item = PaneId> {
        self.leaves.iter().map(|(id, _)| *id)
    }

    pub fn has_pane(&self, pane: PaneId) -> bool {
        self.pane_ids().any(|id| id == pane)
    }

    /// `pane` のタブの並び。
    pub fn pane(&self, pane: PaneId) -> Option<&Tabs<T>> {
        let (_, tabs) = self.leaves.iter().find(|(id, _)| *id == pane)?;
        Some(tabs)
    }

    fn pane_mut(&mut self, pane: PaneId) -> Option<&mut Tabs<T>> {
        let (_, tabs) = self.leaves.iter_mut().find(|(id, _)| *id == pane)?;
        Some(tabs)
    }

    /// すべての分割のタブの数。
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.leaves.iter().map(|(_, tabs)| tabs.len()).sum()
    }

    /// すべての分割のタブ。
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.leaves.iter().flat_map(|(_, tabs)| tabs.iter())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.leaves.iter_mut().flat_map(|(_, tabs)| tabs.iter_mut())
    }

    /// すべての分割のタブと、その場所。
    pub fn iter_at(&self) -> impl Iterator<Item = (TabAt, &T)> {
        self.leaves.iter().flat_map(|(pane, tabs)| {
            let pane = *pane;
            tabs.iter()
                .enumerate()
                .map(move |(ix, tab)| (TabAt { pane, ix }, tab))
        })
    }

    pub fn get(&self, at: TabAt) -> Option<&T> {
        self.pane(at.pane)?.get(at.ix)
    }

    pub fn get_mut(&mut self, at: TabAt) -> Option<&mut T> {
        self.pane_mut(at.pane)?.get_mut(at.ix)
    }

    /// すべての分割から探す。
    pub fn position(&self, mut predicate: impl FnMut(&T) -> bool) -> Option<TabAt> {
        self.leaves.iter().find_map(|(pane, tabs)| {
            let ix = tabs.position(&mut predicate)?;
            Some(TabAt { pane: *pane, ix })
        })
    }

    /// 最後に使った分割の、前面のタブの場所。
    pub fn active(&self) -> Option<TabAt> {
        let ix = self.pane(self.active)?.active()?;
        Some(TabAt {
            pane: self.active,
            ix,
        })
    }

    /// 最後に使った分割の、前面のタブ。
    pub fn active_item(&self) -> Option<&T> {
        self.pane(self.active)?.active_item()
    }

    /// それぞれの分割で前面にある（画面に見えている）タブ。
    pub fn fronts(&self) -> impl Iterator<Item = TabAt> {
        self.leaves.iter().filter_map(|(pane, tabs)| {
            Some(TabAt {
                pane: *pane,
                ix: tabs.active()?,
            })
        })
    }

    /// `pane`（閉じていれば、最後に使った分割）の、前面のタブの右に足して前面に出す。
    pub fn insert_in(&mut self, pane: PaneId, item: T) -> TabAt {
        let pane = if self.has_pane(pane) {
            pane
        } else {
            self.active
        };
        let ix = self.pane_mut(pane).map_or(0, |tabs| tabs.insert(item));
        self.active = pane;
        TabAt { pane, ix }
    }

    /// 最後に使った分割の、前面のタブの右に足して前面に出す。
    pub fn insert(&mut self, item: T) -> TabAt {
        self.insert_in(self.active, item)
    }

    /// `at` のタブを、その分割の前面に出し、その分割を使う。
    pub fn activate(&mut self, at: TabAt) {
        if let Some(tabs) = self.pane_mut(at.pane) {
            tabs.activate(at.ix);
            self.active = at.pane;
        }
    }

    /// 最後に使った分割を `pane` にする。変わらなければ `false`。
    pub fn activate_pane(&mut self, pane: PaneId) -> bool {
        let changed = self.active != pane && self.has_pane(pane);
        if changed {
            self.active = pane;
        }
        changed
    }

    /// `active` から `step` だけ次（負なら前）の分割。端では反対の端へ回る。
    pub fn neighbour(&self, step: isize) -> Option<PaneId> {
        let current = self.pane_ids().position(|id| id == self.active)?;
        let current = isize::try_from(current).ok()?;
        let len = isize::try_from(self.leaves.len()).ok()?;
        let ix = usize::try_from((current + step).rem_euclid(len)).ok()?;
        Some(self.leaves.get(ix)?.0)
    }

    /// 最後に使った分割の中で、前面を `step` だけ右（負なら左）へ移す。
    pub fn activate_by(&mut self, step: isize) {
        if let Some(tabs) = self.pane_mut(self.active) {
            tabs.activate_by(step);
        }
    }

    /// `at` のタブを外す。最後のタブを外した分割は閉じる。
    pub fn remove(&mut self, at: TabAt) -> Option<T> {
        let tabs = self.pane_mut(at.pane)?;
        let item = tabs.remove(at.ix)?;
        if tabs.len() == 0 {
            self.close_pane(at.pane);
        }
        Some(item)
    }

    /// 空の分割を閉じ、隣を広げる。タブがあるか、分割していなければ `false`。
    pub fn close_pane(&mut self, pane: PaneId) -> bool {
        if self.pane(pane).is_none_or(|tabs| tabs.len() > 0) {
            return false;
        }
        let Some(heir) = self.shape.remove(pane) else {
            return false;
        };
        self.leaves.retain(|(id, _)| *id != pane);
        if self.active == pane {
            self.active = heir;
        }
        true
    }

    /// 同じ分割の中で並べ替える。
    pub fn reorder(&mut self, pane: PaneId, from: usize, to: usize) {
        if let Some(tabs) = self.pane_mut(pane) {
            tabs.reorder(from, to);
        }
    }

    /// `from` のタブを、分割 `to` の `ix` 番目（`None` なら前面のタブの右）に移して、前面に出す。
    pub fn move_tab(&mut self, from: TabAt, to: PaneId, ix: Option<usize>) -> bool {
        if from.pane == to || !self.has_pane(to) {
            return false;
        }
        let Some(item) = self.remove(from) else {
            return false;
        };
        let placed = self.insert_in(to, item);
        if let (Some(ix), Some(tabs)) = (ix, self.pane_mut(to)) {
            tabs.reorder(placed.ix, ix.min(tabs.len() - 1));
        }
        true
    }

    /// 最後に使った分割を 2 つに分け、前面のタブを新しいほうに移して、そちらを使う。
    ///
    /// タブが 1 つだけなら元の分割に残し、新しいほうは空にする（次に開くファイルを並べられる）。
    /// タブがなければ、分けずに `false`。
    pub fn split(&mut self, direction: Direction) -> bool {
        let Some(from) = self.active() else {
            return false;
        };
        let side = match direction {
            Direction::Right => Side::Right,
            Direction::Down => Side::Down,
        };
        let is_alone = self.pane(from.pane).is_some_and(|tabs| tabs.len() == 1);
        let Some(new) = self.add_pane(from.pane, side) else {
            return false;
        };
        if !is_alone {
            self.move_tab(from, new, None);
        }
        self.active = new;
        true
    }

    /// `pane` の `side` に新しい分割を作り、`from` のタブを移して、そちらを使う。
    ///
    /// `pane` のただ 1 つのタブを、その隣に分けても変わらないので、分けずに `false`。
    pub fn split_off(&mut self, from: TabAt, pane: PaneId, side: Side) -> bool {
        if !self.can_split_off(from, pane) {
            return false;
        }
        let Some(new) = self.add_pane(pane, side) else {
            return false;
        };
        self.move_tab(from, new, None)
    }

    /// [`Self::split_off`] で分けられるか。
    pub fn can_split_off(&self, from: TabAt, pane: PaneId) -> bool {
        self.get(from).is_some()
            && self.has_pane(pane)
            && (from.pane != pane || self.pane(pane).is_some_and(|tabs| tabs.len() > 1))
    }

    /// `pane` を 2 つに分け、`side` に空の分割を作る。
    fn add_pane(&mut self, pane: PaneId, side: Side) -> Option<PaneId> {
        let at = self.pane_ids().position(|id| id == pane)?;
        let (new, id) = (PaneId(self.next()), SplitId(self.next()));
        self.shape.replace(pane, |old| {
            let (first, second) = if side.is_before() {
                (new, old)
            } else {
                (old, new)
            };
            Shape::Split(Box::new(Split {
                id,
                direction: side.direction(),
                ratio: 0.5,
                first: Shape::Pane(first),
                second: Shape::Pane(second),
            }))
        });
        let at = if side.is_before() { at } else { at + 1 };
        self.leaves.insert(at, (new, Tabs::new()));
        Some(new)
    }

    /// 長さ `length` の `id` の境界を、割合 `ratio` のところに動かす。どちらの側も、並んだ分割の
    /// それぞれに `min` を残す。
    pub fn resize(&mut self, id: SplitId, ratio: f32, min: f32, length: f32) -> bool {
        let Some(split) = self.shape.split_mut(id).filter(|_| length > 0.) else {
            return false;
        };
        let first = split.first.span(split.direction) * min / length;
        let second = split.second.span(split.direction) * min / length;
        split.ratio = if first + second >= 1. {
            // 収まらないときは、分割の数で分ける。
            first / (first + second)
        } else {
            ratio.clamp(first, 1. - second)
        };
        true
    }

    /// 1 つの空の分割に戻し、入っていたタブと、最後に使った分割の前面の位置を返す。
    pub fn take(&mut self) -> (Vec<T>, Option<usize>) {
        let active = self.active();
        let active = active.and_then(|active| self.iter_at().position(|(at, _)| at == active));
        let pane = PaneId(self.next());
        let old = std::mem::replace(&mut self.leaves, vec![(pane, Tabs::new())]);
        self.shape = Shape::Pane(pane);
        self.active = pane;
        let items = old
            .into_iter()
            .flat_map(|(_, mut tabs)| tabs.take().0)
            .collect();
        (items, active)
    }

    /// `items` を、`saved` の形に並べる。`active`（範囲外なら先頭）を前面に出し、その分割を使う。
    ///
    /// ファイルの残っていない分割は作らない。`saved` にないものは、最初の分割の後ろに足す。
    pub fn arrange(
        &mut self,
        items: Vec<T>,
        active: usize,
        saved: Option<&SavedPanes>,
        path_of: impl Fn(&T) -> Option<&Path>,
    ) {
        let active = if active < items.len() { active } else { 0 };
        let mut items: Vec<Option<T>> = items.into_iter().map(Some).collect();
        let mut panes = Vec::new();
        let mut front = None;
        let shape = saved.and_then(|saved| {
            self.build(saved, &mut items, active, &path_of, &mut panes, &mut front)
        });
        let shape = shape.unwrap_or_else(|| {
            let id = PaneId(self.next());
            panes.push((id, Vec::new(), 0));
            Shape::Pane(id)
        });
        let (first, rest, _) = &mut panes[0];
        for (ix, item) in items.iter_mut().enumerate() {
            if let Some(item) = item.take() {
                if ix == active {
                    front = Some(TabAt {
                        pane: *first,
                        ix: rest.len(),
                    });
                }
                rest.push(item);
            }
        }
        self.active = *first;
        self.shape = shape;
        self.leaves = panes
            .into_iter()
            .map(|(id, items, active)| {
                let mut tabs = Tabs::new();
                tabs.replace(items, active);
                (id, tabs)
            })
            .collect();
        if let Some(front) = front {
            self.activate(front);
        }
    }

    /// `saved` の形を作り、その順に `panes`（番号・タブ・前面）へ足す。`items` のうち並べたものは抜く。
    fn build(
        &mut self,
        saved: &SavedPanes,
        items: &mut [Option<T>],
        active: usize,
        path_of: &impl Fn(&T) -> Option<&Path>,
        panes: &mut Vec<(PaneId, Vec<T>, usize)>,
        front: &mut Option<TabAt>,
    ) -> Option<Shape> {
        match saved {
            SavedPanes::Pane {
                files,
                active: shown,
            } => {
                let pane = PaneId(self.next());
                let (mut placed, mut at) = (Vec::new(), 0);
                for (ix, slot) in items.iter_mut().enumerate() {
                    let path = slot.as_ref().and_then(path_of);
                    if !path.is_some_and(|path| files.iter().any(|file| file == path)) {
                        continue;
                    }
                    if path == shown.as_deref() {
                        at = placed.len();
                    }
                    if ix == active {
                        *front = Some(TabAt {
                            pane,
                            ix: placed.len(),
                        });
                    }
                    placed.extend(slot.take());
                }
                if placed.is_empty() {
                    return None;
                }
                panes.push((pane, placed, at));
                Some(Shape::Pane(pane))
            }
            SavedPanes::Split {
                direction,
                ratio,
                first,
                second,
            } => {
                let first = self.build(first, items, active, path_of, panes, front);
                let second = self.build(second, items, active, path_of, panes, front);
                match (first, second) {
                    (Some(first), Some(second)) => Some(Shape::Split(Box::new(Split {
                        id: SplitId(self.next()),
                        direction: *direction,
                        ratio: *ratio,
                        first,
                        second,
                    }))),
                    (first, second) => first.or(second),
                }
            }
        }
    }

    /// [`Self::arrange`] で戻せる形。ファイルのない分割は除き、1 つしか残らなければ `None`。
    pub fn saved(&self, path_of: impl Fn(&T) -> Option<&Path>) -> Option<SavedPanes> {
        if !self.is_split() {
            return None;
        }
        self.save(&self.shape, &path_of)
            .filter(|saved| matches!(saved, SavedPanes::Split { .. }))
    }

    fn save(&self, shape: &Shape, path_of: &impl Fn(&T) -> Option<&Path>) -> Option<SavedPanes> {
        match shape {
            Shape::Pane(id) => {
                let tabs = self.pane(*id)?;
                let files: Vec<PathBuf> = tabs
                    .iter()
                    .filter_map(path_of)
                    .map(Path::to_path_buf)
                    .collect();
                let active = tabs.active_item().and_then(path_of).map(Path::to_path_buf);
                (!files.is_empty()).then_some(SavedPanes::Pane { files, active })
            }
            Shape::Split(split) => {
                let first = self.save(&split.first, path_of);
                let second = self.save(&split.second, path_of);
                match (first, second) {
                    (Some(first), Some(second)) => Some(SavedPanes::Split {
                        direction: split.direction,
                        ratio: split.ratio,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (first, second) => first.or(second),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{Direction, PaneId, Panes, SavedPanes, Shape, Side, TabAt};

    type Names = Panes<&'static str>;

    fn panes(items: &[&'static str]) -> Names {
        let mut panes = Panes::new();
        for item in items {
            panes.insert(*item);
        }
        panes
    }

    /// 分割ごとのタブ。前面には `*`、使っている分割には `>` を付ける。
    fn shown(panes: &Names) -> Vec<String> {
        panes
            .pane_ids()
            .map(|id| {
                let tabs = panes.pane(id).unwrap();
                let mark = if panes.active_pane() == id { ">" } else { "" };
                let names: Vec<String> = tabs
                    .iter()
                    .enumerate()
                    .map(|(ix, name)| {
                        let front = if tabs.active() == Some(ix) { "*" } else { "" };
                        format!("{name}{front}")
                    })
                    .collect();
                format!("{mark}{}", names.join(" "))
            })
            .collect()
    }

    /// 形をたどった順の分割。
    fn in_shape(shape: &Shape) -> Vec<PaneId> {
        match shape {
            Shape::Pane(id) => vec![*id],
            Shape::Split(split) => [in_shape(&split.first), in_shape(&split.second)].concat(),
        }
    }

    #[track_caller]
    fn assert_consistent(panes: &Names) {
        assert_eq!(
            in_shape(panes.shape()),
            panes.pane_ids().collect::<Vec<_>>()
        );
        assert!(panes.has_pane(panes.active_pane()));
    }

    fn at(panes: &Names, name: &str) -> TabAt {
        panes.position(|item| *item == name).unwrap()
    }

    fn path<'a>(name: &'a &'static str) -> Option<&'a Path> {
        // `diff` は、ファイルでないタブの代わり。
        (*name != "diff").then_some(Path::new(*name))
    }

    #[test]
    fn splitting_moves_the_front_tab_and_a_single_tab_stays() {
        let mut it = panes(&["a", "b", "c"]);
        assert!(it.split(Direction::Right));
        assert_eq!(shown(&it), ["a b*", ">c*"]);
        assert!(it.split(Direction::Down));
        assert_eq!(shown(&it), ["a b*", "c*", ">"]);
        assert_consistent(&it);
        // 空の分割は分けられない。
        assert!(!it.split(Direction::Down));
        it.insert("d");
        assert_eq!(shown(&it), ["a b*", "c*", ">d*"]);
    }

    #[test]
    fn closing_the_last_tab_closes_the_split_and_uses_the_nearest_one() {
        let mut it = panes(&["a", "b", "c", "d"]);
        it.split(Direction::Right);
        it.activate(at(&it, "c"));
        it.split(Direction::Down);
        assert_eq!(shown(&it), ["a b*", ">c*", "d*"]);
        assert_consistent(&it);

        assert_eq!(it.remove(at(&it, "c")), Some("c"));
        assert_eq!(shown(&it), [">a b*", "d*"]);
        assert_consistent(&it);
        // 使っていない分割を閉じても、使っている分割は変わらない。
        it.remove(at(&it, "d"));
        assert_eq!(shown(&it), [">a b*"]);
        assert!(!it.is_split());
        // 最後の分割は、空になっても残る。
        it.remove(at(&it, "a"));
        it.remove(at(&it, "b"));
        assert_eq!(shown(&it), [">"]);
        assert!(!it.close_pane(it.active_pane()));
    }

    #[test]
    fn a_split_with_tabs_is_not_closed() {
        let mut it = panes(&["a", "b"]);
        it.split(Direction::Right);
        assert!(!it.close_pane(it.active_pane()));
        assert_eq!(it.len(), 2);
    }

    #[test]
    fn tabs_move_between_splits() {
        let mut it = panes(&["a", "b", "c"]);
        it.split(Direction::Right);
        let left = it.neighbour(1).unwrap();
        let right = it.active_pane();
        assert!(it.move_tab(at(&it, "a"), right, Some(0)));
        assert_eq!(shown(&it), ["b*", ">a* c"]);
        // 端を越える位置は、最後にする。
        assert!(it.move_tab(at(&it, "b"), right, Some(9)));
        assert_eq!(shown(&it), [">a c b*"]);
        assert_consistent(&it);
        // 閉じた分割には移せず、タブも失わない。
        assert!(!it.move_tab(at(&it, "a"), left, None));
        assert_eq!(it.len(), 3);
    }

    #[test]
    fn a_tab_is_split_off_to_every_side_of_any_split() {
        for (side, expected, is_row) in [
            (Side::Left, [">b*", "a c*"], true),
            (Side::Right, ["a c*", ">b*"], true),
            (Side::Up, [">b*", "a c*"], false),
            (Side::Down, ["a c*", ">b*"], false),
        ] {
            let mut it = panes(&["a", "b", "c"]);
            assert!(it.split_off(at(&it, "b"), it.active_pane(), side));
            assert_eq!(shown(&it), expected, "{side:?}");
            assert_consistent(&it);
            let Shape::Split(split) = it.shape() else {
                panic!("分かれていません");
            };
            assert_eq!(split.direction == Direction::Right, is_row, "{side:?}");
        }

        // ほかの分割の隣に落とす。最後のタブを出した分割は閉じる。
        let mut it = panes(&["a", "b"]);
        it.split(Direction::Right);
        let left = at(&it, "a").pane;
        assert!(it.split_off(at(&it, "b"), left, Side::Up));
        assert_eq!(shown(&it), [">b*", "a*"]);
        assert_consistent(&it);
    }

    #[test]
    fn the_only_tab_of_a_split_is_not_split_off_beside_itself() {
        let mut it = panes(&["a"]);
        assert!(!it.split_off(at(&it, "a"), it.active_pane(), Side::Left));
        assert_eq!(shown(&it), [">a*"]);
        assert!(!it.is_split());
    }

    #[test]
    fn stepping_goes_around_the_splits() {
        let mut it = panes(&["a", "b", "c"]);
        assert_eq!(it.neighbour(1), Some(it.active_pane()));
        it.split(Direction::Right);
        it.activate(at(&it, "b"));
        it.split(Direction::Down);
        assert_eq!(shown(&it), ["a*", ">b*", "c*"]);
        for (step, front) in [(1, "c"), (1, "a"), (-1, "c"), (-1, "b")] {
            let pane = it.neighbour(step).unwrap();
            assert!(it.activate_pane(pane));
            assert_eq!(it.active_item(), Some(&front));
        }
    }

    #[test]
    fn a_tab_opened_for_a_closed_split_goes_to_the_one_in_use() {
        let mut it = panes(&["a", "b"]);
        it.split(Direction::Right);
        let closed = it.active_pane();
        it.remove(at(&it, "b"));
        it.insert_in(closed, "c");
        assert_eq!(shown(&it), [">a c*"]);
    }

    #[test]
    fn resizing_leaves_room_for_every_split_on_both_sides() {
        let mut it = panes(&["a", "b", "c"]);
        it.split(Direction::Right);
        it.activate(at(&it, "b"));
        let Shape::Split(outer) = it.shape() else {
            panic!("分かれていません");
        };
        let outer = outer.id;
        // 左側だけを、さらに左右に分ける。
        it.split(Direction::Right);
        let ratio = |it: &Names| match it.shape() {
            Shape::Split(split) => split.ratio,
            Shape::Pane(_) => panic!("分かれていません"),
        };
        for (asked, expected) in [(0.6, 0.6), (0.05, 0.2), (0.99, 0.9)] {
            assert!(it.resize(outer, asked, 100., 1000.));
            assert!((ratio(&it) - expected).abs() < 0.001, "{}", ratio(&it));
        }
        // 収まらなければ、数で分ける。
        assert!(it.resize(outer, 0.1, 100., 150.));
        assert!((ratio(&it) - 2. / 3.).abs() < 0.001);
        assert!(!it.resize(outer, 0.1, 100., 0.));
    }

    #[test]
    fn a_saved_arrangement_is_restored() {
        let mut it = panes(&["a", "b", "c", "d"]);
        it.split(Direction::Right);
        it.activate(at(&it, "a"));
        it.split(Direction::Down);
        it.activate(at(&it, "c"));
        let before = shown(&it);
        let saved = it.saved(path).unwrap();
        let text = serde_json::to_string(&saved).unwrap();
        assert_eq!(serde_json::from_str::<SavedPanes>(&text).unwrap(), saved);

        let (items, active) = it.take();
        assert_eq!(shown(&it), [">"]);
        it.arrange(items, active.unwrap(), Some(&saved), path);
        assert_eq!(shown(&it), before);
        assert_eq!(it.saved(path), Some(saved));
        assert_consistent(&it);
    }

    #[test]
    fn missing_files_leave_no_empty_split_and_unknown_ones_are_kept() {
        let mut it = panes(&["a", "b", "c"]);
        it.split(Direction::Right);
        it.split(Direction::Down);
        it.insert("d");
        assert_eq!(shown(&it), ["a b*", "c*", ">d*"]);
        let saved = it.saved(path).unwrap();

        // `c` がなくなり、`new` と `diff` が増えた。
        let mut it = Panes::new();
        it.arrange(vec!["a", "b", "d", "new", "diff"], 3, Some(&saved), path);
        assert_eq!(shown(&it), [">a b new* diff", "d*"]);
        assert_consistent(&it);
        // どれも残っていなければ、分けない。
        it.arrange(vec!["x", "y"], 1, Some(&saved), path);
        assert_eq!(shown(&it), [">x y*"]);
        it.arrange(Vec::new(), 0, Some(&saved), path);
        assert_eq!(shown(&it), [">"]);
    }

    #[test]
    fn splits_without_files_are_not_saved() {
        let mut it = panes(&["a", "diff"]);
        assert_eq!(it.saved(path), None);
        it.split(Direction::Right);
        assert_eq!(it.saved(path), None);
        it.insert("b");
        it.split(Direction::Down);
        let Some(SavedPanes::Split { second, .. }) = it.saved(path) else {
            panic!("分かれていません");
        };
        assert_eq!(
            *second,
            SavedPanes::Pane {
                files: vec!["b".into()],
                active: Some("b".into()),
            }
        );
    }

    #[test]
    fn the_same_file_is_never_placed_twice() {
        let twice = SavedPanes::Split {
            direction: Direction::Right,
            ratio: 0.5,
            first: Box::new(SavedPanes::Pane {
                files: vec!["a".into(), "b".into()],
                active: None,
            }),
            second: Box::new(SavedPanes::Pane {
                files: vec!["a".into(), "c".into()],
                active: Some("a".into()),
            }),
        };
        let mut it = Panes::new();
        it.arrange(vec!["a", "b", "c"], 0, Some(&twice), path);
        assert_eq!(shown(&it), [">a* b", "c*"]);
    }
}

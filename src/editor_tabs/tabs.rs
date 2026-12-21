//! エディタのタブの並びと、どれが前面にあるか。

pub struct Tabs<T> {
    items: Vec<T>,
    active: Option<usize>,
}

impl<T> Tabs<T> {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            active: None,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }

    pub fn get(&self, ix: usize) -> Option<&T> {
        self.items.get(ix)
    }

    pub fn get_mut(&mut self, ix: usize) -> Option<&mut T> {
        self.items.get_mut(ix)
    }

    pub fn position(&self, predicate: impl FnMut(&T) -> bool) -> Option<usize> {
        self.items.iter().position(predicate)
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn active_item(&self) -> Option<&T> {
        self.items.get(self.active?)
    }

    /// 前面のタブの右に `item` を足して前面に出し、その位置を返す。
    pub fn insert(&mut self, item: T) -> usize {
        let ix = self.active.map_or(self.items.len(), |active| active + 1);
        self.items.insert(ix, item);
        self.active = Some(ix);
        ix
    }

    /// `ix` を前面に出す。範囲外なら何もしない。
    pub fn activate(&mut self, ix: usize) {
        if ix < self.items.len() {
            self.active = Some(ix);
        }
    }

    /// `ix` のタブを外す。前面のタブを外したら右隣を、なければ左隣を前面に出す。
    pub fn remove(&mut self, ix: usize) -> Option<T> {
        if ix >= self.items.len() {
            return None;
        }
        let item = self.items.remove(ix);
        self.active = match self.active {
            _ if self.items.is_empty() => None,
            Some(active) if active > ix => Some(active - 1),
            Some(active) if active == ix => Some(ix.min(self.items.len() - 1)),
            active => active,
        };
        Some(item)
    }

    /// `from` のタブを動かし、動かした後に `to` の位置に来るようにする。前面のタブは変わらない。
    pub fn reorder(&mut self, from: usize, to: usize) {
        if from >= self.items.len() || to >= self.items.len() || from == to {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.active = self.active.map(|active| match active {
            _ if active == from => to,
            _ if from < active && active <= to => active - 1,
            _ if to <= active && active < from => active + 1,
            _ => active,
        });
    }
}

/// 編集と保存の回数から、未保存の変更があるかを決める。
///
/// 保存を始めてから終わるまでに編集されたら、保存が終わっても未保存のままにする。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Revision {
    edits: u64,
    saved: u64,
}

impl Revision {
    pub fn edited(&mut self) {
        self.edits += 1;
    }

    pub fn is_dirty(&self) -> bool {
        self.edits != self.saved
    }

    /// 保存を始める。終わったら返した値を [`Self::saved`] に渡す。
    pub fn start_save(&self) -> u64 {
        self.edits
    }

    pub fn saved(&mut self, at: u64) {
        self.saved = at;
    }
}

#[cfg(test)]
mod tests {
    use super::{Revision, Tabs};

    fn tabs(items: &[&'static str], active: usize) -> Tabs<&'static str> {
        let mut tabs = Tabs::new();
        for item in items {
            tabs.insert(*item);
        }
        tabs.activate(active);
        tabs
    }

    fn items(tabs: &Tabs<&'static str>) -> Vec<&'static str> {
        tabs.iter().copied().collect()
    }

    #[test]
    fn inserting_places_the_tab_right_of_the_active_one_and_activates_it() {
        let mut tabs = tabs(&["a", "b", "c"], 0);
        assert_eq!(tabs.insert("d"), 1);
        assert_eq!(items(&tabs), ["a", "d", "b", "c"]);
        assert_eq!(tabs.active_item(), Some(&"d"));
    }

    #[test]
    fn removing_the_active_tab_activates_the_right_neighbour() {
        let mut tabs = tabs(&["a", "b", "c"], 1);
        assert_eq!(tabs.remove(1), Some("b"));
        assert_eq!(tabs.active_item(), Some(&"c"));
    }

    #[test]
    fn removing_the_last_active_tab_activates_the_left_neighbour() {
        let mut tabs = tabs(&["a", "b", "c"], 2);
        tabs.remove(2);
        assert_eq!(tabs.active_item(), Some(&"b"));
    }

    #[test]
    fn removing_a_tab_left_of_the_active_one_keeps_the_active_tab() {
        let mut tabs = tabs(&["a", "b", "c"], 2);
        tabs.remove(0);
        assert_eq!(tabs.active_item(), Some(&"c"));
        assert_eq!(tabs.active(), Some(1));
    }

    #[test]
    fn removing_the_only_tab_leaves_nothing_active() {
        let mut tabs = tabs(&["a"], 0);
        tabs.remove(0);
        assert_eq!(tabs.len(), 0);
        assert_eq!(tabs.active(), None);
        assert_eq!(tabs.remove(0), None);
    }

    #[test]
    fn reordering_keeps_the_active_tab() {
        let mut tabs = tabs(&["a", "b", "c"], 0);
        tabs.reorder(0, 2);
        assert_eq!(items(&tabs), ["b", "c", "a"]);
        assert_eq!(tabs.active_item(), Some(&"a"));
        tabs.reorder(1, 0);
        assert_eq!(items(&tabs), ["c", "b", "a"]);
        assert_eq!(tabs.active_item(), Some(&"a"));
    }

    #[test]
    fn an_edit_during_a_save_keeps_the_file_dirty() {
        let mut revision = Revision::default();
        assert!(!revision.is_dirty());
        revision.edited();
        let save = revision.start_save();
        revision.edited();
        revision.saved(save);
        assert!(revision.is_dirty());
        let save = revision.start_save();
        revision.saved(save);
        assert!(!revision.is_dirty());
    }
}

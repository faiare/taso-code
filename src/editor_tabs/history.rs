//! 定義へ移動した跡。戻る・進むで行き来する。

use std::path::{Path, PathBuf};

use gpui_kit::component::input::Position;

/// 覚えておく移動の数。超えたら、古いものから忘れる。
const LIMIT: usize = 100;

/// ファイルの中の、カーソルの位置。
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    pub cursor: Position,
}

/// 移動する前にいた場所と、戻る前にいた場所。どちらも、末尾が最も新しい。
#[derive(Default)]
pub struct History {
    back: Vec<Place>,
    forward: Vec<Place>,
}

impl History {
    /// `from` からほかの場所へ移動した。戻った先から移動し直したので、進む先は忘れる。
    pub fn record(&mut self, from: Place) {
        self.forward.clear();
        if self.back.last() == Some(&from) {
            return;
        }
        if self.back.len() == LIMIT {
            self.back.remove(0);
        }
        self.back.push(from);
    }

    /// 1 つ前の場所。いまの場所 `current` は、進む先として覚える。
    pub fn go_back(&mut self, current: Option<Place>) -> Option<Place> {
        Self::step(&mut self.back, &mut self.forward, current)
    }

    /// 戻る前にいた場所。いまの場所 `current` は、戻る先として覚える。
    pub fn go_forward(&mut self, current: Option<Place>) -> Option<Place> {
        Self::step(&mut self.forward, &mut self.back, current)
    }

    fn step(from: &mut Vec<Place>, to: &mut Vec<Place>, current: Option<Place>) -> Option<Place> {
        // いまいる場所へ移っても何も起きないので、飛ばす（移動先を開けなかったときなどに残る）。
        while let Some(place) = from.pop() {
            if current.as_ref() != Some(&place) {
                to.extend(current);
                return Some(place);
            }
        }
        None
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// 覚えている場所のパスを、`renamed` が返す新しいパスに合わせる（`None` なら変えない）。
    pub fn rename(&mut self, renamed: impl Fn(&Path) -> Option<PathBuf>) {
        for place in self.back.iter_mut().chain(&mut self.forward) {
            if let Some(path) = renamed(&place.path) {
                place.path = path;
            }
        }
    }

    /// `gone` を満たすパスの場所を忘れる。
    pub fn forget(&mut self, gone: impl Fn(&Path) -> bool) {
        self.back.retain(|place| !gone(&place.path));
        self.forward.retain(|place| !gone(&place.path));
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gpui_kit::component::input::Position;

    use super::{History, LIMIT, Place};

    fn place(path: &str, line: u32) -> Place {
        Place {
            path: PathBuf::from(path),
            cursor: Position::new(line, 0),
        }
    }

    fn recorded(places: &[Place]) -> History {
        let mut history = History::default();
        for place in places {
            history.record(place.clone());
        }
        history
    }

    /// `current` から、戻れなくなるまで戻って通った場所。
    fn walk_back(history: &mut History, mut current: Place) -> Vec<Place> {
        std::iter::from_fn(|| {
            current = history.go_back(Some(current.clone()))?;
            Some(current.clone())
        })
        .collect()
    }

    #[test]
    fn going_back_visits_the_recorded_places_newest_first() {
        let mut history = recorded(&[place("a", 1), place("b", 2)]);

        let visited = walk_back(&mut history, place("c", 3));

        assert_eq!(visited, [place("b", 2), place("a", 1)]);
    }

    #[test]
    fn going_forward_returns_through_the_places_left_by_going_back() {
        let mut history = recorded(&[place("a", 1), place("b", 2)]);
        walk_back(&mut history, place("c", 3));

        assert_eq!(history.go_forward(Some(place("a", 1))), Some(place("b", 2)));
        assert_eq!(history.go_forward(Some(place("b", 2))), Some(place("c", 3)));
        assert_eq!(history.go_forward(Some(place("c", 3))), None);
        assert_eq!(history.go_back(Some(place("c", 3))), Some(place("b", 2)));
    }

    #[test]
    fn recording_after_going_back_forgets_the_places_ahead() {
        let mut history = recorded(&[place("a", 1)]);
        history.go_back(Some(place("b", 2)));

        history.record(place("a", 1));

        assert!(!history.can_go_forward());
        assert_eq!(history.go_forward(Some(place("c", 3))), None);
    }

    #[test]
    fn recording_the_same_place_in_a_row_keeps_it_once() {
        let mut history = recorded(&[place("a", 1), place("a", 1)]);

        assert_eq!(history.go_back(Some(place("b", 2))), Some(place("a", 1)));
        assert!(!history.can_go_back());
    }

    #[test]
    fn only_the_newest_places_up_to_the_limit_are_kept() {
        let limit = u32::try_from(LIMIT).unwrap();
        assert_eq!(limit, 100);
        let places: Vec<_> = (0..=limit).map(|line| place("a", line)).collect();
        let mut history = recorded(&places);

        let visited = walk_back(&mut history, place("b", 0));

        assert_eq!(visited.len(), LIMIT);
        assert_eq!(visited.last(), Some(&place("a", 1)));
    }

    #[test]
    fn places_equal_to_the_current_one_are_skipped() {
        let mut history = recorded(&[place("a", 1), place("b", 2)]);

        assert_eq!(history.go_back(Some(place("b", 2))), Some(place("a", 1)));
        assert_eq!(history.go_forward(Some(place("a", 1))), Some(place("b", 2)));
    }

    #[test]
    fn going_back_works_without_a_current_place_and_leaves_nothing_ahead() {
        let mut history = recorded(&[place("a", 1)]);

        assert_eq!(history.go_back(None), Some(place("a", 1)));
        assert!(!history.can_go_forward());
    }

    #[test]
    fn there_is_nowhere_to_go_without_history() {
        let mut history = History::default();

        assert!(!history.can_go_back());
        assert!(!history.can_go_forward());
        assert_eq!(history.go_back(Some(place("a", 1))), None);
        assert_eq!(history.go_forward(Some(place("a", 1))), None);
        // 移れなかったときは、いまの場所を覚えない。
        assert!(!history.can_go_back());
        assert!(!history.can_go_forward());
    }

    #[test]
    fn can_go_back_and_forward_follow_the_places_on_each_side() {
        let mut history = recorded(&[place("a", 1)]);
        assert!(history.can_go_back());
        assert!(!history.can_go_forward());

        history.go_back(Some(place("b", 2)));

        assert!(!history.can_go_back());
        assert!(history.can_go_forward());
    }

    /// `old` を戻る先と進む先の両方に持ち、いまは `other` の 2 行目にいる履歴。
    fn on_both_sides() -> History {
        let mut history = recorded(&[place("other", 0), place("old", 1), place("old", 2)]);
        history.go_back(Some(place("old", 3)));
        history.go_back(Some(place("old", 2)));
        history.go_forward(Some(place("old", 1)));
        history
    }

    #[test]
    fn renaming_applies_to_the_places_behind_and_ahead() {
        let mut history = on_both_sides();

        history.rename(|path| (path == Path::new("old")).then(|| PathBuf::from("new")));

        let current = place("new", 2);
        assert_eq!(
            history.go_back(Some(current.clone())),
            Some(place("new", 1))
        );
        assert_eq!(history.go_forward(Some(place("new", 1))), Some(current));
        assert_eq!(
            history.go_forward(Some(place("new", 2))),
            Some(place("new", 3))
        );
        assert_eq!(
            walk_back(&mut history, place("new", 3)),
            [place("new", 2), place("new", 1), place("other", 0)]
        );
    }

    #[test]
    fn forgetting_applies_to_the_places_behind_and_ahead() {
        let mut history = on_both_sides();

        history.forget(|path| path == Path::new("old"));

        assert!(!history.can_go_forward());
        assert_eq!(
            walk_back(&mut history, place("elsewhere", 0)),
            [place("other", 0)]
        );
    }
}

//! 結果の木。まとまりの状態・時間は、中のテストから決める。

use std::collections::HashMap;
use std::time::Duration;

use super::frameworks::{Report, Status};

/// これより多ければ、失敗のないまとまりを閉じておく。
const MAX_OPEN: usize = 200;

/// 実行の何番目の道具の、何番目のテストか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaseId {
    pub step: usize,
    pub case: usize,
}

#[derive(Debug)]
struct Node {
    name: String,
    status: Status,
    duration: Option<Duration>,
    case: Option<CaseId>,
    parent: Option<usize>,
    children: Vec<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
}

impl Counts {
    pub fn total(self) -> usize {
        self.passed + self.failed + self.skipped
    }

    fn add(&mut self, status: Status) {
        match status {
            Status::Passed => self.passed += 1,
            Status::Failed => self.failed += 1,
            Status::Skipped => self.skipped += 1,
        }
    }
}

#[derive(Debug, Default)]
pub struct Tree {
    nodes: Vec<Node>,
    roots: Vec<usize>,
    pub counts: Counts,
}

/// 利用者が開け閉めしたまとまり。動かし直しても残るよう、名前で覚える。
#[derive(Default)]
pub struct Folds(HashMap<Vec<String>, bool>);

/// 一覧の 1 行。
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    node: usize,
    pub depth: usize,
    pub name: String,
    pub status: Status,
    pub duration: Option<Duration>,
    pub case: Option<CaseId>,
    /// まとまりなら、開いているか。
    pub open: Option<bool>,
}

impl Tree {
    /// `steps` は、道具ごとの、頭に付ける名前と結果。
    pub fn new<'a>(steps: impl IntoIterator<Item = (Option<&'a str>, &'a Report)>) -> Self {
        let mut tree = Self::default();
        let mut groups: HashMap<(Option<usize>, &str), usize> = HashMap::new();
        for (step, (title, report)) in steps.into_iter().enumerate() {
            for (case, result) in report.cases.iter().enumerate() {
                let Some((name, parents)) = result.path.split_last() else {
                    continue;
                };
                let mut parent = None;
                for group in title.into_iter().chain(parents.iter().map(String::as_str)) {
                    let ix = *groups
                        .entry((parent, group))
                        .or_insert_with(|| tree.push(parent, group, None));
                    parent = Some(ix);
                }
                let ix = tree.push(parent, name, Some(CaseId { step, case }));
                tree.nodes[ix].status = result.status;
                tree.nodes[ix].duration = result.duration;
                tree.counts.add(result.status);
            }
            for (path, duration) in &report.durations {
                let mut parent = None;
                let path = title.into_iter().chain(path.iter().map(String::as_str));
                for group in path {
                    parent = groups.get(&(parent, group)).copied();
                }
                if let Some(ix) = parent {
                    tree.nodes[ix].duration = Some(*duration);
                }
            }
        }
        // 親は、必ず子より前にある。
        for ix in (0..tree.nodes.len()).rev() {
            let children = &tree.nodes[ix].children;
            if children.is_empty() {
                continue;
            }
            let has = |status| children.iter().any(|&it| tree.nodes[it].status == status);
            let status = [Status::Failed, Status::Passed]
                .into_iter()
                .find(|status| has(*status))
                .unwrap_or(Status::Skipped);
            let times = children.iter().filter_map(|&it| tree.nodes[it].duration);
            let total = times.reduce(Duration::saturating_add);
            let node = &mut tree.nodes[ix];
            node.status = status;
            node.duration = node.duration.or(total);
        }
        tree
    }

    fn push(&mut self, parent: Option<usize>, name: &str, case: Option<CaseId>) -> usize {
        let ix = self.nodes.len();
        self.nodes.push(Node {
            name: name.to_owned(),
            status: Status::Skipped,
            duration: None,
            case,
            parent,
            children: Vec::new(),
        });
        match parent {
            Some(parent) => self.nodes[parent].children.push(ix),
            None => self.roots.push(ix),
        }
        ix
    }

    fn key(&self, node: usize) -> Vec<String> {
        let mut key = Vec::new();
        let mut next = Some(node);
        while let Some(node) = next.and_then(|ix| self.nodes.get(ix)) {
            key.push(node.name.clone());
            next = node.parent;
        }
        key.reverse();
        key
    }

    /// 見えている行。
    pub fn rows(&self, folds: &Folds) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut pending: Vec<(usize, usize)> = self.roots.iter().rev().map(|&ix| (ix, 0)).collect();
        while let Some((ix, depth)) = pending.pop() {
            let node = &self.nodes[ix];
            let open = node.case.is_none().then(|| {
                let chosen = folds.0.get(&self.key(ix)).copied();
                chosen.unwrap_or(node.status == Status::Failed || self.counts.total() <= MAX_OPEN)
            });
            if open == Some(true) {
                pending.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
            }
            rows.push(Row {
                node: ix,
                depth,
                name: node.name.clone(),
                status: node.status,
                duration: node.duration,
                case: node.case,
                open,
            });
        }
        rows
    }

    /// まとまりの `row` を、開いていれば閉じ、閉じていれば開く。
    pub fn toggle(&self, row: &Row, folds: &mut Folds) {
        if let Some(open) = row.open {
            folds.0.insert(self.key(row.node), !open);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::frameworks::{Case, Kind, Report, Status, TestRef};
    use super::{Counts, Folds, Tree};

    fn case(path: &[&str], status: Status, millis: Option<u64>) -> Case {
        let path: Vec<String> = path.iter().map(|&it| it.to_owned()).collect();
        Case {
            status,
            duration: millis.map(Duration::from_millis),
            message: None,
            at: None,
            test: TestRef {
                file: None,
                path: path.clone(),
                kind: Kind::Qualified,
            },
            path,
        }
    }

    fn shown(tree: &Tree, folds: &Folds) -> Vec<String> {
        let rows = tree.rows(folds).into_iter();
        rows.map(|row| {
            let indent = "  ".repeat(row.depth);
            let time = row.duration.map(|time| format!(" {}", time.as_millis()));
            format!(
                "{indent}{} {:?}{}",
                row.name,
                row.status,
                time.unwrap_or_default()
            )
        })
        .collect()
    }

    #[test]
    fn groups_take_their_state_and_time_from_the_tests_inside() {
        use Status::{Failed, Passed, Skipped};
        let report = Report {
            cases: vec![
                case(&["a", "one"], Passed, Some(2)),
                case(&["a", "b", "two"], Failed, Some(3)),
                case(&["c", "three"], Skipped, None),
                // まとまりと同じ名前のテスト。
                case(&["a", "b"], Passed, None),
            ],
            durations: vec![(vec!["c".into()], Duration::from_millis(9))],
        };
        let tree = Tree::new([(None, &report)]);
        assert_eq!(
            tree.counts,
            Counts {
                passed: 2,
                failed: 1,
                skipped: 1
            }
        );
        let mut folds = Folds::default();
        assert_eq!(
            shown(&tree, &folds),
            [
                "a Failed 5",
                "  one Passed 2",
                "  b Failed 3",
                "    two Failed 3",
                "  b Passed",
                "c Skipped 9",
                "  three Skipped",
            ]
        );
        let row = tree.rows(&folds).remove(0);
        tree.toggle(&row, &mut folds);
        assert_eq!(
            shown(&tree, &folds),
            ["a Failed 5", "c Skipped 9", "  three Skipped"]
        );

        // 動かし直した後も、閉じたまま。道具がいくつもあれば、その名前でまとめる。
        let tree = Tree::new([(None, &report), (None, &report)]);
        assert_eq!(shown(&tree, &folds).len(), 4);
        let tree = Tree::new([(Some("x"), &report), (Some("y"), &report)]);
        assert_eq!(shown(&tree, &folds)[0], "x Failed 14");
        assert_eq!(tree.counts.total(), 8);
    }

    #[test]
    fn only_failures_are_open_when_there_are_many() {
        let mut cases: Vec<_> = (0..300)
            .map(|ix| case(&["many", &ix.to_string()], Status::Passed, None))
            .collect();
        cases.push(case(&["bad", "x"], Status::Failed, None));
        let report = Report {
            cases,
            durations: Vec::new(),
        };
        let tree = Tree::new([(None, &report)]);
        assert_eq!(
            shown(&tree, &Folds::default()),
            ["many Passed", "bad Failed", "  x Failed"]
        );
    }
}

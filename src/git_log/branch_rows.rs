//! ブランチとタグの一覧に並べる行。

use std::cmp::Reverse;

use crate::git::{Ref, RefKind, Snapshot};

/// 一覧の 1 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchRow {
    /// ブランチを離れているときの、今いるコミット。
    Detached { oid: String },
    /// `snapshot.refs()` の `ix` 番目。
    Ref { ix: usize, current: bool },
}

/// `kind` の行を並べる。今いるところを先頭に、ほかは新しくコミットした順に置く。
///
/// `filter` は空白で区切った語で、すべてを名前に含む（大文字・小文字を区別しない）ものだけを残す。
pub fn rows(snapshot: &Snapshot, kind: RefKind, filter: &str) -> Vec<BranchRow> {
    let current = snapshot.head().branch();
    let terms = terms(filter);
    let mut refs: Vec<(usize, &Ref, bool)> = snapshot
        .refs()
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind() == kind && matches(r, &terms))
        .map(|(ix, r)| {
            let is_current = kind == RefKind::LocalBranch && current == Some(r.name());
            (ix, r, is_current)
        })
        .collect();
    refs.sort_by_key(|(_, r, current)| (!current, Reverse(r.timestamp()), r.name()));

    let detached = snapshot
        .head()
        .oid()
        .filter(|_| kind == RefKind::LocalBranch && current.is_none() && terms.is_empty())
        .map(|oid| BranchRow::Detached {
            oid: oid.to_owned(),
        });
    detached
        .into_iter()
        .chain(
            refs.into_iter()
                .map(|(ix, _, current)| BranchRow::Ref { ix, current }),
        )
        .collect()
}

/// `filter` に合う `kind` のブランチかタグの数。
pub fn count(snapshot: &Snapshot, kind: RefKind, filter: &str) -> usize {
    let terms = terms(filter);
    snapshot
        .refs()
        .iter()
        .filter(|r| r.kind() == kind && matches(r, &terms))
        .count()
}

fn terms(filter: &str) -> Vec<String> {
    filter.split_whitespace().map(str::to_lowercase).collect()
}

fn matches(r: &Ref, terms: &[String]) -> bool {
    let name = r.name().to_lowercase();
    terms.iter().all(|term| name.contains(term))
}

/// 名前を、最後の `/` までと残りに分ける（`feature/a` なら `feature/` と `a`）。
pub fn split_name(name: &str) -> (&str, &str) {
    name.split_at(name.rfind('/').map_or(0, |ix| ix + 1))
}

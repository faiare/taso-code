//! スタッシュの一覧。

use super::log::ChangedFile;
use super::{Comparison, Revisions};

/// `stash list -z` の書式。項目を US（0x1f）で区切る。
pub(super) const FORMAT: &str = "--format=%H%x1f%P%x1f%at%x1f%ad%x1f%gs";

/// 1 つのスタッシュ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    oid: String,
    /// 作ったときの HEAD・インデックスと、含めていれば追跡していないファイルのコミット。
    parents: Vec<String>,
    timestamp: i64,
    date: String,
    message: String,
}

impl Stash {
    pub fn oid(&self) -> &str {
        &self.oid
    }

    pub fn timestamp(&self) -> i64 {
        self.timestamp
    }

    pub fn date(&self) -> &str {
        &self.date
    }

    /// `git` の付けた「On ブランチ: 」も含むメッセージ。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 追跡していなかったファイルを入れたコミット。
    pub(super) fn untracked(&self) -> Option<&str> {
        self.parents.get(2).map(String::as_str)
    }
}

/// スタッシュの中身。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StashFiles {
    pub tracked: Vec<Comparison>,
    pub untracked: Vec<Comparison>,
}

impl StashFiles {
    pub(super) fn new(
        stash: &Stash,
        tracked: &[ChangedFile],
        untracked: Option<(&str, &[ChangedFile])>,
    ) -> Self {
        let compare = |oid: &str, parent: Option<&String>, files: &[ChangedFile]| {
            let revisions = Revisions::Commit {
                oid: oid.to_owned(),
                parent: parent.cloned(),
            };
            files
                .iter()
                .map(|file| Comparison::new(revisions.clone(), file.clone()))
                .collect()
        };
        Self {
            tracked: compare(&stash.oid, stash.parents.first(), tracked),
            untracked: untracked.map_or_default(|(oid, files)| compare(oid, None, files)),
        }
    }
}

pub(super) fn parse_stashes(output: &str) -> Vec<Stash> {
    output.split('\0').filter_map(parse_stash).collect()
}

fn parse_stash(record: &str) -> Option<Stash> {
    let mut fields = record.trim_start_matches('\n').splitn(5, '\x1f');
    let oid = fields.next()?.to_owned();
    Some(Stash {
        oid,
        parents: fields
            .next()?
            .split_whitespace()
            .map(str::to_owned)
            .collect(),
        timestamp: fields.next()?.parse().ok()?,
        date: fields.next()?.to_owned(),
        message: fields.next()?.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::parse_stashes;

    #[test]
    fn stashes_are_read_with_the_commit_of_untracked_files() {
        let stashes = parse_stashes(
            "aa\x1f1 2 3\x1f100\x1f2026/01/02 03:04\x1fOn main: 作業中: 1\0\
             bb\x1f1 2\x1f90\x1f2026/01/01 03:04\x1fWIP on main: 1234 Subject\0",
        );

        assert_eq!(stashes.len(), 2);
        assert_eq!(stashes[0].oid(), "aa");
        assert_eq!(stashes[0].message(), "On main: 作業中: 1");
        assert_eq!(stashes[0].untracked(), Some("3"));
        assert_eq!(stashes[1].timestamp(), 90);
        assert_eq!(stashes[1].untracked(), None);
        assert_eq!(parse_stashes(""), []);
    }
}

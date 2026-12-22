//! コミットしていない変更。`git status` の出力から読む。

use super::log::{ChangeKind, ChangedFile};

/// コミットしていない変更。同じファイルが両方に入ることもある。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkingChanges {
    staged: Vec<ChangedFile>,
    unstaged: Vec<ChangedFile>,
}

impl WorkingChanges {
    /// ステージ済みの変更（HEAD とインデックスの違い）。
    pub fn staged(&self) -> &[ChangedFile] {
        &self.staged
    }

    /// ステージしていない変更（インデックスと作業ツリーの違い）。追跡していないファイルと、
    /// 競合しているファイルも入る。
    pub fn unstaged(&self) -> &[ChangedFile] {
        &self.unstaged
    }
}

/// `status --porcelain=v1 -z` の出力を読む。
pub(super) fn parse_status(output: &str) -> WorkingChanges {
    let mut changes = WorkingChanges::default();
    let mut records = output.split('\0');
    while let Some(record) = records.next() {
        // 「XY パス」。X はインデックス、Y は作業ツリーの状態。
        let (Some(codes), Some(path)) = (record.get(..2), record.get(3..)) else {
            continue;
        };
        let (index, worktree) = (codes.as_bytes()[0], codes.as_bytes()[1]);
        // 名前の変更・コピーなら、次に元のパスが続く。
        let old_path = [index, worktree]
            .iter()
            .any(|code| matches!(code, b'R' | b'C'))
            .then(|| records.next().unwrap_or_default().to_owned());
        match codes {
            "!!" => {}
            "??" => changes
                .unstaged
                .push(ChangedFile::new(ChangeKind::Untracked, path, None)),
            "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU" => changes
                .unstaged
                .push(ChangedFile::new(ChangeKind::Unmerged, path, None)),
            _ => {
                for (code, section) in [
                    (index, &mut changes.staged),
                    (worktree, &mut changes.unstaged),
                ] {
                    if code == b' ' {
                        continue;
                    }
                    let kind = ChangeKind::from_code(code);
                    let old_path = old_path.clone().filter(|_| kind.has_old_path());
                    section.push(ChangedFile::new(kind, path, old_path));
                }
            }
        }
    }
    changes
}

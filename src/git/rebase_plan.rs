//! 対話的なリベースの計画。並べ替え・まとめる・メッセージの変更・削除から、結果のコミットの並びと、
//! `git` に渡す手順を作る。

use std::fmt::Write as _;

use super::log::Commit;
use crate::localization::tr;

/// 競合で止まっている間も要る、メッセージを置くディレクトリの名前。`git` のリベースの状態の中に
/// 作るので、終わるか中止すると一緒に消える。
pub(super) const MESSAGES: &str = "taso-code-messages";

/// リベースで、コミットをどうするか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebaseStep {
    Keep,
    /// 1 つ前（古い方）のコミットにまとめ、メッセージも足す。
    Squash,
    /// 1 つ前のコミットにまとめ、メッセージは捨てる。
    Fixup,
    Drop,
}

/// 書き換える範囲のコミット。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseCommit {
    pub commit: Commit,
    pub message: String,
    /// リモートのブランチのどれかに入っているか。
    pub is_published: bool,
}

/// 選んだコミットから HEAD まで。マージコミットは含まない。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseRange {
    /// 今のブランチ。離れていれば `None`。
    pub branch: Option<String>,
    /// いちばん古いコミットの親。履歴の最初のコミットなら `None`。
    pub parent: Option<String>,
    /// 古い順。空にはならない。
    pub commits: Vec<RebaseCommit>,
}

/// 並べ替えの途中の 1 件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftItem {
    /// [`RebaseRange::commits`] での位置。
    source: usize,
    pub step: RebaseStep,
    pub message: String,
}

/// 編集中の計画。
#[derive(Clone, Debug)]
pub struct RebaseDraft {
    range: RebaseRange,
    /// 古い順。
    items: Vec<DraftItem>,
}

/// リベースした後のコミット。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultCommit {
    /// まとめたコミットの、[`RebaseRange::commits`] での位置。先頭のものに、ほかをまとめる。
    pub sources: Vec<usize>,
    pub message: String,
    /// 先頭のコミットのメッセージのままにせず、`message` を書くか。
    writes_message: bool,
    /// コミットがそのまま残り、ハッシュも変わらないか。
    pub is_unchanged: bool,
}

/// 実行できない計画の理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebaseProblem {
    Unchanged,
    /// いちばん古いコミットに、まとめる先がない。
    NothingToMeldInto,
    EmptyMessage,
    /// 履歴のすべてのコミットを消そうとしている。
    NothingLeft,
}

impl RebaseProblem {
    pub fn text(self) -> &'static str {
        match self {
            Self::Unchanged => tr!(
                "まだ何も変えていません。",
                "Nothing has been changed yet.",
                "아직 변경한 내용이 없습니다."
            ),
            Self::NothingToMeldInto => tr!(
                "いちばん下のコミットには、まとめる先がありません。並べ替えるか、「残す」にしてください。",
                "The bottom commit has nothing below it to combine with. Move it, or choose “Keep”.",
                "맨 아래 커밋은 합칠 대상이 없습니다. 순서를 바꾸거나 ‘유지’를 선택하세요."
            ),
            Self::EmptyMessage => tr!(
                "メッセージが空のコミットがあります。",
                "A commit has an empty message.",
                "메시지가 비어 있는 커밋이 있습니다."
            ),
            Self::NothingLeft => tr!(
                "すべてのコミットを削除することはできません。",
                "You can't drop every commit.",
                "모든 커밋을 삭제할 수는 없습니다."
            ),
        }
    }
}

/// `git` に渡すもの。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebasePlan {
    /// 計画したときのブランチ。
    pub(super) branch: Option<String>,
    /// 計画したときの HEAD。動いていたら実行しない。
    pub(super) head: String,
    /// このコミットの上に積み直す。`None` なら、履歴の最初から作り直す。
    pub(super) onto: Option<String>,
    pub(super) todo: String,
    /// 手順の中の番号で読むメッセージ。
    pub(super) messages: Vec<String>,
}

impl RebaseDraft {
    pub fn new(range: RebaseRange) -> Self {
        let items = range
            .commits
            .iter()
            .enumerate()
            .map(|(source, commit)| DraftItem {
                source,
                step: RebaseStep::Keep,
                message: commit.message.clone(),
            })
            .collect();
        Self { range, items }
    }

    /// 並べ替えた後の、古い順の並び。
    pub fn items(&self) -> &[DraftItem] {
        &self.items
    }

    /// `ix` 番目の、元のコミット。
    pub fn commit(&self, ix: usize) -> &RebaseCommit {
        &self.range.commits[self.items[ix].source]
    }

    pub fn is_message_edited(&self, ix: usize) -> bool {
        self.items[ix].message.trim() != self.commit(ix).message.trim()
    }

    pub fn set_step(&mut self, ix: usize, step: RebaseStep) {
        self.items[ix].step = step;
    }

    pub fn set_message(&mut self, ix: usize, message: String) {
        self.items[ix].message = message;
    }

    /// `ix` 番目を、新しい方（`newer`）か古い方へ 1 つ動かし、動いた先を返す。端なら `None`。
    pub fn shift(&mut self, ix: usize, newer: bool) -> Option<usize> {
        let to = if newer { ix + 1 } else { ix.checked_sub(1)? };
        if to >= self.items.len() {
            return None;
        }
        self.items.swap(ix, to);
        Some(to)
    }

    /// リベースした後のコミットの、古い順の並び。まとめる先のないコミットは、単独で残るとみなす。
    pub fn results(&self) -> Vec<ResultCommit> {
        let mut groups: Vec<Vec<&DraftItem>> = Vec::new();
        for item in &self.items {
            match (item.step, groups.last_mut()) {
                (RebaseStep::Drop, _) => {}
                (RebaseStep::Squash | RebaseStep::Fixup, Some(group)) => group.push(item),
                _ => groups.push(vec![item]),
            }
        }
        let mut is_unchanged = true;
        groups
            .into_iter()
            .enumerate()
            .map(|(ix, group)| {
                let (lead, melded) = group.split_first().expect("a group has its lead");
                let original = &self.range.commits[lead.source].message;
                let is_edited = lead.message.trim() != original.trim();
                let writes_message =
                    is_edited || melded.iter().any(|item| item.step == RebaseStep::Squash);
                let message = std::iter::once(lead)
                    .chain(melded.iter().filter(|it| it.step == RebaseStep::Squash))
                    .map(|item| item.message.trim())
                    .filter(|message| !message.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                // 前のコミットが変われば、親が変わるので、後もすべて変わる。
                is_unchanged &= lead.source == ix && melded.is_empty() && !writes_message;
                ResultCommit {
                    sources: group.iter().map(|item| item.source).collect(),
                    message,
                    writes_message,
                    is_unchanged,
                }
            })
            .collect()
    }

    /// 先頭から続く、そのまま残るコミットの数。
    fn unchanged(results: &[ResultCommit]) -> usize {
        results.iter().take_while(|it| it.is_unchanged).count()
    }

    /// プッシュ済みのもののうち、書き換えるか消すコミットの数。
    pub fn rewritten_published(&self) -> usize {
        self.range.commits[Self::unchanged(&self.results())..]
            .iter()
            .filter(|commit| commit.is_published)
            .count()
    }

    /// 実行できるか確かめ、`git` に渡すものを作る。
    pub fn plan(&self) -> Result<RebasePlan, RebaseProblem> {
        let is_melded = |item: &&DraftItem| item.step != RebaseStep::Drop;
        if self
            .items
            .iter()
            .find(is_melded)
            .is_some_and(|item| item.step != RebaseStep::Keep)
        {
            return Err(RebaseProblem::NothingToMeldInto);
        }
        let results = self.results();
        let unchanged = Self::unchanged(&results);
        if unchanged == self.range.commits.len() {
            return Err(RebaseProblem::Unchanged);
        }
        if results
            .iter()
            .any(|it| it.writes_message && it.message.is_empty())
        {
            return Err(RebaseProblem::EmptyMessage);
        }
        let onto = match unchanged.checked_sub(1) {
            Some(last) => Some(self.oid(last).to_owned()),
            None => self.range.parent.clone(),
        };
        if results.is_empty() && onto.is_none() {
            return Err(RebaseProblem::NothingLeft);
        }
        let mut messages = Vec::new();
        let todo = self.todo(&results[unchanged..], &mut messages);
        Ok(RebasePlan {
            branch: self.range.branch.clone(),
            head: self.oid(self.range.commits.len() - 1).to_owned(),
            onto,
            todo,
            messages,
        })
    }

    fn oid(&self, source: usize) -> &str {
        self.range.commits[source].commit.oid()
    }

    /// `git rebase -i` の手順。`exec` の行はシェルが読むので、番号とハッシュのほかは入れない。
    fn todo(&self, results: &[ResultCommit], messages: &mut Vec<String>) -> String {
        if results.is_empty() {
            return "noop\n".to_owned();
        }
        let mut todo = String::new();
        let mut line = |text: std::fmt::Arguments| {
            writeln!(todo, "{text}").expect("writing to a string does not fail");
        };
        for (ix, result) in results.iter().enumerate() {
            let lead = self.oid(result.sources[0]);
            let is_amended = result.writes_message || result.sources.len() > 1;
            if is_amended {
                line(format_args!("label taso-code-{ix}"));
            }
            line(format_args!("pick {lead}"));
            if is_amended {
                // 競合を「違いなし」に解決すると、`git` は続行のときにこのコミットを飛ばす。そのまま
                // 進むと、まとめる先もメッセージを直す先も 1 つ前のコミットになるので、空のコミットを置く。
                line(format_args!(
                    "exec test \"$(git rev-parse HEAD)\" != \
                     \"$(git rev-parse refs/rewritten/taso-code-{ix})\" || \
                     git commit --quiet --no-verify --allow-empty --allow-empty-message \
                     --reuse-message={lead}"
                ));
            }
            let is_melded = result.sources.len() > 1;
            if is_melded {
                line(format_args!("label taso-code-{ix}-lead"));
            }
            // `fixup` は、まとめて違いがなくなると、続けることもできずに止まる。積んでから 1 つにする。
            for source in &result.sources[1..] {
                line(format_args!("pick {}", self.oid(*source)));
            }
            if !is_amended {
                continue;
            }
            let message = if result.writes_message {
                let number = messages.len();
                messages.push(result.message.clone());
                format!(
                    "--cleanup=whitespace \
                     --file=\"$(git rev-parse --git-path rebase-merge/{MESSAGES}/{number})\""
                )
            } else {
                // `git` の `fixup` と同じく、フックは通さない。
                "--no-verify --cleanup=verbatim --no-edit".to_owned()
            };
            let commit = format!("git commit --quiet --amend --allow-empty {message}");
            if is_melded {
                // フックに断られたら、積んだ状態に戻す。ステージに変更が残ると、続けられない。
                line(format_args!("label taso-code-{ix}-tip"));
                line(format_args!(
                    "exec git reset --quiet --soft refs/rewritten/taso-code-{ix}-lead && \
                     {{ {commit} || \
                     {{ git reset --quiet --soft refs/rewritten/taso-code-{ix}-tip; false; }}; }}"
                ));
            } else {
                line(format_args!("exec {commit}"));
            }
        }
        todo
    }
}

/// 手順の中の、コミットを当てる行の数。番人の `exec` などは数えない。
pub(super) fn count_commits(todo: &str) -> usize {
    commands(todo)
        .filter(|command| {
            matches!(
                *command,
                "pick"
                    | "p"
                    | "reword"
                    | "r"
                    | "edit"
                    | "e"
                    | "squash"
                    | "s"
                    | "fixup"
                    | "f"
                    | "merge"
                    | "m"
            )
        })
        .count()
}

/// 最後の行が、前のコミットにまとめるものか。
pub(super) fn ends_with_meld(done: &str) -> bool {
    matches!(commands(done).last(), Some("squash" | "s" | "fixup" | "f"))
}

fn commands(todo: &str) -> impl Iterator<Item = &str> {
    todo.lines()
        .filter_map(|line| line.split_whitespace().next())
}

#[cfg(test)]
pub mod tests {
    use super::super::log::parse_log;
    use super::{
        RebaseCommit, RebaseDraft, RebaseProblem, RebaseRange, RebaseStep, count_commits,
        ends_with_meld,
    };

    /// 古い順に `subjects` の並ぶ範囲。ハッシュは件名と同じ。先頭の `published` 件はプッシュ済み。
    pub fn range(subjects: &[&str], published: usize) -> RebaseRange {
        RebaseRange {
            branch: Some("main".into()),
            parent: Some("base".into()),
            commits: subjects
                .iter()
                .enumerate()
                .map(|(ix, subject)| RebaseCommit {
                    commit: parse_log(&format!(
                        "{subject}\x1fparent\x1fTester\x1f0\x1fdate\x1f{subject}"
                    ))
                    .remove(0),
                    message: format!("{subject}\n\nbody of {subject}\n"),
                    is_published: ix < published,
                })
                .collect(),
        }
    }

    fn draft(published: usize) -> RebaseDraft {
        RebaseDraft::new(range(&["a", "b", "c", "d"], published))
    }

    /// 結果の並び（まとめた元の位置と、変わらないか）。
    fn shape(draft: &RebaseDraft) -> Vec<(Vec<usize>, bool)> {
        draft
            .results()
            .into_iter()
            .map(|it| (it.sources, it.is_unchanged))
            .collect()
    }

    #[test]
    fn moving_a_commit_keeps_the_ones_before_it() {
        let mut draft = draft(3);
        assert_eq!(draft.plan(), Err(RebaseProblem::Unchanged));
        assert_eq!(draft.rewritten_published(), 0);
        assert_eq!(draft.shift(3, true), None);
        assert_eq!(draft.shift(0, false), None);

        assert_eq!(draft.shift(3, false), Some(2));

        assert_eq!(
            shape(&draft),
            [
                (vec![0], true),
                (vec![1], true),
                (vec![3], false),
                (vec![2], false)
            ]
        );
        assert_eq!(draft.rewritten_published(), 1);
        let plan = draft.plan().unwrap();
        assert_eq!(plan.head, "d");
        assert_eq!(plan.onto.as_deref(), Some("b"));
        assert_eq!(plan.todo, "pick d\npick c\n");
        assert_eq!(plan.messages, Vec::<String>::new());
    }

    #[test]
    fn squash_joins_messages_and_fixup_drops_them() {
        let mut draft = draft(0);
        draft.set_step(1, RebaseStep::Squash);
        draft.set_step(2, RebaseStep::Fixup);
        draft.set_message(1, "edited b\n".into());

        let results = draft.results();
        assert_eq!(shape(&draft), [(vec![0, 1, 2], false), (vec![3], false)]);
        assert_eq!(results[0].message, "a\n\nbody of a\n\nedited b");
        let plan = draft.plan().unwrap();
        assert_eq!(plan.onto.as_deref(), Some("base"));
        assert_eq!(plan.messages, ["a\n\nbody of a\n\nedited b"]);
        let commands: Vec<&str> = plan
            .todo
            .lines()
            .map(|line| line.split([';', '"']).next().unwrap().trim_end())
            .collect();
        assert_eq!(
            commands,
            [
                "label taso-code-0",
                "pick a",
                "exec test",
                "label taso-code-0-lead",
                "pick b",
                "pick c",
                "label taso-code-0-tip",
                "exec git reset --quiet --soft refs/rewritten/taso-code-0-lead && { git commit --quiet --amend --allow-empty --cleanup=whitespace --file=",
                "pick d"
            ]
        );
    }

    #[test]
    fn a_fixup_alone_keeps_the_message_of_the_commit() {
        let mut draft = draft(0);
        draft.set_step(1, RebaseStep::Fixup);
        // まとめて捨てるコミットの文は、直してあっても使わない。
        draft.set_message(1, "unused".into());
        let plan = draft.plan().unwrap();
        assert_eq!(plan.messages, Vec::<String>::new());
        assert!(plan.todo.contains("--no-edit"), "{}", plan.todo);
        assert!(!plan.todo.contains("--file"), "{}", plan.todo);
    }

    #[test]
    fn messages_never_reach_the_instructions() {
        let mut draft = draft(0);
        let message = "$(touch x)\nexec rm -rf / `y` \"";
        draft.set_message(2, message.into());
        assert!(draft.is_message_edited(2) && !draft.is_message_edited(1));
        let plan = draft.plan().unwrap();
        assert_eq!(plan.onto.as_deref(), Some("b"));
        assert_eq!(plan.messages, [message]);
        assert!(!plan.todo.contains("touch") && !plan.todo.contains("rm "));
    }

    #[test]
    fn dropping_melds_into_the_next_older_commit_that_is_left() {
        let mut draft = draft(4);
        draft.set_step(1, RebaseStep::Drop);
        draft.set_step(2, RebaseStep::Fixup);
        assert_eq!(shape(&draft), [(vec![0, 2], false), (vec![3], false)]);

        for ix in 1..4 {
            draft.set_step(ix, RebaseStep::Drop);
        }
        // 新しい方を消すだけなら、残りは変わらない。
        assert_eq!(shape(&draft), [(vec![0], true)]);
        assert_eq!(draft.rewritten_published(), 3);
        let plan = draft.plan().unwrap();
        assert_eq!((plan.onto.as_deref(), &*plan.todo), (Some("a"), "noop\n"));
    }

    #[test]
    fn plans_that_cannot_run_are_told_apart() {
        let mut first = draft(0);
        first.set_step(0, RebaseStep::Drop);
        first.set_step(1, RebaseStep::Squash);
        assert_eq!(first.plan(), Err(RebaseProblem::NothingToMeldInto));

        let mut empty = draft(0);
        empty.set_message(1, " \n".into());
        assert_eq!(empty.plan(), Err(RebaseProblem::EmptyMessage));

        let mut range = range(&["a", "b"], 0);
        let mut all = RebaseDraft::new(range.clone());
        range.parent = None;
        let mut root = RebaseDraft::new(range);
        for draft in [&mut all, &mut root] {
            draft.set_step(0, RebaseStep::Drop);
            draft.set_step(1, RebaseStep::Drop);
        }
        assert_eq!(all.plan().unwrap().onto.as_deref(), Some("base"));
        assert_eq!(root.plan(), Err(RebaseProblem::NothingLeft));
    }

    #[test]
    fn only_the_lines_that_apply_a_commit_are_counted() {
        let todo = "label x\npick a\nexec test\nf b\n# comment\n\nexec git\n";
        assert_eq!(count_commits(todo), 2);
        assert!(!ends_with_meld(todo));
        assert!(ends_with_meld("pick a\nfixup b\n"));
    }
}

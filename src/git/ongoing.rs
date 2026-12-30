//! 途中で止まっている操作（マージ・リベース・チェリーピック・リバート）の様子と、その続行・中止。
//!
//! 何の途中かは、`git status` と同じく、`git` が `.git` に置くファイルで見分ける。

use std::fs;
use std::path::Path;

use super::log::ChangeKind;
use super::rebase_plan::{self, MESSAGES};
use super::{Operation, Repository, Result, git_command, run_with_input};
use crate::localization::{tr, tr_format};
use crate::shutdown::Shutdown;

/// 途中で止まることのある操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OngoingKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

/// 途中の操作の様子。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ongoing {
    pub kind: OngoingKind,
    /// 取り込もうとしているコミット。次のコミットに移る前なら `None`。
    pub incoming: Option<String>,
    /// リベースしているブランチ。ブランチを離れてのリベースなら `None`。
    pub branch: Option<String>,
    /// リベース先のコミット。
    pub onto: Option<String>,
    /// リベースの、何個目のコミットかと、その総数。
    pub step: Option<(usize, usize)>,
    /// 新しくコミットしてよいか。競合で止まったリベースでは、元のコミットの作者が失われるので、
    /// コミットせずに続行する。
    pub can_commit: bool,
    /// 直前のコミットを直してよいか。
    pub can_amend: bool,
    /// `git` が用意したメッセージ。コミットすると終わるものにだけある。
    pub message: String,
}

impl OngoingKind {
    fn command(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }

    /// 操作の名前。文の中でも使える。
    pub fn name(self) -> &'static str {
        match self {
            Self::Merge => tr!("マージ", "merge", "병합"),
            Self::Rebase => tr!("リベース", "rebase", "리베이스"),
            Self::CherryPick => tr!("チェリーピック", "cherry-pick", "체리픽"),
            Self::Revert => tr!("リバート", "revert", "되돌리기"),
        }
    }

    pub(super) fn continue_args(self) -> [&'static str; 2] {
        [self.command(), "--continue"]
    }

    pub(super) fn abort_args(self) -> [&'static str; 2] {
        [self.command(), "--abort"]
    }

    pub(super) fn continue_progress(self) -> String {
        let name = self.name();
        tr_format!(
            "{name}を続けています…",
            "Continuing the {name}…",
            "{name} 계속하는 중…"
        )
    }

    pub(super) fn continue_success(self) -> String {
        let name = self.name();
        tr_format!(
            "{name}を終えました",
            "Finished the {name}",
            "{name} 작업을 마쳤습니다"
        )
    }

    pub(super) fn continue_failure(self) -> String {
        let name = self.name();
        tr_format!(
            "{name}を続けられませんでした",
            "Couldn't continue the {name}",
            "{name} 작업을 계속할 수 없습니다"
        )
    }

    pub(super) fn abort_progress(self) -> String {
        let name = self.name();
        tr_format!(
            "{name}を中止しています…",
            "Aborting the {name}…",
            "{name} 중단하는 중…"
        )
    }

    pub(super) fn abort_success(self) -> String {
        let name = self.name();
        tr_format!(
            "{name}を中止し、始める前の状態に戻しました",
            "Aborted the {name} and returned to the state before it",
            "{name} 작업을 중단하고 시작 전 상태로 되돌렸습니다"
        )
    }

    pub(super) fn abort_failure(self) -> String {
        let name = self.name();
        tr_format!(
            "{name}を中止できませんでした",
            "Couldn't abort the {name}",
            "{name} 작업을 중단할 수 없습니다"
        )
    }
}

impl Repository {
    /// 途中で止まっている操作。`git` を呼ぶのは、用意されたメッセージがあるときだけ。
    pub fn ongoing(&self) -> Option<Ongoing> {
        // 作業ツリー専用のものが先にある。
        let mut ongoing = read(self.git_dirs.first()?)?;
        // 競合したファイルの一覧などの、コメントの行を除く。
        if !ongoing.message.is_empty() {
            let mut command = git_command(&self.workdir);
            command.args(["stripspace", "--strip-comments"]);
            let message = run_with_input(&mut command, &ongoing.message).unwrap_or_default();
            message.trim_end().clone_into(&mut ongoing.message);
        }
        Some(ongoing)
    }

    /// 途中の操作を続ける。
    pub(super) fn proceed(
        &self,
        kind: OngoingKind,
        run: impl Fn(&[&str]) -> Result<String>,
    ) -> Result<String> {
        // 自分の側だけを選ぶなどで、コミットするものがなくなると、`--continue` では進めない。違いが
        // ないので、飛ばしても何も失わない。
        let skips = kind != OngoingKind::Merge
            && !self
                .git_dirs
                .first()
                .is_some_and(|dir| dir.join("rebase-merge").is_dir())
            && self.changes().is_ok_and(|changes| {
                !changes.has_conflicts()
                    && changes.staged().is_empty()
                    && changes
                        .ongoing()
                        .is_some_and(|ongoing| ongoing.incoming.is_some())
            });
        if skips {
            run(&[kind.command(), "--skip"])
        } else {
            run(&kind.continue_args())
        }
    }

    /// 途中の操作をやめて、始める前の状態に戻す。
    pub(super) fn abort(
        &self,
        kind: OngoingKind,
        run: impl Fn(&[&str]) -> Result<String>,
        shutdown: &Shutdown,
    ) -> Result<String> {
        // リベースは、変更をすべて捨てて戻る。ほかは、ステージした後にも手を加えたファイルがあると
        // 断るので、先にその手直しを捨てる。
        if kind != OngoingKind::Rebase {
            let changes = self.changes()?;
            let paths: Vec<String> = changes
                .unstaged()
                .iter()
                .filter(|file| !matches!(file.kind(), ChangeKind::Unmerged | ChangeKind::Untracked))
                .filter(|file| changes.staged_file(file.path()).is_some())
                .map(|file| file.path().to_owned())
                .collect();
            if !paths.is_empty() {
                self.perform(&Operation::Discard { paths }, shutdown)?;
            }
        }
        run(&kind.abort_args())
    }
}

/// `git_dir` のファイルから、途中の操作を見分ける。`message` は、コメントを除く前のもの。
fn read(git_dir: &Path) -> Option<Ongoing> {
    let text = |name: &str| {
        let text = fs::read_to_string(git_dir.join(name)).ok()?;
        Some(text.trim().to_owned()).filter(|text| !text.is_empty())
    };
    // マージの相手が複数あれば、1 行に 1 つ並ぶ。
    let commit = |name: &str| Some(text(name)?.lines().next()?.to_owned());
    let heads = ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"].map(commit);
    // これがあれば、次のコミットで取り込みが終わる。
    let is_concluded_by_commit = heads.iter().any(Option::is_some);
    let message = || {
        is_concluded_by_commit
            .then(|| fs::read_to_string(git_dir.join("MERGE_MSG")).ok())
            .flatten()
            .unwrap_or_default()
    };

    // リベースの途中にも、`MERGE_HEAD` などができることがある。
    let rebase = ["rebase-merge", "rebase-apply"]
        .into_iter()
        // `git am` も `rebase-apply` を使うが、続け方が違う。
        .find(|dir| {
            git_dir.join(dir).is_dir()
                && (*dir == "rebase-merge" || git_dir.join(dir).join("rebasing").exists())
        });
    if let Some(dir) = rebase {
        let state = |name: &str| text(&format!("{dir}/{name}"));
        let count = |name: &str| state(name)?.parse().ok();
        let done = state("done").unwrap_or_default();
        // コミットを直すために、利用者が止めさせた所。まとめる途中の競合にも、同じファイルができる。
        let is_editing = state("amend").is_some() && !rebase_plan::ends_with_meld(&done);
        let is_stopped_by_conflict =
            !is_editing && (dir == "rebase-apply" || state("stopped-sha").is_some());
        // アプリが組み立てたリベースは、競合のほかは、メッセージをフックに断られたときにだけ止まる。
        // そこで足したコミットには、別のコミットのメッセージが付いてしまう。
        let has_plan = git_dir.join(dir).join(MESSAGES).is_dir();
        let must_continue = is_stopped_by_conflict || has_plan;
        // 手順にはコミットを当てないものも混じるので、`git` の数えた数は使わない。
        let step = if dir == "rebase-merge" {
            let done = rebase_plan::count_commits(&done);
            let left = state("git-rebase-todo").unwrap_or_default();
            Some((done, done + rebase_plan::count_commits(&left)))
        } else {
            count("next").zip(count("last"))
        };
        return Some(Ongoing {
            kind: OngoingKind::Rebase,
            incoming: commit("REBASE_HEAD"),
            branch: state("head-name")
                .and_then(|name| name.strip_prefix("refs/heads/").map(str::to_owned)),
            onto: state("onto"),
            step,
            can_commit: !must_continue,
            can_amend: !must_continue && !is_concluded_by_commit,
            message: message(),
        });
    }

    let [merge, cherry_pick, revert] = heads;
    let (kind, incoming) = if merge.is_some() {
        (OngoingKind::Merge, merge)
    } else if cherry_pick.is_some() {
        (OngoingKind::CherryPick, cherry_pick)
    } else if revert.is_some() {
        (OngoingKind::Revert, revert)
    } else {
        // 並べたコミットの 1 つを利用者がコミットして、次に移る前。
        let todo = text("sequencer/todo")?;
        let kind = match todo.split_whitespace().next()? {
            "pick" => OngoingKind::CherryPick,
            "revert" => OngoingKind::Revert,
            _ => return None,
        };
        (kind, None)
    };
    Some(Ongoing {
        kind,
        incoming,
        branch: None,
        onto: None,
        step: None,
        can_commit: true,
        can_amend: !is_concluded_by_commit,
        message: message(),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Ongoing, OngoingKind};
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{Operation, Repository};

    fn head(dir: &Path) -> String {
        git(dir, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn status(dir: &Path) -> String {
        git(dir, &["status", "--porcelain"])
    }

    fn read(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap()
    }

    fn resolve(dir: &Path, text: &str) {
        fs::write(dir.join("README.md"), text).unwrap();
        git(dir, &["add", "README.md"]);
    }

    /// `topic` に 2 件、`main` に 1 件の、互いに競合するコミットがあり、`main` にいるリポジトリ。
    fn diverged() -> (tempfile::TempDir, Repository) {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "topic"]);
        commit(dir.path(), "README.md", "First on topic");
        commit(dir.path(), "README.md", "Second on topic");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "README.md", "On main");
        let repo = Repository::discover(dir.path()).unwrap();
        (dir, repo)
    }

    fn start(repo: &Repository, operation: &Operation) -> Ongoing {
        assert_eq!(repo.ongoing(), None);
        repo.run_operation(operation).unwrap_err();
        repo.ongoing().expect("an ongoing operation")
    }

    fn merge() -> Operation {
        Operation::Merge {
            rev: "topic".into(),
        }
    }

    #[test]
    fn a_merge_continues_with_its_message_and_aborts_to_where_it_started() {
        let (dir, repo) = diverged();
        let before = head(dir.path());
        let topic = git(dir.path(), &["rev-parse", "topic"]).trim().to_owned();

        let ongoing = start(&repo, &merge());
        assert_eq!(ongoing.kind, OngoingKind::Merge);
        assert_eq!(ongoing.incoming, Some(topic));
        assert_eq!(ongoing.message, "Merge branch 'topic'");
        assert!(ongoing.can_commit && !ongoing.can_amend);
        repo.run_operation(&Operation::Abort(OngoingKind::Merge))
            .unwrap();
        assert_eq!(
            (head(dir.path()), status(dir.path())),
            (before, String::new())
        );
        assert_eq!(repo.ongoing(), None);

        repo.run_operation(&merge()).unwrap_err();
        // 解決するまでは続けられない。
        repo.run_operation(&Operation::Continue(OngoingKind::Merge))
            .unwrap_err();
        resolve(dir.path(), "resolved\n");
        repo.run_operation(&Operation::Continue(OngoingKind::Merge))
            .unwrap();
        assert_eq!(repo.ongoing(), None);
        assert_eq!(
            git(dir.path(), &["log", "-1", "--format=%B"]).trim(),
            "Merge branch 'topic'"
        );
    }

    #[test]
    fn aborting_discards_edits_after_staging_but_keeps_unrelated_changes() {
        let (dir, repo) = diverged();
        commit(dir.path(), "other.txt", "Other");
        fs::write(dir.path().join("other.txt"), "work\n").unwrap();
        let before = read(dir.path(), "README.md");
        repo.run_operation(&merge()).unwrap_err();
        resolve(dir.path(), "resolved\n");
        fs::write(dir.path().join("README.md"), "edited again\n").unwrap();

        repo.run_operation(&Operation::Abort(OngoingKind::Merge))
            .unwrap();

        assert_eq!(read(dir.path(), "README.md"), before);
        assert_eq!(status(dir.path()), " M other.txt\n");
    }

    #[test]
    fn a_rebase_tells_its_steps_and_stops_at_each_conflict() {
        let (dir, repo) = diverged();
        let main = head(dir.path());
        git(dir.path(), &["switch", "-q", "topic"]);
        let topic = head(dir.path());
        let rebase = Operation::Rebase {
            onto: "main".into(),
        };

        let ongoing = start(&repo, &rebase);
        assert_eq!(ongoing.kind, OngoingKind::Rebase);
        assert_eq!(ongoing.branch.as_deref(), Some("topic"));
        assert_eq!(ongoing.onto, Some(main));
        assert_eq!(ongoing.step, Some((1, 2)));
        // HEAD はリベース先のコミットなので、直させない。
        assert!(!ongoing.can_commit && !ongoing.can_amend);
        repo.run_operation(&Operation::Abort(OngoingKind::Rebase))
            .unwrap();
        assert_eq!(
            (head(dir.path()), status(dir.path())),
            (topic, String::new())
        );
        assert_eq!(repo.current_branch().as_deref(), Some("topic"));

        repo.run_operation(&rebase).unwrap_err();
        resolve(dir.path(), "one\n");
        repo.run_operation(&Operation::Continue(OngoingKind::Rebase))
            .unwrap_err();
        assert_eq!(repo.ongoing().unwrap().step, Some((2, 2)));
        assert!(repo.changes().unwrap().has_conflicts());
        resolve(dir.path(), "two\n");
        repo.run_operation(&Operation::Continue(OngoingKind::Rebase))
            .unwrap();
        // `REBASE_HEAD` は、終わった後も残る。
        assert_eq!(repo.ongoing(), None);
        assert_eq!(
            git(dir.path(), &["log", "-3", "--format=%s"]),
            "Second on topic\nFirst on topic\nOn main\n"
        );
    }

    #[test]
    fn a_rebase_stopped_for_editing_lets_the_commit_be_amended() {
        let (dir, repo) = diverged();
        git(dir.path(), &["switch", "-q", "topic"]);
        let edit = "sequence.editor=perl -pi -e 's/^pick/edit/ if $. == 1'";
        git(dir.path(), &["-c", edit, "rebase", "-q", "-i", "topic~2"]);

        let ongoing = repo.ongoing().unwrap();
        assert!(ongoing.can_commit && ongoing.can_amend);
        assert_eq!(ongoing.step, Some((1, 2)));
        repo.run_operation(&Operation::Continue(OngoingKind::Rebase))
            .unwrap();
        assert_eq!(repo.ongoing(), None);
    }

    #[test]
    fn a_conflict_while_melding_is_not_a_stop_for_editing() {
        let (dir, repo) = diverged();
        git(dir.path(), &["switch", "-q", "topic"]);
        commit(dir.path(), "README.md", "Third on topic");
        // 2 件目を消し、3 件目を 1 件目にまとめる。
        let editor = "perl -ni -e 's/^pick/fixup/ if $. == 3; print if $. != 2'";
        let stopped = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["rebase", "-q", "-i", "topic~3"])
            .env("GIT_SEQUENCE_EDITOR", editor)
            .output()
            .unwrap();
        assert!(!stopped.status.success());

        let ongoing = repo.ongoing().unwrap();
        assert!(!ongoing.can_commit && !ongoing.can_amend);
        assert_eq!(ongoing.step, Some((2, 2)));
    }

    #[test]
    fn a_rebase_by_applying_patches_is_told_from_applying_mail() {
        let (dir, repo) = diverged();
        git(dir.path(), &["switch", "-q", "topic"]);
        git(dir.path(), &["config", "rebase.backend", "apply"]);
        let rebase = Operation::Rebase {
            onto: "main".into(),
        };
        let ongoing = start(&repo, &rebase);
        assert_eq!(ongoing.kind, OngoingKind::Rebase);
        assert_eq!(ongoing.branch.as_deref(), Some("topic"));
        assert_eq!(ongoing.step, Some((1, 2)));

        // リベース先と同じ中身にしても、次へ進む。
        git(dir.path(), &["checkout", "-q", "--ours", "README.md"]);
        git(dir.path(), &["add", "README.md"]);
        repo.run_operation(&Operation::Continue(OngoingKind::Rebase))
            .unwrap_err();
        assert_eq!(repo.ongoing().unwrap().step, Some((2, 2)));

        fs::remove_file(dir.path().join(".git/rebase-apply/rebasing")).unwrap();
        assert_eq!(repo.ongoing(), None);
    }

    #[test]
    fn a_cherry_pick_and_a_revert_continue_even_when_nothing_is_left_to_commit() {
        let (dir, repo) = diverged();
        let before = head(dir.path());
        for (operation, kind) in [
            (
                Operation::CherryPick {
                    rev: "topic".into(),
                },
                OngoingKind::CherryPick,
            ),
            (
                Operation::Revert {
                    rev: "topic".into(),
                },
                OngoingKind::Revert,
            ),
        ] {
            assert_eq!(start(&repo, &operation).kind, kind);
            repo.run_operation(&Operation::Abort(kind)).unwrap();
            assert_eq!(head(dir.path()), before);
            assert_eq!(status(dir.path()), "");

            start(&repo, &operation);
            git(dir.path(), &["checkout", "-q", "--ours", "README.md"]);
            git(dir.path(), &["add", "README.md"]);
            repo.run_operation(&Operation::Continue(kind)).unwrap();
            assert_eq!(head(dir.path()), before);
            assert_eq!(repo.ongoing(), None);
        }

        let pick = Operation::CherryPick {
            rev: "topic".into(),
        };
        start(&repo, &pick);
        resolve(dir.path(), "picked\n");
        repo.run_operation(&Operation::Continue(OngoingKind::CherryPick))
            .unwrap();
        assert_eq!(
            git(dir.path(), &["log", "-1", "--format=%B"]).trim(),
            "Second on topic"
        );
    }

    #[test]
    fn several_picks_stay_ongoing_after_one_is_committed() {
        let (dir, repo) = diverged();
        let picked = std::process::Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["cherry-pick", "topic~1", "topic"])
            .output()
            .unwrap();
        assert!(!picked.status.success());
        resolve(dir.path(), "one\n");
        git(dir.path(), &["commit", "-q", "-m", "By hand"]);

        let ongoing = repo.ongoing().unwrap();
        assert_eq!(ongoing.kind, OngoingKind::CherryPick);
        assert_eq!(ongoing.incoming, None);
        assert!(ongoing.can_commit && ongoing.can_amend);
        // 次のコミットへ進む。
        repo.run_operation(&Operation::Continue(OngoingKind::CherryPick))
            .unwrap_err();
        assert!(repo.ongoing().unwrap().incoming.is_some());
    }
}

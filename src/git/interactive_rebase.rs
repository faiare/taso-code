//! 対話的なリベースの、範囲の読み取りと実行。
//!
//! 手順は `GIT_SEQUENCE_EDITOR` で渡す。メッセージは、手順の中の `git commit --file` がファイルから
//! 読む。ファイルはリベースの状態のディレクトリに写すので、競合で止まった後は、アプリを起動し直しても、
//! 端末から続けても効く。

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use super::log::{self, ChangeKind};
use super::rebase_plan::{MESSAGES, RebaseCommit, RebasePlan, RebaseRange};
use super::{DATE_FORMAT, GitError, Repository, Result, git_command, run_change};
use crate::localization::{tr, tr_format};
use crate::shutdown::Shutdown;

/// 一度に書き換えるコミットの数の上限。
const LIMIT: usize = 1_000;

/// 手順とメッセージを、`git` に渡すまで置くディレクトリの名前（`.git` の中）。
const HANDOFF: &str = "taso-code-rebase";

/// [`HANDOFF`] の場所を、`git` の起動するシェルに伝える環境変数。
const HANDOFF_VARIABLE: &str = "TASO_CODE_REBASE";

/// `git` の用意した手順のファイル（`$1`）を、こちらのものに替える。`git` は、この文の後に
/// ファイルのパスを付けてシェルに読ませる。
fn sequence_editor() -> String {
    format!(
        "taso_code() {{ cp -R \"${HANDOFF_VARIABLE}/{MESSAGES}\" \"${{1%/*}}/{MESSAGES}\" && \
         cp \"${HANDOFF_VARIABLE}/todo\" \"$1\"; }}; taso_code"
    )
}

impl Repository {
    /// コミット `oid` から HEAD までを、書き換えるために読む。書き換えられなければ、理由を返す。
    pub fn rebase_range(&self, oid: &str) -> Result<RebaseRange> {
        self.refuse_busy_worktree()?;
        if self
            .run_allowing_failure(["merge-base", "--is-ancestor", oid, "HEAD"])
            .is_none()
        {
            return Err(GitError::new(tr!(
                "選んだコミットは、現在のブランチに入っていません。",
                "The selected commit isn't on the current branch.",
                "선택한 커밋이 현재 브랜치에 없습니다."
            )));
        }
        let parents = format!("{oid}^@");
        let count = format!("--max-count={}", LIMIT + 1);
        let output = self.run([
            "log",
            "--topo-order",
            "-z",
            &count,
            log::MESSAGE_FORMAT,
            DATE_FORMAT,
            "HEAD",
            "--not",
            &parents,
            "--",
        ])?;
        let mut commits = log::parse_messages(&output);
        if commits.iter().any(|(commit, _)| commit.is_merge()) {
            return Err(GitError::new(tr!(
                "選んだコミットから先にマージコミットがあるため、対話的にリベースできません。\
                 マージより新しいコミットを選んでください。",
                "Can't rebase interactively because there is a merge commit in the range. \
                 Select a commit newer than the merge.",
                "선택한 커밋 이후에 병합 커밋이 있어 대화형 리베이스를 할 수 없습니다. \
                 병합보다 새로운 커밋을 선택하세요."
            )));
        }
        if commits.len() > LIMIT {
            return Err(GitError::new(tr_format!(
                "コミットが多すぎます（上限 {LIMIT} 件）。もっと新しいコミットを選んでください。",
                "There are too many commits (limit: {LIMIT}). Select a newer commit.",
                "커밋이 너무 많습니다(최대 {LIMIT}개). 더 새로운 커밋을 선택하세요."
            )));
        }
        commits.reverse();
        let parent = commits
            .first()
            .and_then(|(commit, _)| commit.parents().first().cloned());
        // 浅いクローンの端のコミットは、親がないように見える。作り直すと、履歴が切れる。
        if parent.is_none() && self.run(["rev-parse", "--is-shallow-repository"])?.trim() == "true"
        {
            return Err(GitError::new(tr!(
                "浅いクローンのいちばん古いコミットは書き換えられません。もっと新しいコミットを選んでください。",
                "The oldest commit of a shallow clone can't be rewritten. Select a newer commit.",
                "얕은 복제의 가장 오래된 커밋은 다시 쓸 수 없습니다. 더 새로운 커밋을 선택하세요."
            )));
        }
        let unpublished = self.run(["rev-list", "HEAD", "--not", &parents, "--remotes", "--"])?;
        let unpublished: HashSet<&str> = unpublished.lines().collect();
        Ok(RebaseRange {
            branch: self.current_branch(),
            parent,
            commits: commits
                .into_iter()
                .map(|(commit, message)| RebaseCommit {
                    is_published: !unpublished.contains(commit.oid()),
                    commit,
                    message,
                })
                .collect(),
        })
    }

    /// 途中の操作か、コミットしていない変更があれば断る。
    fn refuse_busy_worktree(&self) -> Result<()> {
        let changes = self.changes()?;
        if let Some(ongoing) = changes.ongoing() {
            let name = ongoing.kind.name();
            return Err(GitError::new(tr_format!(
                "{name}の途中です。続けて終えるか、中止してから行ってください。",
                "A {name} is in progress. Finish or abort it first.",
                "{name} 진행 중입니다. 먼저 완료하거나 중단하세요."
            )));
        }
        let is_changed = !changes.staged().is_empty()
            || changes
                .unstaged()
                .iter()
                .any(|file| file.kind() != ChangeKind::Untracked);
        if is_changed {
            return Err(GitError::new(tr!(
                "コミットしていない変更があります。コミットするかスタッシュしてから行ってください。",
                "You have uncommitted changes. Commit or stash them first.",
                "커밋하지 않은 변경 사항이 있습니다. 먼저 커밋하거나 스태시하세요."
            )));
        }
        Ok(())
    }

    /// `plan` のとおりに、今のブランチを書き換える。
    pub(super) fn rebase_interactively(
        &self,
        plan: &RebasePlan,
        shutdown: &Shutdown,
    ) -> Result<String> {
        self.refuse_busy_worktree()?;
        // 計画にないコミットは、手順から抜けて失われる。
        let head = self.head()?;
        if head.oid() != Some(&plan.head) || head.branch() != plan.branch.as_deref() {
            return Err(GitError::new(tr!(
                "ブランチが動いています。もう一度、コミットを選び直してください。",
                "The branch has moved. Select the commit again.",
                "브랜치가 변경되었습니다. 커밋을 다시 선택하세요."
            )));
        }
        let git_dir = self.git_dirs.first().ok_or_else(|| {
            GitError::new(tr!(
                "リポジトリの .git が見つかりません",
                "Couldn't find the repository's .git directory",
                "저장소의 .git을 찾을 수 없습니다"
            ))
        })?;
        let handoff = git_dir.join(HANDOFF);
        write_handoff(&handoff, plan).map_err(|error| {
            GitError::new(tr_format!(
                "リベースの手順を書けません: {error}",
                "Couldn't write the rebase instructions: {error}",
                "리베이스 절차를 쓸 수 없습니다: {error}"
            ))
        })?;
        let result = run_change(
            git_command(&self.workdir)
                // 手順を書き換える利用者の設定と、消したコミットの警告で止まる設定を打ち消す。
                .args(["-c", "rebase.updateRefs=false"])
                .args(["-c", "rebase.autoSquash=false"])
                .args(["-c", "rebase.rebaseMerges=false"])
                .args(["-c", "rebase.missingCommitsCheck=ignore"])
                .args(["rebase", "--interactive", "--quiet", "--no-autostash"])
                // 並べ替えで空になったコミットを飛ばすと、続く手順の相手が変わる。
                .arg("--empty=keep")
                // フックがメッセージの変更を断ったら、続けるときにもう一度行う。
                .arg("--reschedule-failed-exec")
                .arg(plan.onto.as_deref().unwrap_or("--root"))
                .env("GIT_SEQUENCE_EDITOR", sequence_editor())
                .env(HANDOFF_VARIABLE, &handoff),
            None,
            shutdown,
        );
        // 始まっていれば、もう写してある。
        fs::remove_dir_all(&handoff).ok();
        result
    }
}

fn write_handoff(dir: &Path, plan: &RebasePlan) -> io::Result<()> {
    // 前に途中で終わったときの残り。
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let messages = dir.join(MESSAGES);
    fs::create_dir_all(&messages)?;
    for (number, message) in plan.messages.iter().enumerate() {
        fs::write(messages.join(number.to_string()), message)?;
    }
    fs::write(dir.join("todo"), &plan.todo)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use crate::git::rebase_plan::{RebaseDraft, RebaseStep};
    use crate::git::test_repo::{commit, git, init};
    use crate::git::{OngoingKind, Operation, Repository, Result};

    /// `names` のファイルを、1 つずつ足すコミットの並ぶリポジトリ。
    fn linear(names: &[&str]) -> (tempfile::TempDir, Repository) {
        let dir = init();
        for name in names {
            commit(dir.path(), name, &format!("Add {name}"));
        }
        let repo = Repository::discover(dir.path()).unwrap();
        (dir, repo)
    }

    fn oid(dir: &Path, rev: &str) -> String {
        git(dir, &["rev-parse", rev]).trim().to_owned()
    }

    /// 件名の、新しい順の並び。
    fn subjects(dir: &Path) -> Vec<String> {
        let output = git(dir, &["log", "--format=%s"]);
        output.lines().map(str::to_owned).collect()
    }

    fn message(dir: &Path, rev: &str) -> String {
        git(dir, &["log", "-1", "--format=%B", rev])
            .trim_end()
            .to_owned()
    }

    fn draft(repo: &Repository, from: &str) -> RebaseDraft {
        let from = oid(repo.workdir(), from);
        RebaseDraft::new(repo.rebase_range(&from).unwrap())
    }

    fn run(repo: &Repository, draft: &RebaseDraft) -> Result<String> {
        repo.run_operation(&Operation::InteractiveRebase(draft.plan().unwrap()))
    }

    fn assert_clean(repo: &Repository) {
        let dir = repo.workdir();
        assert_eq!(git(dir, &["status", "--porcelain"]), "");
        assert_eq!(repo.ongoing(), None);
        assert_eq!(repo.current_branch().as_deref(), Some("main"));
        assert!(!dir.join(".git/taso-code-rebase").exists());
        assert!(!dir.join(".git/rebase-merge").exists());
        assert_eq!(git(dir, &["for-each-ref", "refs/rewritten"]), "");
    }

    #[test]
    fn commits_are_reordered_melded_reworded_and_dropped_at_once() {
        let (dir, repo) = linear(&["a", "b", "c", "d", "e"]);
        let dir = dir.path();
        let kept = oid(dir, "HEAD~4");
        let mut draft = draft(&repo, "HEAD~4");
        // a / c + b（まとめる）/ e（メッセージを変える）/ d（消す）
        draft.shift(2, false);
        draft.set_step(2, RebaseStep::Squash);
        draft.shift(4, false);
        let text = "# Not a comment\n\n$(touch pwned) `x` \"quoted\" 'single'\n日本語";
        draft.set_message(3, text.into());
        draft.set_step(4, RebaseStep::Drop);

        run(&repo, &draft).unwrap();

        assert_eq!(
            subjects(dir),
            ["# Not a comment", "Add c", "Add a", "Initial commit"]
        );
        assert_eq!(oid(dir, "HEAD~2"), kept);
        assert_eq!(message(dir, "HEAD"), text);
        assert_eq!(message(dir, "HEAD~1"), "Add c\n\nAdd b");
        let files = git(dir, &["ls-tree", "--name-only", "HEAD"]);
        assert_eq!(files, "README.md\na\nb\nc\ne\n");
        assert!(!dir.join("pwned").exists());
        assert_clean(&repo);
    }

    #[test]
    fn a_fixup_keeps_only_the_first_message_and_the_author() {
        let (dir, repo) = linear(&["a"]);
        let dir = dir.path();
        fs::write(dir.join("b"), "b\n").unwrap();
        git(dir, &["add", "b"]);
        let author = "--author=Someone <someone@example.com>";
        git(dir, &["commit", "-q", author, "-m", "Add b"]);
        commit(dir, "c", "Fix b");
        let mut draft = draft(&repo, "HEAD~1");
        draft.set_step(1, RebaseStep::Fixup);

        run(&repo, &draft).unwrap();

        assert_eq!(subjects(dir), ["Add b", "Add a", "Initial commit"]);
        assert_eq!(git(dir, &["log", "-1", "--format=%an"]), "Someone\n");
        assert_eq!(fs::read_to_string(dir.join("c")).unwrap(), "Fix b\n");
        assert_clean(&repo);
    }

    #[test]
    fn the_first_commit_of_the_history_can_be_rewritten() {
        let (dir, repo) = linear(&["a", "b"]);
        let dir = dir.path();
        let mut draft = draft(&repo, "HEAD~2");
        draft.set_message(0, "Begin".into());
        draft.set_step(1, RebaseStep::Fixup);
        run(&repo, &draft).unwrap();
        assert_eq!(subjects(dir), ["Add b", "Begin"]);
        assert_eq!(
            git(dir, &["rev-list", "--max-parents=0", "--count", "HEAD"]),
            "1\n"
        );
        assert_clean(&repo);
    }

    #[test]
    fn dropping_the_newest_commits_leaves_the_others_as_they_are() {
        let (dir, repo) = linear(&["a", "b"]);
        let kept = oid(dir.path(), "HEAD~1");
        let mut draft = draft(&repo, "HEAD~1");
        draft.set_step(1, RebaseStep::Drop);
        run(&repo, &draft).unwrap();
        assert_eq!(oid(dir.path(), "HEAD"), kept);
        assert!(!dir.path().join("b").exists());
        assert_clean(&repo);
    }

    #[test]
    fn melding_a_commit_with_its_undoing_leaves_an_empty_commit() {
        let (dir, repo) = linear(&["a", "b"]);
        let dir = dir.path();
        git(dir, &["revert", "--no-edit", "HEAD"]);
        commit(dir, "c", "Add c");
        let mut draft = draft(&repo, "HEAD~2");
        draft.set_step(1, RebaseStep::Squash);
        draft.set_message(1, "and undo".into());
        run(&repo, &draft).unwrap();
        assert_eq!(subjects(dir), ["Add c", "Add b", "Add a", "Initial commit"]);
        assert_eq!(message(dir, "HEAD~1"), "Add b\n\nand undo");
        assert_clean(&repo);
    }

    /// `README.md` の同じ所を続けて変えるコミットの並ぶリポジトリ。並べ替えると競合する。
    fn conflicting() -> (tempfile::TempDir, Repository) {
        let dir = init();
        for name in ["one", "two", "three"] {
            commit(dir.path(), "README.md", name);
        }
        let repo = Repository::discover(dir.path()).unwrap();
        (dir, repo)
    }

    fn resolve(dir: &Path, text: &str) {
        fs::write(dir.join("README.md"), text).unwrap();
        git(dir, &["add", "README.md"]);
    }

    /// 続ける。アプリを起動し直したときと同じく、リポジトリを探すところから行う。
    fn proceed(dir: &Path) -> Result<String> {
        Repository::discover(dir)
            .unwrap()
            .run_operation(&Operation::Continue(OngoingKind::Rebase))
    }

    #[test]
    fn a_conflict_can_be_continued_to_the_planned_messages() {
        let (dir, repo) = conflicting();
        let dir = dir.path();
        let mut draft = draft(&repo, "HEAD~2");
        // two（変える）/ one / three
        draft.shift(1, false);
        draft.set_message(0, "Reworded two".into());
        run(&repo, &draft).unwrap_err();
        let ongoing = repo.ongoing().unwrap();
        assert_eq!(ongoing.step, Some((1, 3)));
        assert!(!ongoing.can_commit && !ongoing.can_amend);

        resolve(dir, "Initial commit\ntwo\n");
        proceed(dir).unwrap_err();
        assert_eq!(repo.ongoing().unwrap().step, Some((2, 3)));
        resolve(dir, "Initial commit\none\ntwo\n");
        proceed(dir).unwrap();

        assert_eq!(
            subjects(dir),
            ["three", "one", "Reworded two", "Initial commit"]
        );
        assert_clean(&repo);
    }

    #[test]
    fn a_conflict_while_melding_is_continued_into_the_same_commit() {
        let (dir, repo) = conflicting();
        let dir = dir.path();
        let mut draft = draft(&repo, "HEAD~2");
        // one + three（まとめる）/ two
        draft.shift(2, false);
        draft.set_step(1, RebaseStep::Squash);
        run(&repo, &draft).unwrap_err();
        let ongoing = repo.ongoing().unwrap();
        assert_eq!(ongoing.step, Some((2, 3)));
        // ここでコミットすると、まとめずに別のコミットになる。
        assert!(!ongoing.can_commit && !ongoing.can_amend);

        resolve(dir, "Initial commit\none\nthree\n");
        proceed(dir).unwrap_err();
        resolve(dir, "Initial commit\none\ntwo\nthree\n");
        proceed(dir).unwrap();

        assert_eq!(subjects(dir), ["two", "one", "Initial commit"]);
        assert_eq!(message(dir, "HEAD~1"), "one\n\nthree");
        assert_clean(&repo);
    }

    #[test]
    fn a_conflict_resolved_to_nothing_does_not_touch_the_commit_before_it() {
        let (dir, repo) = conflicting();
        let dir = dir.path();
        let first = oid(dir, "HEAD~3");
        let mut draft = draft(&repo, "HEAD~2");
        // two（変える）+ three（まとめて捨てる）/ one（消す）
        draft.shift(1, false);
        draft.shift(1, true);
        draft.set_message(0, "Reworded two".into());
        draft.set_step(1, RebaseStep::Fixup);
        draft.set_step(2, RebaseStep::Drop);
        run(&repo, &draft).unwrap_err();
        resolve(dir, "Initial commit\n");
        // 次の three も競合する。
        proceed(dir).unwrap_err();
        resolve(dir, "Initial commit\nthree\n");
        proceed(dir).unwrap();

        assert_eq!(subjects(dir), ["Reworded two", "Initial commit"]);
        assert_eq!(oid(dir, "HEAD~1"), first);
        assert_clean(&repo);
    }

    #[test]
    fn aborting_returns_to_where_it_started() {
        let (dir, repo) = conflicting();
        let dir = dir.path();
        let before = oid(dir, "HEAD");
        fs::write(dir.join("untracked"), "mine\n").unwrap();
        let mut draft = draft(&repo, "HEAD~2");
        draft.shift(2, false);
        draft.set_message(1, "Reworded".into());
        run(&repo, &draft).unwrap_err();
        resolve(dir, "half done\n");

        repo.run_operation(&Operation::Abort(OngoingKind::Rebase))
            .unwrap();

        assert_eq!(oid(dir, "HEAD"), before);
        assert_eq!(fs::read_to_string(dir.join("untracked")).unwrap(), "mine\n");
        fs::remove_file(dir.join("untracked")).unwrap();
        assert_clean(&repo);
    }

    #[test]
    fn a_message_refused_by_a_hook_is_tried_again() {
        let (dir, repo) = linear(&["a", "b", "c"]);
        let dir = dir.path();
        git(dir, &["config", "core.hooksPath", ".git/hooks"]);
        let hook = dir.join(".git/hooks/commit-msg");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\necho 'Refused by the hook' >&2\nexit 1\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        let mut draft = draft(&repo, "HEAD~2");
        draft.set_message(0, "Reworded a".into());
        draft.set_step(1, RebaseStep::Squash);

        let error = run(&repo, &draft).unwrap_err().to_string();
        assert!(error.contains("Refused by the hook"), "{error}");
        let ongoing = repo.ongoing().unwrap();
        // ここで足したコミットには、別のコミットのメッセージが付いてしまう。
        assert!(!ongoing.can_commit && !ongoing.can_amend);

        proceed(dir).unwrap_err();
        assert!(repo.ongoing().is_some());
        fs::remove_file(&hook).unwrap();
        proceed(dir).unwrap();
        assert_eq!(subjects(dir), ["Add c", "Reworded a", "Initial commit"]);
        assert_eq!(message(dir, "HEAD~1"), "Reworded a\n\nAdd b");
        assert_clean(&repo);
    }

    #[test]
    fn the_settings_of_the_user_do_not_change_the_instructions() {
        let (dir, repo) = linear(&["a", "b", "c"]);
        let dir = dir.path();
        for (key, value) in [
            ("rebase.updateRefs", "true"),
            ("rebase.autoSquash", "true"),
            ("rebase.rebaseMerges", "true"),
            ("rebase.missingCommitsCheck", "error"),
            ("rebase.backend", "apply"),
            ("rebase.autoStash", "true"),
            ("sequence.editor", "false"),
            ("commit.cleanup", "strip"),
        ] {
            git(dir, &["config", key, value]);
        }
        git(dir, &["branch", "other", "HEAD~1"]);
        let other = oid(dir, "other");
        let mut draft = draft(&repo, "HEAD~2");
        draft.set_step(0, RebaseStep::Drop);
        draft.set_message(1, "#1 b".into());
        run(&repo, &draft).unwrap();
        assert_eq!(subjects(dir), ["Add c", "#1 b", "Initial commit"]);
        assert_eq!(oid(dir, "other"), other);
        assert_clean(&repo);
    }

    #[test]
    fn a_linked_worktree_with_an_awkward_path_is_rewritten_too() {
        let (dir, _) = linear(&["a", "b"]);
        let outside = tempfile::tempdir().unwrap();
        let path = outside.path().join("it's \"$HOME\" 木");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "linked",
                path.to_str().unwrap(),
            ],
        );
        let repo = Repository::discover(&path).unwrap();
        let mut draft = draft(&repo, "HEAD~1");
        draft.set_step(1, RebaseStep::Squash);
        run(&repo, &draft).unwrap();
        assert_eq!(message(&path, "HEAD"), "Add a\n\nAdd b");
        assert_eq!(subjects(dir.path())[0], "Add b");
    }

    #[test]
    fn ranges_that_cannot_be_rewritten_tell_why() {
        let (dir, repo) = linear(&["a"]);
        let dir = dir.path();
        git(dir, &["switch", "-q", "-c", "topic"]);
        commit(dir, "t", "On topic");
        let topic = oid(dir, "HEAD");
        git(dir, &["switch", "-q", "main"]);
        let reason = |oid: &str| repo.rebase_range(oid).unwrap_err().to_string();
        assert!(reason(&topic).contains("現在のブランチに入っていません"));

        commit(dir, "b", "Add b");
        git(dir, &["merge", "-q", "--no-edit", "topic"]);
        commit(dir, "c", "Add c");
        let merge = oid(dir, "HEAD~1");
        assert!(reason(&merge).contains("マージコミットがある"));
        assert!(reason(&topic).contains("マージコミットがある"));
        let after = repo.rebase_range(&oid(dir, "HEAD")).unwrap();
        assert_eq!(after.commits.len(), 1);
        assert_eq!(after.parent, Some(merge));

        fs::write(dir.join("c"), "changed\n").unwrap();
        assert!(reason(&oid(dir, "HEAD")).contains("コミットしていない変更"));
    }

    #[test]
    fn the_oldest_commit_of_a_shallow_clone_is_refused() {
        let (dir, _) = linear(&["a", "b"]);
        let clone = tempfile::tempdir().unwrap();
        let url = format!("file://{}", dir.path().display());
        git(clone.path(), &["clone", "-q", "--depth=2", &url, "."]);
        let repo = Repository::discover(clone.path()).unwrap();
        assert!(repo.rebase_range(&oid(clone.path(), "HEAD")).is_ok());
        let error = repo.rebase_range(&oid(clone.path(), "HEAD~1")).unwrap_err();
        assert!(error.to_string().contains("浅いクローン"));
    }

    #[test]
    fn pushed_commits_are_told_from_the_ones_only_here() {
        let (dir, repo) = linear(&["a", "b", "c"]);
        let dir = dir.path();
        git(dir, &["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
        let range = repo.rebase_range(&oid(dir, "HEAD~2")).unwrap();
        let published: Vec<bool> = range.commits.iter().map(|it| it.is_published).collect();
        assert_eq!(published, [true, true, false]);
    }

    #[test]
    fn nothing_runs_when_the_branch_or_the_files_changed_after_planning() {
        let (dir, repo) = linear(&["a", "b"]);
        let dir = dir.path();
        let mut draft = draft(&repo, "HEAD~1");
        draft.shift(0, true);
        fs::write(dir.join("a"), "work\n").unwrap();
        let error = run(&repo, &draft).unwrap_err().to_string();
        assert!(error.contains("コミットしていない変更"), "{error}");
        assert_eq!(fs::read_to_string(dir.join("a")).unwrap(), "work\n");

        git(dir, &["commit", "-qam", "Newer"]);
        let newer = oid(dir, "HEAD");
        let error = run(&repo, &draft).unwrap_err().to_string();
        assert!(error.contains("ブランチが動いています"), "{error}");
        assert_eq!(oid(dir, "HEAD"), newer);

        // 同じコミットを指す、別のブランチに切り替えた。
        let mut draft = self::draft(&repo, "HEAD~1");
        draft.shift(0, true);
        git(dir, &["switch", "-q", "-c", "topic"]);
        let error = run(&repo, &draft).unwrap_err().to_string();
        assert!(error.contains("ブランチが動いています"), "{error}");
        git(dir, &["switch", "-q", "main"]);
        assert_clean(&repo);
    }
}

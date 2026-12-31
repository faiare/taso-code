//! Git のリポジトリを読み書きする。
//!
//! ライブラリ（libgit2・gitoxide）を埋め込まず、利用者の `git` コマンドを呼ぶ。
//! バイナリと起動時間を増やさずに済み、SSH・認証ヘルパー・`~/.gitconfig` の設定も
//! 利用者がターミナルで使うときと同じように効く。
//!
//! どの関数も子プロセスの終わりを待つので、UI のスレッドではなくバックグラウンドで呼ぶ。

mod blame;
mod comparison;
pub mod conflict;
mod content;
mod github;
pub mod graph;
mod grep;
mod interactive_rebase;
mod line_patch;
mod log;
mod ongoing;
mod operation;
mod partial_stage;
mod path_filter;
pub mod rebase_plan;
mod refs;
mod rollback;
mod stash;
mod status;
mod tree_status;
mod worktree;

use std::ffi::OsStr;
use std::fmt;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::child_process::{self, Overdue};
use crate::localization::{tr, tr_format};
use crate::shutdown::Shutdown;

pub use blame::Blame;
pub use comparison::{Comparison, Revisions};
pub use github::GithubRemote;
pub use grep::{
    GrepCancel, GrepError, GrepFile, GrepLine, GrepQuery, GrepResult, GrepSource, grep,
};
pub use line_patch::PickedLines;
pub use log::{
    ChangeKind, ChangedFile, Commit, CommitDetails, HistoryTarget, PathHistory, compact_age,
    relative_time,
};
pub use ongoing::{Ongoing, OngoingKind};
pub use operation::{Operation, ResetMode, short_rev};
pub use partial_stage::{PartialStage, no_picked_change, patch_fingerprint, stageable_blocks};
pub use path_filter::PathFilter;
pub use rebase_plan::RebaseRange;
pub use refs::{Head, LogScope, Ref, RefKind};
pub use rollback::{Rollback, rollback};
pub use stash::{Stash, StashFiles};
pub use status::WorkingChanges;
pub use tree_status::{PathStatus, Stage, TreeStatus, compose};
pub use worktree::Worktree;

/// 一覧に出す日時の書式。利用者の地域の時刻で出す。
const DATE_FORMAT: &str = "--date=format-local:%Y/%m/%d %H:%M";

/// 比較を表示できるパッチの大きさの上限。
const MAX_PATCH_BYTES: usize = 16 * 1024 * 1024;

/// `git` が失敗したときの知らせ。`git` が標準エラーに書いた文をそのまま持つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitError(String);

impl GitError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GitError {}

pub type Result<T> = std::result::Result<T, GitError>;

/// マージされていないので、強制しなければ消せないローカルブランチ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnmergedBranch {
    pub name: String,
    /// ほかのブランチとタグのどれからもたどれず、消すと失われるコミットの数。
    pub lost_commits: usize,
}

/// ある時点のリポジトリの様子。ブランチ・タグ、ログ、コミットしていない変更をまとめて読む。
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    head: Head,
    refs: Vec<Ref>,
    remotes: Vec<String>,
    /// `remotes` のうち、GitHub にあるもの。
    github_remotes: Vec<github::GithubRemote>,
    /// `commits` に並べた範囲。
    scope: LogScope,
    commits: Vec<Commit>,
    /// `commits` が読む上限に達して、まだ古いコミットがありうるか。
    truncated: bool,
    changes: WorkingChanges,
}

impl Snapshot {
    pub fn head(&self) -> &Head {
        &self.head
    }

    pub fn refs(&self) -> &[Ref] {
        &self.refs
    }

    pub fn remotes(&self) -> &[String] {
        &self.remotes
    }

    pub fn scope(&self) -> &LogScope {
        &self.scope
    }

    pub fn commits(&self) -> &[Commit] {
        &self.commits
    }

    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// コミットしていない変更。
    pub fn changes(&self) -> &WorkingChanges {
        &self.changes
    }

    pub fn set_changes(&mut self, changes: WorkingChanges) {
        self.changes = changes;
    }

    /// ファイルツリーに出す、パスごとの状態。
    pub fn tree_status(&self) -> TreeStatus {
        TreeStatus::new(&self.changes)
    }

    /// 名前が `name` のローカルブランチ。
    pub fn local_branch(&self, name: &str) -> Option<&Ref> {
        self.refs
            .iter()
            .find(|r| r.kind() == RefKind::LocalBranch && r.name() == name)
    }

    /// 上流のないブランチをプッシュする先。`origin` があればそれ、なければ最初のリモート。
    pub fn default_remote(&self) -> Option<&str> {
        self.remotes
            .iter()
            .find(|remote| *remote == "origin")
            .or_else(|| self.remotes.first())
            .map(String::as_str)
    }
}

/// 先のブランチにまだない、元のブランチの変更。GitHub がプルリクエストに含めるものと同じ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchDifference {
    /// 2 つのブランチが分かれたコミット。
    pub merge_base: String,
    pub commits: usize,
    /// コミットが 1 つだけなら、その件名。
    pub subject: Option<String>,
    pub files: Vec<ChangedFile>,
}

/// 作業ツリーを持つ Git のリポジトリ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    workdir: PathBuf,
    /// 開いたディレクトリ。作業ツリーの最上位か、その中。
    root: PathBuf,
    /// 作業ツリーの最上位から見た `root`。最上位なら空、そうでなければ `/` で終わる。
    prefix: String,
    /// `git` がリポジトリの状態を書くディレクトリ（`.git`）。`git worktree` で作った作業ツリーなら、
    /// その専用のものと、共有のものの 2 つ。
    git_dirs: Vec<PathBuf>,
}

/// ファイルの変更を受けて、読み直すべき範囲。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reload {
    /// コミットしていない変更だけ。
    Changes,
    /// ブランチ・ログも含めたすべて。
    All,
}

impl Repository {
    /// `dir` を含むリポジトリを探す。リポジトリの中でない、または `git` がなければ `None`。
    pub fn discover(dir: &Path) -> Option<Self> {
        let output = git_command(dir)
            .args([
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--show-prefix",
                "--absolute-git-dir",
                "--git-common-dir",
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let output = String::from_utf8(output.stdout).ok()?;
        let mut lines = output.split('\n');
        let workdir = PathBuf::from(lines.next()?);
        let prefix = lines.next()?.to_owned();
        // `git` はシンボリックリンクを解決したパスを出すので、`dir` の中なら `dir` の形に戻す。
        let real = dir.canonicalize().ok()?;
        let mut git_dirs: Vec<PathBuf> = lines
            .take(2)
            .map(|path| {
                Path::new(path)
                    .strip_prefix(&real)
                    .map_or_else(|_| PathBuf::from(path), |relative| dir.join(relative))
            })
            .collect();
        git_dirs.dedup();
        Some(Self {
            workdir,
            root: dir.to_path_buf(),
            prefix,
            git_dirs,
        })
    }

    /// 開いたディレクトリの外にあって、別に見張らないと変化に気づけない `.git`。
    pub fn outside_git_dir(&self) -> Option<&Path> {
        // 作業ツリー専用のものは、共有のものの中にある。
        self.git_dirs
            .last()
            .map(PathBuf::as_path)
            .filter(|dir| !dir.starts_with(&self.root))
    }

    /// 開いたディレクトリの中の `path` の、リポジトリの最上位からの相対パス。
    pub fn repo_path(&self, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(&self.root).ok()?;
        let path = format!("{}{}", self.prefix, relative.to_string_lossy());
        Some(path.trim_end_matches('/').to_owned())
    }

    /// リポジトリの最上位からの相対パス `path` の、ファイルシステムでのパス。開いたディレクトリの
    /// 中なら、[`repo_path`](Self::repo_path) に渡した形に戻す。
    pub fn full_path(&self, path: &str) -> PathBuf {
        path.strip_prefix(&self.prefix)
            .map_or_else(|| self.workdir.join(path), |inside| self.root.join(inside))
    }

    /// `path` が変わったときに読み直すべき範囲。何にも影響しなければ `None`。
    pub fn reload_for(&self, path: &Path, status: &TreeStatus) -> Option<Reload> {
        if let Some(inside) = self
            .git_dirs
            .iter()
            .find_map(|dir| path.strip_prefix(dir).ok())
        {
            return reload_for_git_file(inside);
        }
        let path = self.repo_path(path)?;
        (!status.is_ignored(&path)).then_some(Reload::Changes)
    }

    /// コミットしていない変更と、無視しているパスを読む。
    pub fn changes(&self) -> Result<WorkingChanges> {
        let mut changes = status::parse_status(&self.run([
            // 読むだけなので、ほかの `git` の邪魔になるロックを取らない。
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            // 無視しているディレクトリは、中を見ずに 1 件で出る。
            "--ignored=matching",
            "--find-renames",
        ])?);
        changes.set_ongoing(self.ongoing());
        Ok(changes)
    }

    /// スタッシュを、新しい順に読む。
    pub fn stashes(&self) -> Result<Vec<Stash>> {
        self.run(["stash", "list", "-z", stash::FORMAT, DATE_FORMAT])
            .map(|output| stash::parse_stashes(&output))
    }

    /// `stash` に入っているファイル。
    pub fn stash_files(&self, stash: &Stash) -> Result<StashFiles> {
        let tracked = self.commit_details(stash.oid())?;
        let untracked = stash
            .untracked()
            .map(|oid| self.commit_details(oid))
            .transpose()?;
        Ok(StashFiles::new(
            stash,
            tracked.changes(),
            untracked
                .as_ref()
                .map(|details| (details.oid(), details.changes())),
        ))
    }

    /// コミット `oid` が、リモートのブランチのどれかに入っているか。
    pub fn is_published(&self, oid: &str) -> bool {
        self.run_allowing_failure([
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            &format!("--contains={oid}"),
            "refs/remotes",
        ])
        .is_some_and(|refs| !refs.trim().is_empty())
    }

    /// 開いたディレクトリの中の、無視していないファイル（まだ追跡していないものも含む）。
    /// 開いたディレクトリからの相対パスで返す。消したばかりのファイルも含みうる。
    pub fn files(&self) -> Result<Vec<String>> {
        // 名前に `*` などがあっても、パターンとして読ませない。
        let mut args = vec![
            "--literal-pathspecs",
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ];
        if !self.prefix.is_empty() {
            args.extend(["--", &self.prefix]);
        }
        let output = self.run(args)?;
        let mut files: Vec<String> = output
            .split_terminator('\0')
            .filter_map(|path| path.strip_prefix(&self.prefix))
            .map(str::to_owned)
            .collect();
        // 衝突しているファイルは、版の数だけ出る。
        files.sort_unstable();
        files.dedup();
        Ok(files)
    }

    /// すべてのブランチとタグのログを読む [`snapshot_of`](Self::snapshot_of)。
    #[cfg(test)]
    pub fn snapshot(&self, log_limit: usize) -> Result<Snapshot> {
        self.snapshot_of(&LogScope::All, log_limit)
    }

    /// HEAD・ブランチ・タグ・リモートと、`scope` のうち新しい方から `log_limit` 件のコミットを
    /// 読む。`scope` のブランチかタグがなくなっていれば、すべてを読む。
    pub fn snapshot_of(&self, scope: &LogScope, log_limit: usize) -> Result<Snapshot> {
        let head = self.head()?;
        let refs = refs::parse_refs(&self.run([
            "for-each-ref",
            refs::FORMAT,
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ])?);
        let (remotes, github_remotes) = github::parse_remotes(&self.run(["remote", "-v"])?);
        let scope = if scope.exists_in(&refs) {
            scope.clone()
        } else {
            LogScope::All
        };
        // コミットがまだなければ、読むログもない。
        let mut commits = if head.oid().is_none() && (refs.is_empty() || scope == LogScope::Head) {
            Vec::new()
        } else {
            // 1 件多く読んで、上限の先にまだあるかを知る。
            let count = format!("--max-count={}", log_limit + 1);
            let mut args = vec!["log".to_owned()];
            args.extend(scope.revisions());
            args.extend(
                ["--date-order", "-z", &count, log::FORMAT, DATE_FORMAT].map(str::to_owned),
            );
            // リビジョンを、同じ名前のファイルと取り違えない。
            args.push("--".to_owned());
            log::parse_log(&self.run(args)?)
        };
        let truncated = commits.len() > log_limit;
        commits.truncate(log_limit);
        let changes = self.changes()?;
        Ok(Snapshot {
            head,
            refs,
            remotes,
            github_remotes,
            scope,
            commits,
            truncated,
            changes,
        })
    }

    /// いまいるブランチの名前。ブランチを離れているか、読めなければ `None`。
    pub fn current_branch(&self) -> Option<String> {
        self.head().ok()?.branch().map(str::to_owned)
    }

    fn head(&self) -> Result<Head> {
        let oid = self
            .run_allowing_failure(["rev-parse", "--verify", "-q", "HEAD"])
            .map(|oid| oid.trim().to_owned());
        let branch = self
            // `--short` は、同じ名前のタグがあると `heads/` を付けて出す。
            .run_allowing_failure(["symbolic-ref", "-q", "HEAD"])
            .map(|name| {
                let name = name.trim();
                name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
            });
        Ok(match (branch, oid) {
            (Some(name), oid) => Head::Branch { name, oid },
            (None, Some(oid)) => Head::Detached { oid },
            (None, None) => {
                return Err(GitError::new(tr!(
                    "HEAD を読めません",
                    "Couldn't read HEAD",
                    "HEAD를 읽을 수 없습니다"
                )));
            }
        })
    }

    /// コミット `oid` のメッセージと、最初の親から変わったファイル。
    pub fn commit_details(&self, oid: &str) -> Result<CommitDetails> {
        let header = self.run(["show", "-s", "-z", log::DETAILS_FORMAT, DATE_FORMAT, oid])?;
        let mut details = log::parse_details(&header).ok_or_else(|| {
            GitError::new(tr_format!(
                "コミット {oid} を読めません",
                "Couldn't read commit {oid}",
                "커밋 {oid}을(를) 읽을 수 없습니다"
            ))
        })?;
        let changes = match details.parents().first() {
            Some(parent) => self.run([
                "diff-tree",
                "-r",
                "-z",
                "-M",
                "--name-status",
                "--no-commit-id",
                parent,
                oid,
            ])?,
            None => self.run([
                "diff-tree",
                "-r",
                "-z",
                "-M",
                "--name-status",
                "--no-commit-id",
                "--root",
                oid,
            ])?,
        };
        details.set_changes(log::parse_name_status(&changes));
        Ok(details)
    }

    /// コミット `base` から分かれた後に、コミット `head` までで変わったもの。
    pub fn branch_difference(&self, base: &str, head: &str) -> Result<BranchDifference> {
        let merge_base = self
            .run_allowing_failure(["merge-base", base, head])
            .map(|oid| oid.trim().to_owned())
            .ok_or_else(|| {
                GitError::new(tr!(
                    "2 つのブランチに共通のコミットがありません",
                    "The two branches have no commit in common",
                    "두 브랜치에 공통된 커밋이 없습니다"
                ))
            })?;
        let range = format!("{base}..{head}");
        let commits = self
            .run(["rev-list", "--count", &range, "--"])?
            .trim()
            .parse()
            .unwrap_or(0);
        let subject = if commits == 1 {
            let subject = self.run(["log", "--format=%s", &range, "--"])?;
            Some(subject.trim().to_owned())
        } else {
            None
        };
        let files = log::parse_name_status(&self.run([
            "diff-tree",
            "-r",
            "-z",
            "-M",
            "--name-status",
            "--no-commit-id",
            &merge_base,
            head,
        ])?);
        Ok(BranchDifference {
            merge_base,
            commits,
            subject,
            files,
        })
    }

    /// 今のブランチで `target` を変えたコミットを、新しい方から `limit` 件読む。ファイルなら、
    /// 名前を変える前までさかのぼる。
    pub fn path_history(&self, target: &HistoryTarget, limit: usize) -> Result<PathHistory> {
        // コミットがまだなければ、読む履歴もない。
        if self.head()?.oid().is_none() {
            return Ok(PathHistory::default());
        }
        // 1 件多く読んで、上限の先にまだあるかを知る。
        let count = format!("--max-count={}", limit + 1);
        let mut args = vec![
            // パスに含まれる `*` などを、パターンとして読ませない。
            "--literal-pathspecs",
            "log",
            "-z",
            "--name-status",
            "--no-ext-diff",
            "--diff-merges=first-parent",
            // 利用者が `log.showRoot` を切っていても、最初のコミットの変更を出す。
            "--root",
            &count,
            log::HISTORY_FORMAT,
            DATE_FORMAT,
        ];
        // `--follow` は、1 つのファイルにしか使えない。
        if !target.is_dir() {
            args.push("--follow");
        }
        args.extend(["HEAD", "--", target.path()]);
        Ok(PathHistory::parse(&self.run(args)?, limit))
    }

    /// 作業ツリーの `path` の各行を、最後に変えたコミット。
    pub fn blame(&self, path: &str) -> Result<Blame> {
        // 中身を変換する設定（`textconv`）が効くと、行がずれる。
        let args = ["blame", "--no-textconv", "--porcelain", "--", path];
        Ok(Blame::parse(&self.run(args)?))
    }

    /// このリポジトリの作業ツリー。
    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        let args = ["worktree", "list", "--porcelain", "-z"];
        Ok(worktree::parse(&self.run(args)?))
    }

    /// 作業ツリーの最上位。
    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    /// `comparison` のパッチ。違いがなければ空。
    pub fn patch(&self, comparison: &Comparison) -> Result<String> {
        self.patch_bytes(comparison)
            .map(|patch| String::from_utf8_lossy(&patch).into_owned())
    }

    /// [`Self::patch`] の、`git` が出したままのもの。中身は UTF-8 とは限らない。
    fn patch_bytes(&self, comparison: &Comparison) -> Result<Vec<u8>> {
        let file = comparison.file();
        // 追跡していないものには、入れ子のリポジトリやディレクトリへのリンクもある。
        // `git diff --no-index` はディレクトリとファイルを比べられない。
        if file.kind() == ChangeKind::Untracked && self.workdir.join(file.path()).is_dir() {
            return Err(GitError::new(tr!(
                "ディレクトリの中身は比較できません",
                "The contents of a directory can't be compared",
                "디렉터리의 내용은 비교할 수 없습니다"
            )));
        }
        let mut child = git_command(&self.workdir)
            .args(comparison.args())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| cannot_run(&error))?;
        // 上限を超えたら読むのをやめる。巨大なファイルを丸ごとメモリに載せない。
        let mut patch = Vec::new();
        let read = child.stdout.take().map_or(Ok(0), |stdout| {
            stdout
                .take(MAX_PATCH_BYTES as u64 + 1)
                .read_to_end(&mut patch)
        });
        if read.is_err() || patch.len() > MAX_PATCH_BYTES {
            child.kill().ok();
            child.wait().ok();
            return Err(if let Err(error) = read {
                cannot_run(&error)
            } else {
                let limit = MAX_PATCH_BYTES / 1024 / 1024;
                GitError::new(tr_format!(
                    "ファイルが大きすぎるため、比較を表示できません（上限 {limit} MB）",
                    "The file is too large to show a diff (limit: {limit} MB)",
                    "파일이 너무 커서 차이를 표시할 수 없습니다(최대 {limit}MB)"
                ))
            });
        }
        let output = child
            .wait_with_output()
            .map_err(|error| cannot_run(&error))?;
        // `--no-index` は、違いがあると 1 で終わる。
        if !output.status.success() && (output.status.code() != Some(1) || patch.is_empty()) {
            return Err(failure(&output));
        }
        Ok(patch)
    }

    /// 操作を実行する。成功したら `git` の出力を返す。アプリの終了は、`shutdown` で少し待たせる。
    pub fn perform(&self, operation: &Operation, shutdown: &Shutdown) -> Result<String> {
        let run_with = |args: Vec<String>, input: Option<&[u8]>| {
            run_change(git_command(&self.workdir).args(args), input, shutdown)
        };
        let run = |args| run_with(args, operation.input().map(str::as_bytes));
        let run_args = |args: &[&str]| run(args.iter().map(ToString::to_string).collect());
        match operation {
            Operation::Stage { paths } => {
                self.refuse_markers(paths)?;
                run(operation.args())
            }
            Operation::Continue(kind) => self.proceed(*kind, run_args),
            Operation::Abort(kind) => self.abort(*kind, run_args, shutdown),
            Operation::TakeSide {
                path,
                side,
                fingerprint,
            } => self.take_side(path, *side, *fingerprint, run_args),
            // メッセージは直す前のコミットのものなので、ほかのコミットに付けない。
            Operation::Commit {
                amend: Some(oid), ..
            } if self.head()?.oid() != Some(oid) => Err(GitError::new(tr!(
                "直前のコミットが変わっています。もう一度、直すコミットを確かめてください。",
                "The last commit has changed. Check the commit to amend again.",
                "마지막 커밋이 변경되었습니다. 수정할 커밋을 다시 확인하세요."
            ))),
            Operation::StashPush { .. } => {
                let before = self.stash_top();
                let output = run(operation.args())?;
                // 移すものがないとき、`git` は成功で終わる。
                if self.stash_top() == before {
                    return Err(GitError::new(tr!(
                        "スタッシュする変更がありません",
                        "There are no changes to stash",
                        "스태시할 변경 사항이 없습니다"
                    )));
                }
                Ok(output)
            }
            Operation::StashPop { oid } => {
                self.stash_name(oid)?;
                run(operation.args())?;
                let drop = Operation::StashDrop { oid: oid.clone() };
                self.perform(&drop, shutdown)
            }
            Operation::StashApply { oid } => {
                self.stash_name(oid)?;
                run(operation.args())
            }
            Operation::StashDrop { oid } => {
                let mut args = operation.args();
                args.push(self.stash_name(oid)?);
                run(args)
            }
            Operation::InteractiveRebase(plan) => self.rebase_interactively(plan, shutdown),
            Operation::StageLines(part) => {
                run_with(operation.args(), Some(&self.partial_patch(part)?))
            }
            _ => run(operation.args()),
        }
    }

    /// いちばん新しいスタッシュのコミット。
    fn stash_top(&self) -> Option<String> {
        self.run_allowing_failure(["rev-parse", "--verify", "-q", "refs/stash"])
    }

    /// スタッシュ `oid` の、今の番号での名前（`stash@{0}`）。
    fn stash_name(&self, oid: &str) -> Result<String> {
        self.stashes()?
            .iter()
            .position(|stash| stash.oid() == oid)
            .map(|ix| format!("stash@{{{ix}}}"))
            .ok_or_else(|| {
                GitError::new(tr!(
                    "このスタッシュはもうありません",
                    "This stash no longer exists",
                    "이 스태시는 더 이상 없습니다"
                ))
            })
    }

    #[cfg(test)]
    pub fn run_operation(&self, operation: &Operation) -> Result<String> {
        self.perform(operation, &Shutdown::default())
    }

    /// ローカルブランチ `name` がマージされていなければ、消すと失われるものを調べる。
    ///
    /// `git` の文は利用者の言語で変わるので読まず、`git branch -d` と同じ相手（上流。なければ
    /// HEAD）と比べる。チェックアウト中のブランチは強制しても消せないので `None`。
    pub fn unmerged_branch(&self, name: &str) -> Option<UnmergedBranch> {
        let branch = format!("refs/heads/{name}");
        let output = self
            .run([
                "for-each-ref",
                "--format=%(worktreepath)%00%(upstream)",
                &branch,
            ])
            .ok()?;
        let (worktree, upstream) = output.trim_end_matches('\n').split_once('\0')?;
        if !worktree.is_empty() {
            return None;
        }
        let exists = |rev: &str| {
            self.run_allowing_failure(["rev-parse", "--verify", "-q", &format!("{rev}^{{commit}}")])
                .is_some()
        };
        let base = [upstream, "HEAD"]
            .into_iter()
            .find(|rev| !rev.is_empty() && exists(rev));
        if let Some(base) = base
            && self.count_commits(&[&branch, "--not", base])? == 0
        {
            return None;
        }
        let exclude = format!("--exclude={name}");
        let lost_commits = self.count_commits(&[
            &branch,
            "--not",
            &exclude,
            "--branches",
            "--remotes",
            "--tags",
        ])?;
        Some(UnmergedBranch {
            name: name.to_owned(),
            lost_commits,
        })
    }

    fn count_commits(&self, revisions: &[&str]) -> Option<usize> {
        let args = ["rev-list", "--count"].iter().chain(revisions);
        self.run_allowing_failure(args)?.trim().parse().ok()
    }

    /// `path`（最上位からの相対パス）を無視するよう、最上位の `.gitignore` に書き足す。
    pub fn ignore(&self, path: &str, is_dir: bool) -> Result<()> {
        // `git` はディレクトリへのリンクをファイルとして扱うので、`/` を付けると一致しない。
        let is_dir = is_dir && !self.workdir.join(path).is_symlink();
        // 名前の形も、`git` が比べる形に揃える。
        let pattern = ignore_pattern(&tree_status::compose(path), is_dir).ok_or_else(|| {
            GitError::new(tr!(
                "改行を含む名前は .gitignore に書けません",
                "A name with a line break can't be written to .gitignore",
                "줄바꿈이 포함된 이름은 .gitignore에 쓸 수 없습니다"
            ))
        })?;
        let file = self.workdir.join(".gitignore");
        let failed = |error: std::io::Error| GitError::new(error.to_string());
        let current = match std::fs::read(&file) {
            Ok(current) => current,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(failed(error)),
        };
        // 最後の行が改行で終わっていなければ、その行につながらないようにする。
        let separator = match current.last() {
            None | Some(b'\n') => "",
            Some(_) => "\n",
        };
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .and_then(|mut file| file.write_all(format!("{separator}{pattern}\n").as_bytes()))
            .map_err(failed)
    }

    /// `git` を実行して標準出力を返す。失敗したら標準エラーの文をエラーにする。
    fn run<I, S>(&self, args: I) -> Result<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        run(git_command(&self.workdir).args(args))
    }

    /// 失敗しうる問い合わせ（HEAD がない、など）。失敗したら `None`。
    fn run_allowing_failure<I, S>(&self, args: I) -> Option<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.run(args).ok()
    }
}

/// `path` だけに一致する `.gitignore` の行。書けない名前なら `None`。
fn ignore_pattern(path: &str, is_dir: bool) -> Option<String> {
    if path.contains(['\n', '\r']) {
        return None;
    }
    let mut pattern = String::from("/");
    for character in path.chars() {
        // 末尾の空白は読み飛ばされ、ほかはパターンとして読まれる。
        if matches!(character, '*' | '?' | '[' | '\\' | ' ') {
            pattern.push('\\');
        }
        pattern.push(character);
    }
    if is_dir {
        pattern.push('/');
    }
    Some(pattern)
}

/// `.git` の中の `path` が変わったときに読み直すべき範囲。オブジェクトやロックのように、
/// 書かれるたびに読み直しても得るもののないファイルは `None`。
fn reload_for_git_file(path: &Path) -> Option<Reload> {
    if path
        .extension()
        .is_some_and(|extension| extension == "lock")
    {
        return None;
    }
    let first = path.components().next()?.as_os_str().to_str()?;
    match first {
        "HEAD" | "packed-refs" | "refs" | "reftable" | "config" => Some(Reload::All),
        // いちばん新しいもののほかのスタッシュを消すと、これだけが変わる。
        "logs" if path.ends_with("refs/stash") => Some(Reload::All),
        "index" | "info" | "MERGE_HEAD" | "CHERRY_PICK_HEAD" | "REVERT_HEAD" | "rebase-merge"
        | "rebase-apply" | "sequencer" => Some(Reload::Changes),
        _ => None,
    }
}

/// `url` のリポジトリを `dest` にクローンする。`dest` はまだないか、空のディレクトリ。
/// アプリの終了は、`shutdown` で少し待たせる。
pub fn clone(url: &str, dest: &Path, shutdown: &Shutdown) -> Result<()> {
    let parent = dest.parent().ok_or_else(|| {
        GitError::new(tr!(
            "クローン先のディレクトリが正しくありません",
            "The directory to clone into is not valid",
            "복제할 디렉터리가 올바르지 않습니다"
        ))
    })?;
    // `--` の後に置くので、`-` で始まる URL もオプションとしては読まれない。
    run_change(
        git_command(parent).args(["clone", "--"]).arg(url).arg(dest),
        None,
        shutdown,
    )
    .map(drop)
}

/// URL の末尾からリポジトリの名前を取る（`https://host/a/b.git` なら `b`）。
pub fn repository_name(url: &str) -> Option<&str> {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':', '\\']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty() && name != "." && name != "..").then_some(name)
}

fn git_command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        // 端末で認証情報を尋ねて止まらないようにする（認証ヘルパーは使える）。
        .env("GIT_TERMINAL_PROMPT", "0")
        // マージやリバートでエディタを開かせない。
        .env("GIT_EDITOR", "true")
        // 色やページャーの設定に出力を左右させない。
        .args(["-c", "color.ui=never", "-c", "core.quotePath=false"])
        .env("GIT_PAGER", "cat")
        .stdin(Stdio::null());
    command
}

fn run(command: &mut Command) -> Result<String> {
    finished(&command.output().map_err(|error| cannot_run(&error))?)
}

/// ファイルやリポジトリを変える `git` を実行する。
///
/// アプリが先に終わると、`git` は出力先を失い、作業ツリーを書き換えている途中でも止まりうる。
/// 終了を待たせ、長引いたら、`git` が起動したフックや `ssh` ごと SIGTERM で止める。
fn run_change(command: &mut Command, input: Option<&[u8]>, shutdown: &Shutdown) -> Result<String> {
    command
        // 端末がなければ `ssh` は画面のダイアログで尋ねる。いつもそうさせる。
        .env("SSH_ASKPASS_REQUIRE", "force")
        // `gpg` に、使えない端末を教えない。画面に出す pinentry がなければ失敗する。
        .env_remove("GPG_TTY");
    finished(
        &child_process::run_to_end(command, input, shutdown, Overdue::Terminate)
            .map_err(|error| cannot_run(&error))?,
    )
}

/// `input` を標準入力に渡して実行する。
fn run_with_input(command: &mut Command, input: &str) -> Result<String> {
    finished(
        &child_process::output_with_input(command, Some(input.as_bytes()), |_| ())
            .map_err(|error| cannot_run(&error))?,
    )
}

fn finished(output: &Output) -> Result<String> {
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(failure(output))
}

fn cannot_run(error: &impl std::fmt::Display) -> GitError {
    GitError::new(tr_format!(
        "git を実行できません: {error}",
        "Couldn't run git: {error}",
        "git을 실행할 수 없습니다: {error}"
    ))
}

/// 失敗で終わった `git` が標準エラーに書いた文。競合の知らせなどは、標準出力にだけ出る。
fn failure(output: &Output) -> GitError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let message = Some(stderr.trim())
        .filter(|message| !message.is_empty())
        .unwrap_or(stdout.trim());
    GitError::new(if message.is_empty() {
        let status = output.status;
        tr_format!(
            "git が失敗しました（{status}）",
            "git failed ({status})",
            "git이 실패했습니다({status})"
        )
    } else {
        message.to_owned()
    })
}

#[cfg(test)]
pub(crate) mod test_repo {
    //! テスト用のリポジトリを一時ディレクトリに作る。

    use std::path::Path;
    use std::process::Command;

    /// `git` を実行し、失敗したらテストを止める。標準出力を返す。
    pub fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    /// `main` に 1 件コミットしたリポジトリ。
    pub fn init() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Tester"]);
        git(dir.path(), &["config", "user.email", "tester@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        commit(dir.path(), "README.md", "Initial commit");
        dir
    }

    /// `file` に `message` を書き足してコミットする。
    pub fn commit(dir: &Path, file: &str, message: &str) {
        let path = dir.join(file);
        let mut contents = std::fs::read_to_string(&path).unwrap_or_default();
        contents.push_str(message);
        contents.push('\n');
        std::fs::write(&path, contents).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", message]);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::test_repo::{commit, git, init};
    use super::{
        ChangeKind, Commit, Comparison, Head, HistoryTarget, LogScope, MAX_PATCH_BYTES, Operation,
        PathHistory, RefKind, Reload, Repository, Revisions, Snapshot, UnmergedBranch,
        repository_name,
    };
    use rustix::process::{getpgid, getsid};

    use crate::child_process::tests::{wait_for_pids, wait_until_gone};
    use crate::shutdown::Shutdown;

    /// コミットしていない変更のうち、`path` の比較。
    fn working(repo: &Repository, revisions: Revisions, path: &str) -> Comparison {
        let snapshot = repo.snapshot(10).unwrap();
        let files = match revisions {
            Revisions::Staged => snapshot.changes().staged(),
            Revisions::Unstaged => snapshot.changes().unstaged(),
            Revisions::Commit { .. } => panic!("not a working change"),
        };
        let file = files.iter().find(|file| file.path() == path);
        Comparison::new(revisions, file.expect("changed file").clone())
    }

    #[test]
    fn a_branch_difference_leaves_out_what_only_the_base_has() {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "feature"]);
        commit(dir.path(), "a.txt", "Add a");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "main.txt", "Only on main");
        let repo = Repository::discover(dir.path()).unwrap();
        let oid = |rev: &str| git(dir.path(), &["rev-parse", rev]).trim().to_owned();
        let difference = || {
            repo.branch_difference(&oid("main"), &oid("feature"))
                .unwrap()
        };
        let paths = |files: &[super::ChangedFile]| -> Vec<String> {
            files.iter().map(|file| file.path().to_owned()).collect()
        };

        let one = difference();
        assert_eq!(one.commits, 1);
        assert_eq!(one.subject.as_deref(), Some("Add a"));
        assert_eq!(one.merge_base, oid("main~1"));
        assert_eq!(paths(&one.files), ["a.txt"]);

        git(dir.path(), &["switch", "-q", "feature"]);
        commit(dir.path(), "b.txt", "Add b");
        let two = difference();
        assert_eq!((two.commits, two.subject), (2, None));
        assert_eq!(paths(&two.files), ["a.txt", "b.txt"]);

        git(dir.path(), &["switch", "-q", "--orphan", "unrelated"]);
        commit(dir.path(), "c.txt", "Unrelated");
        assert!(
            repo.branch_difference(&oid("main"), &oid("unrelated"))
                .is_err()
        );
    }

    /// 最新から `ix` 番目のコミットでの `path` の比較。
    fn committed(repo: &Repository, ix: usize, path: &str) -> Comparison {
        let oid = repo.snapshot(10).unwrap().commits()[ix].oid().to_owned();
        let details = repo.commit_details(&oid).unwrap();
        let revisions = Revisions::Commit {
            oid,
            parent: details.parents().first().cloned(),
        };
        let file = details.changes().iter().find(|file| file.path() == path);
        Comparison::new(revisions, file.expect("changed file").clone())
    }

    fn write(dir: &Path, file: &str, contents: &str) {
        std::fs::write(dir.join(file), contents).unwrap();
    }

    fn has_line(patch: &str, line: &str) -> bool {
        patch.lines().any(|candidate| candidate == line)
    }

    #[test]
    fn snapshot_reads_uncommitted_changes() {
        let dir = init();
        write(dir.path(), "README.md", "staged\n");
        git(dir.path(), &["add", "README.md"]);
        write(dir.path(), "README.md", "unstaged\n");
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        write(dir.path(), "sub/新しい ファイル.txt", "new\n");
        let repo = Repository::discover(dir.path()).unwrap();

        let snapshot = repo.snapshot(10).unwrap();

        let list = |files: &[super::ChangedFile]| -> Vec<(ChangeKind, String)> {
            files
                .iter()
                .map(|file| (file.kind(), file.path().to_owned()))
                .collect()
        };
        assert_eq!(
            list(snapshot.changes().staged()),
            [(ChangeKind::Modified, "README.md".to_owned())]
        );
        // 追跡していないディレクトリは、中のファイルまで出る。
        assert_eq!(
            list(snapshot.changes().unstaged()),
            [
                (ChangeKind::Modified, "README.md".to_owned()),
                (ChangeKind::Untracked, "sub/新しい ファイル.txt".to_owned()),
            ]
        );
    }

    #[test]
    fn patch_of_a_commit_compares_with_its_parent() {
        let dir = init();
        commit(dir.path(), "README.md", "Second");
        let repo = Repository::discover(dir.path()).unwrap();

        let patch = repo.patch(&committed(&repo, 0, "README.md")).unwrap();

        assert!(
            patch.starts_with("diff --git a/README.md b/README.md\n"),
            "{patch}"
        );
        // 変わらない行も、ファイル全体が入る。
        assert!(has_line(&patch, " Initial commit"), "{patch}");
        assert!(has_line(&patch, "+Second"), "{patch}");
    }

    #[test]
    fn patch_of_the_first_commit_adds_the_whole_file() {
        let dir = init();
        let repo = Repository::discover(dir.path()).unwrap();

        let patch = repo.patch(&committed(&repo, 0, "README.md")).unwrap();

        assert!(
            patch.starts_with("diff --git a/README.md b/README.md\n"),
            "{patch}"
        );
        assert!(has_line(&patch, "--- /dev/null"), "{patch}");
        assert!(has_line(&patch, "+Initial commit"), "{patch}");
    }

    #[test]
    fn staged_and_unstaged_patches_compare_different_versions() {
        let dir = init();
        write(dir.path(), "README.md", "staged\n");
        git(dir.path(), &["add", "README.md"]);
        write(dir.path(), "README.md", "work\n");
        let repo = Repository::discover(dir.path()).unwrap();

        let staged = repo
            .patch(&working(&repo, Revisions::Staged, "README.md"))
            .unwrap();
        let unstaged = repo
            .patch(&working(&repo, Revisions::Unstaged, "README.md"))
            .unwrap();

        assert!(has_line(&staged, "-Initial commit"), "{staged}");
        assert!(has_line(&staged, "+staged"), "{staged}");
        assert!(has_line(&unstaged, "-staged"), "{unstaged}");
        assert!(has_line(&unstaged, "+work"), "{unstaged}");
    }

    #[test]
    fn patch_of_an_untracked_file_adds_every_line() {
        let dir = init();
        write(dir.path(), "新しい ファイル.txt", "一行目\n二行目\n");
        let repo = Repository::discover(dir.path()).unwrap();

        let patch = repo
            .patch(&working(&repo, Revisions::Unstaged, "新しい ファイル.txt"))
            .unwrap();

        assert!(has_line(&patch, "+一行目"), "{patch}");
        assert!(has_line(&patch, "+二行目"), "{patch}");
    }

    #[test]
    fn patch_of_a_rename_names_both_paths() {
        let dir = init();
        git(dir.path(), &["mv", "README.md", "NEW.md"]);
        let repo = Repository::discover(dir.path()).unwrap();

        let staged = repo
            .patch(&working(&repo, Revisions::Staged, "NEW.md"))
            .unwrap();
        assert!(has_line(&staged, "rename from README.md"), "{staged}");
        assert!(has_line(&staged, "rename to NEW.md"), "{staged}");

        git(dir.path(), &["commit", "-q", "-m", "Rename"]);
        let committed = repo.patch(&committed(&repo, 0, "NEW.md")).unwrap();
        assert!(has_line(&committed, "rename from README.md"), "{committed}");
        assert!(has_line(&committed, "rename to NEW.md"), "{committed}");
    }

    #[test]
    fn patch_of_a_conflict_compares_our_side_with_the_work_tree() {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "other"]);
        commit(dir.path(), "README.md", "theirs");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "README.md", "ours");
        let repo = Repository::discover(dir.path()).unwrap();
        assert!(
            repo.run_operation(&Operation::Merge {
                rev: "other".into()
            })
            .is_err()
        );
        let comparison = working(&repo, Revisions::Unstaged, "README.md");
        assert_eq!(comparison.file().kind(), ChangeKind::Unmerged);

        let patch = repo.patch(&comparison).unwrap();

        // 3 方向の形式（`diff --cc`）ではなく、2 つの版の比較になる。
        assert!(
            has_line(&patch, "diff --git a/README.md b/README.md"),
            "{patch}"
        );
        assert!(has_line(&patch, " ours"), "{patch}");
        assert!(has_line(&patch, "+theirs"), "{patch}");
    }

    #[test]
    fn patch_reads_a_star_in_a_path_literally() {
        let dir = init();
        write(dir.path(), "a*.txt", "star\n");
        write(dir.path(), "ab.txt", "other\n");
        git(dir.path(), &["add", "."]);
        let repo = Repository::discover(dir.path()).unwrap();
        let staged = repo
            .patch(&working(&repo, Revisions::Staged, "a*.txt"))
            .unwrap();
        git(dir.path(), &["commit", "-q", "-m", "Add"]);
        let in_commit = repo.patch(&committed(&repo, 0, "a*.txt")).unwrap();
        write(dir.path(), "a*.txt", "star 2\n");
        write(dir.path(), "ab.txt", "other 2\n");
        let unstaged = repo
            .patch(&working(&repo, Revisions::Unstaged, "a*.txt"))
            .unwrap();

        for patch in [staged, in_commit, unstaged] {
            assert!(patch.contains("a*.txt"), "{patch}");
            assert!(!patch.contains("ab.txt"), "{patch}");
        }
    }

    #[test]
    fn patch_format_ignores_the_users_diff_settings() {
        let dir = init();
        write(dir.path(), "README.md", "changed\n");
        let repo = Repository::discover(dir.path()).unwrap();
        let unstaged = working(&repo, Revisions::Unstaged, "README.md");
        let plain = repo.patch(&unstaged).unwrap();

        for (key, value) in [
            ("diff.noprefix", "true"),
            ("diff.mnemonicprefix", "true"),
            ("diff.external", "false"),
            ("color.diff", "always"),
            ("color.ui", "always"),
        ] {
            git(dir.path(), &["config", key, value]);
        }
        write(dir.path(), "new.txt", "new\n");

        assert_eq!(repo.patch(&unstaged).unwrap(), plain);
        let untracked = repo
            .patch(&working(&repo, Revisions::Unstaged, "new.txt"))
            .unwrap();
        git(dir.path(), &["add", "README.md"]);
        let staged = repo
            .patch(&working(&repo, Revisions::Staged, "README.md"))
            .unwrap();
        let in_commit = repo.patch(&committed(&repo, 0, "README.md")).unwrap();
        assert!(
            untracked.starts_with("diff --git a/new.txt b/new.txt\n"),
            "{untracked:?}"
        );
        for patch in [staged, in_commit] {
            assert!(
                patch.starts_with("diff --git a/README.md b/README.md\n"),
                "{patch:?}"
            );
            assert!(!patch.contains('\x1b'), "{patch:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn patch_of_an_untracked_directory_is_an_error() {
        let dir = init();
        std::fs::create_dir(dir.path().join("nested")).unwrap();
        git(&dir.path().join("nested"), &["init", "-q"]);
        write(dir.path(), "nested/a.txt", "a\n");
        std::os::unix::fs::symlink("nested", dir.path().join("link")).unwrap();
        let repo = Repository::discover(dir.path()).unwrap();

        for path in ["nested/", "link"] {
            let comparison = working(&repo, Revisions::Unstaged, path);
            assert_eq!(comparison.file().kind(), ChangeKind::Untracked, "{path}");

            let error = repo.patch(&comparison).unwrap_err();

            assert_eq!(
                error.to_string(),
                "ディレクトリの中身は比較できません",
                "{path}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn patch_of_an_untracked_link_to_a_file_shows_its_target() {
        let dir = init();
        std::os::unix::fs::symlink("README.md", dir.path().join("link")).unwrap();
        let repo = Repository::discover(dir.path()).unwrap();

        let patch = repo
            .patch(&working(&repo, Revisions::Unstaged, "link"))
            .unwrap();

        assert!(has_line(&patch, "new file mode 120000"), "{patch}");
        assert!(has_line(&patch, "+README.md"), "{patch}");
    }

    #[test]
    fn patch_over_the_size_limit_is_an_error() {
        let dir = init();
        // 上限と同じ長さの 1 行。見出しと `+` の分だけ、パッチは上限を超える。
        std::fs::write(dir.path().join("big.txt"), vec![b'a'; MAX_PATCH_BYTES]).unwrap();
        let repo = Repository::discover(dir.path()).unwrap();

        let error = repo
            .patch(&working(&repo, Revisions::Unstaged, "big.txt"))
            .unwrap_err();

        assert!(error.to_string().contains("大きすぎる"), "{error}");
    }

    #[test]
    fn discover_finds_the_top_of_the_work_tree() {
        let dir = init();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let repo = Repository::discover(&dir.path().join("sub")).unwrap();
        assert_eq!(
            repo.workdir.canonicalize().unwrap(),
            dir.path().canonicalize().unwrap()
        );
    }

    #[test]
    fn discover_returns_none_outside_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Repository::discover(dir.path()), None);
    }

    #[test]
    fn snapshot_reads_head_branches_and_log() {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "feature/x"]);
        commit(dir.path(), "a.txt", "Add a");
        git(dir.path(), &["tag", "v1"]);
        let repo = Repository::discover(dir.path()).unwrap();

        let snapshot = repo.snapshot(100).unwrap();
        assert!(matches!(snapshot.head(), Head::Branch { name, .. } if name == "feature/x"));
        let branches: Vec<_> = snapshot
            .refs()
            .iter()
            .filter(|r| r.kind() == RefKind::LocalBranch)
            .map(super::Ref::name)
            .collect();
        assert_eq!(branches, ["feature/x", "main"]);
        assert!(
            snapshot
                .refs()
                .iter()
                .any(|r| r.kind() == RefKind::Tag && r.name() == "v1")
        );
        let subjects: Vec<_> = snapshot
            .commits()
            .iter()
            .map(super::Commit::subject)
            .collect();
        assert_eq!(subjects, ["Add a", "Initial commit"]);
        assert!(!snapshot.truncated());
    }

    #[test]
    fn snapshot_stops_at_the_limit() {
        let dir = init();
        commit(dir.path(), "a.txt", "Second");
        commit(dir.path(), "a.txt", "Third");
        let repo = Repository::discover(dir.path()).unwrap();

        let snapshot = repo.snapshot(2).unwrap();
        assert_eq!(snapshot.commits().len(), 2);
        assert!(snapshot.truncated());
    }

    #[test]
    fn snapshot_of_an_empty_repository_has_no_commits() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        let repo = Repository::discover(dir.path()).unwrap();

        let snapshot = repo.snapshot(10).unwrap();
        assert!(matches!(snapshot.head(), Head::Branch { name, oid: None } if name == "main"));
        assert_eq!(snapshot.commits().len(), 0);
    }

    #[test]
    fn commit_details_lists_changed_files() {
        let dir = init();
        commit(dir.path(), "src.rs", "Add source\n\nLonger body.");
        let repo = Repository::discover(dir.path()).unwrap();
        let oid = repo.snapshot(10).unwrap().commits()[0].oid().to_owned();

        let details = repo.commit_details(&oid).unwrap();
        assert_eq!(details.message(), "Add source\n\nLonger body.");
        assert_eq!(details.author(), "Tester <tester@example.com>");
        let paths: Vec<_> = details
            .changes()
            .iter()
            .map(super::log::ChangedFile::path)
            .collect();
        assert_eq!(paths, ["src.rs"]);

        // 親のないコミットも読める。
        let root = repo.snapshot(10).unwrap().commits()[1].oid().to_owned();
        let details = repo.commit_details(&root).unwrap();
        assert_eq!(details.changes().len(), 1);
    }

    #[test]
    fn operations_change_the_repository() {
        let dir = init();
        let repo = Repository::discover(dir.path()).unwrap();
        repo.run_operation(&Operation::CreateBranch {
            name: "topic".into(),
            start: "main".into(),
            checkout: true,
        })
        .unwrap();
        commit(dir.path(), "t.txt", "Topic work");
        repo.run_operation(&Operation::Checkout {
            branch: "main".into(),
        })
        .unwrap();
        repo.run_operation(&Operation::Merge {
            rev: "topic".into(),
        })
        .unwrap();
        repo.run_operation(&Operation::RenameBranch {
            from: "topic".into(),
            to: "done".into(),
        })
        .unwrap();
        repo.run_operation(&Operation::DeleteBranch {
            name: "done".into(),
            force: false,
        })
        .unwrap();

        let snapshot = repo.snapshot(10).unwrap();
        assert!(matches!(snapshot.head(), Head::Branch { name, .. } if name == "main"));
        assert_eq!(snapshot.commits()[0].subject(), "Topic work");
        assert!(snapshot.local_branch("done").is_none());
    }

    fn unmerged(name: &str, lost_commits: usize) -> UnmergedBranch {
        UnmergedBranch {
            name: name.into(),
            lost_commits,
        }
    }

    /// `git branch -d` が断るかと、`unmerged_branch` の答えが合うことを確かめて、答えを返す。
    fn try_delete(repo: &Repository, name: &str) -> Option<UnmergedBranch> {
        let found = repo.unmerged_branch(name);
        let deleted = repo.run_operation(&Operation::DeleteBranch {
            name: name.into(),
            force: false,
        });
        assert_eq!(deleted.is_err(), found.is_some(), "{name}: {deleted:?}");
        found
    }

    #[test]
    fn unmerged_branch_counts_only_the_commits_nothing_else_reaches() {
        let dir = init();
        let path = dir.path();
        git(path, &["branch", "merged"]);
        git(path, &["switch", "-q", "-c", "topic"]);
        commit(path, "a.txt", "One");
        git(path, &["branch", "kept"]);
        commit(path, "b.txt", "Two");
        commit(path, "c.txt", "Three");
        git(path, &["switch", "-q", "main"]);
        let repo = Repository::discover(path).unwrap();

        assert_eq!(try_delete(&repo, "merged"), None);
        assert_eq!(try_delete(&repo, "topic"), Some(unmerged("topic", 2)));
        git(path, &["tag", "v1", "topic"]);
        assert_eq!(try_delete(&repo, "topic"), Some(unmerged("topic", 0)));
        assert_eq!(repo.unmerged_branch("missing"), None);
    }

    #[test]
    fn unmerged_branch_compares_with_the_upstream_and_with_head_once_it_is_gone() {
        let dir = init();
        let path = dir.path();
        git(path, &["remote", "add", "origin", "."]);
        git(path, &["switch", "-q", "-c", "topic"]);
        commit(path, "a.txt", "One");
        for name in ["pushed", "gone"] {
            git(path, &["branch", name]);
            let remote = format!("refs/remotes/origin/{name}");
            git(path, &["update-ref", &remote, "topic"]);
            git(
                path,
                &[
                    "branch",
                    "-q",
                    &format!("--set-upstream-to=origin/{name}"),
                    name,
                ],
            );
        }
        // HEAD にはあるが、上流にはまだないブランチ。
        git(path, &["update-ref", "refs/remotes/origin/ahead", "main"]);
        git(path, &["branch", "-q", "ahead", "topic"]);
        git(
            path,
            &["branch", "-q", "--set-upstream-to=origin/ahead", "ahead"],
        );
        let repo = Repository::discover(path).unwrap();
        assert_eq!(try_delete(&repo, "ahead"), Some(unmerged("ahead", 0)));

        git(path, &["switch", "-q", "main"]);
        git(path, &["update-ref", "-d", "refs/remotes/origin/gone"]);
        assert_eq!(try_delete(&repo, "pushed"), None);
        assert_eq!(try_delete(&repo, "gone"), Some(unmerged("gone", 0)));
    }

    #[test]
    fn a_branch_checked_out_in_another_work_tree_is_not_offered_for_forcing() {
        let dir = init();
        let other = tempfile::tempdir().unwrap();
        let other = other.path().join("work");
        git(
            dir.path(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "topic",
                other.to_str().unwrap(),
            ],
        );
        commit(&other, "a.txt", "One");
        let repo = Repository::discover(dir.path()).unwrap();

        assert_eq!(repo.unmerged_branch("topic"), None);
        let snapshot = repo.snapshot(10).unwrap();
        assert!(snapshot.local_branch("topic").unwrap().checked_out());
        assert!(snapshot.local_branch("main").unwrap().checked_out());
    }

    #[test]
    fn failed_operations_report_what_git_said() {
        let dir = init();
        let repo = Repository::discover(dir.path()).unwrap();
        let error = repo
            .run_operation(&Operation::Checkout {
                branch: "missing".into(),
            })
            .unwrap_err();
        assert!(error.to_string().contains("missing"), "{error}");
    }

    #[test]
    fn push_and_pull_go_through_the_remote() {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
        let dir = init();
        git(
            dir.path(),
            &["remote", "add", "origin", remote.path().to_str().unwrap()],
        );
        let repo = Repository::discover(dir.path()).unwrap();
        repo.run_operation(&Operation::Push {
            branch: "main".into(),
            remote: "origin".into(),
            set_upstream: true,
        })
        .unwrap();

        let snapshot = repo.snapshot(10).unwrap();
        assert_eq!(snapshot.default_remote(), Some("origin"));
        let main = snapshot.local_branch("main").unwrap();
        assert_eq!(main.upstream(), Some("origin/main"));
        assert!(
            snapshot
                .refs()
                .iter()
                .any(|r| r.kind() == RefKind::RemoteBranch && r.name() == "origin/main")
        );
        repo.run_operation(&Operation::Fetch).unwrap();
        repo.run_operation(&Operation::Pull).unwrap();
    }

    #[test]
    fn updating_a_branch_fast_forwards_it_without_touching_the_work_tree() {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
        let url = remote.path().to_str().unwrap();
        let dir = init();
        let path = dir.path();
        git(path, &["remote", "add", "origin", url]);
        git(path, &["branch", "topic"]);
        git(path, &["push", "-q", "-u", "origin", "main", "topic"]);
        // 手元がまだ知らないコミットを、別のクローンから送る。
        let other = tempfile::tempdir().unwrap();
        git(other.path(), &["clone", "-q", url, "."]);
        git(other.path(), &["switch", "-q", "topic"]);
        commit(other.path(), "a.txt", "From elsewhere");
        git(other.path(), &["push", "-q"]);
        std::fs::write(path.join("README.md"), "uncommitted\n").unwrap();
        let rev = |dir: &Path, name: &str| git(dir, &["rev-parse", name]);
        let head = rev(path, "HEAD");
        let status = git(path, &["status", "--porcelain"]);
        let repo = Repository::discover(path).unwrap();
        let update = Operation::UpdateBranch {
            branch: "topic".into(),
            remote: "origin".into(),
            upstream: "topic".into(),
        };

        repo.run_operation(&update).unwrap();

        let updated = rev(other.path(), "topic");
        assert_eq!(rev(path, "topic"), updated);
        assert_eq!(rev(path, "origin/topic"), updated);
        assert_eq!(rev(path, "HEAD"), head);
        assert_eq!(git(path, &["branch", "--show-current"]), "main\n");
        assert_eq!(git(path, &["status", "--porcelain"]), status);
        assert!(!path.join("a.txt").exists());

        // 分岐していると早送りできず、ブランチは動かない。
        let diverged = git(
            path,
            &["commit-tree", "-p", "topic", "-m", "Local", "topic^{tree}"],
        );
        git(path, &["update-ref", "refs/heads/topic", diverged.trim()]);
        commit(other.path(), "b.txt", "Further");
        git(other.path(), &["push", "-q"]);

        assert!(repo.run_operation(&update).is_err());
        assert_eq!(rev(path, "topic"), diverged);
    }

    #[test]
    fn clone_copies_a_repository() {
        let source = init();
        let parent = tempfile::tempdir().unwrap();
        let dest = parent.path().join("copy");
        super::clone(source.path().to_str().unwrap(), &dest, &Shutdown::default()).unwrap();
        assert!(dest.join("README.md").is_file());

        // 同じ場所にもう一度はクローンできない。
        assert!(
            super::clone(source.path().to_str().unwrap(), &dest, &Shutdown::default()).is_err()
        );
    }

    #[test]
    fn repository_name_is_the_last_path_segment_without_git() {
        assert_eq!(
            repository_name("https://github.com/owner/repo.git"),
            Some("repo")
        );
        assert_eq!(
            repository_name("git@github.com:owner/repo.git"),
            Some("repo")
        );
        assert_eq!(repository_name("git@host:repo"), Some("repo"));
        assert_eq!(repository_name("/srv/git/project/"), Some("project"));
        assert_eq!(repository_name("https://host/"), Some("host"));
        assert_eq!(repository_name(""), None);
        assert_eq!(repository_name("https://host/.."), None);
    }

    // ---- ファイルツリー向けの、パス・読み直し・無視・ステージ ----

    /// `sub` を開いたプロジェクトとして見つけたリポジトリ。
    fn commit_operation(message: &str, amend: Option<String>) -> Operation {
        Operation::Commit {
            message: message.into(),
            amend,
        }
    }

    fn stash(message: &str, include_untracked: bool) -> Operation {
        Operation::StashPush {
            message: message.into(),
            include_untracked,
        }
    }

    fn head(dir: &Path) -> String {
        git(dir, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    /// `.git/hooks` にフックを置く。
    fn write_hook(dir: &Path, name: &str, script: &str) {
        let hooks = dir.join(".git/test-hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        // このプロセスで書き込み用に開くと、並行するテストの子プロセスが引き継ぎ、Linux では
        // 実行に失敗しうる（Text file busy）。
        let written = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                r#"printf '#!/bin/sh\n%s\n' "$1" > "$2" && chmod 755 "$2""#,
            ])
            .arg("sh")
            .arg(script)
            .arg(hooks.join(name))
            .status()
            .unwrap();
        assert!(written.success());
        git(dir, &["config", "core.hooksPath", hooks.to_str().unwrap()]);
    }

    #[test]
    fn committing_takes_only_what_is_staged_and_keeps_the_message_as_written() {
        let dir = init();
        write(dir.path(), "README.md", "staged\n");
        git(dir.path(), &["add", "README.md"]);
        write(dir.path(), "README.md", "staged\nwork\n");
        let repo = Repository::discover(dir.path()).unwrap();

        repo.run_operation(&commit_operation("--件名\n\n# 本文\n", None))
            .unwrap();

        assert_eq!(
            git(dir.path(), &["log", "-1", "--format=%B"]).trim(),
            "--件名\n\n# 本文"
        );
        assert_eq!(git(dir.path(), &["show", "HEAD:README.md"]), "staged\n");
        let changes = repo.changes().unwrap();
        assert_eq!(changes.staged(), []);
        assert_eq!(changes.unstaged().len(), 1);
    }

    #[test]
    fn the_first_commit_can_be_made() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Tester"]);
        git(dir.path(), &["config", "user.email", "tester@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        write(dir.path(), "a.txt", "a\n");
        git(dir.path(), &["add", "a.txt"]);
        let repo = Repository::discover(dir.path()).unwrap();

        repo.run_operation(&commit_operation("First", None))
            .unwrap();

        assert_eq!(repo.snapshot(10).unwrap().commits().len(), 1);
    }

    #[test]
    fn amending_replaces_the_expected_commit_only() {
        let dir = init();
        commit(dir.path(), "a.txt", "Second");
        let repo = Repository::discover(dir.path()).unwrap();
        let second = head(dir.path());
        repo.run_operation(&commit_operation("Fixed", Some(second.clone())))
            .unwrap();
        let fixed = head(dir.path());
        assert_ne!(fixed, second);
        assert_eq!(
            git(dir.path(), &["rev-list", "--count", "HEAD"]).trim(),
            "2"
        );

        // HEAD が動いた後では、ほかのコミットを直してしまう。
        repo.run_operation(&commit_operation("Again", Some(second)))
            .unwrap_err();
        assert_eq!(head(dir.path()), fixed);
    }

    #[test]
    fn a_failing_hook_stops_the_commit_and_tells_why() {
        let dir = init();
        // メッセージもフックの出力も、パイプに入りきらない量にする。
        write_hook(
            dir.path(),
            "pre-commit",
            "head -c 300000 /dev/zero | tr '\\0' 'x'; echo; echo 'lint failed'; exit 1",
        );
        write(dir.path(), "a.txt", "a\n");
        git(dir.path(), &["add", "a.txt"]);
        let repo = Repository::discover(dir.path()).unwrap();
        let before = head(dir.path());

        let error = repo
            .run_operation(&commit_operation(&"m".repeat(300_000), None))
            .unwrap_err();

        assert!(error.to_string().ends_with("lint failed"));
        assert_eq!(head(dir.path()), before);
    }

    #[test]
    fn a_merge_in_progress_offers_its_message_and_is_concluded_by_a_commit() {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "topic"]);
        commit(dir.path(), "README.md", "On topic");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "README.md", "On main");
        let repo = Repository::discover(dir.path()).unwrap();
        assert_eq!(repo.changes().unwrap().ongoing(), None);
        let error = repo
            .run_operation(&Operation::Merge {
                rev: "topic".into(),
            })
            .unwrap_err();
        // 競合は、標準出力にだけ書かれる。
        assert!(error.to_string().contains("README.md"), "{error}");

        let changes = repo.changes().unwrap();
        assert!(changes.has_conflicts());
        let ongoing = changes.ongoing().unwrap();
        assert_eq!(ongoing.kind, super::OngoingKind::Merge);
        assert_eq!(ongoing.message, "Merge branch 'topic'");

        // 自分の側をそのまま選ぶと、HEAD との違いはなくなる。
        git(dir.path(), &["checkout", "-q", "--ours", "README.md"]);
        git(dir.path(), &["add", "README.md"]);
        assert_eq!(repo.changes().unwrap().staged(), []);
        repo.run_operation(&commit_operation("Merged", None))
            .unwrap();
        assert_eq!(
            git(dir.path(), &["log", "-1", "--format=%p"])
                .split_whitespace()
                .count(),
            2
        );
        assert_eq!(repo.changes().unwrap().ongoing(), None);
    }

    #[test]
    fn a_commit_on_a_remote_branch_is_published() {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
        let dir = init();
        let url = remote.path().to_str().unwrap();
        git(dir.path(), &["remote", "add", "origin", url]);
        let repo = Repository::discover(dir.path()).unwrap();
        assert!(!repo.is_published(&head(dir.path())));
        git(dir.path(), &["push", "-q", "-u", "origin", "main"]);
        assert!(repo.is_published(&head(dir.path())));
        commit(dir.path(), "a.txt", "Local");
        assert!(!repo.is_published(&head(dir.path())));
    }

    #[test]
    fn a_stash_lists_its_files_and_returns_to_the_work_tree() {
        let dir = init();
        write(dir.path(), "README.md", "work\n");
        write(dir.path(), "new.txt", "new\n");
        let repo = Repository::discover(dir.path()).unwrap();
        assert_eq!(repo.stashes().unwrap(), []);

        repo.run_operation(&stash("作業中", true)).unwrap();

        assert_eq!(repo.changes().unwrap().unstaged(), []);
        let stashes = repo.stashes().unwrap();
        assert_eq!(stashes.len(), 1);
        assert_eq!(stashes[0].message(), "On main: 作業中");
        let files = repo.stash_files(&stashes[0]).unwrap();
        assert_eq!(files.tracked[0].file().path(), "README.md");
        assert_eq!(files.untracked[0].file().path(), "new.txt");
        assert!(has_line(&repo.patch(&files.tracked[0]).unwrap(), "+work"));
        assert!(has_line(&repo.patch(&files.untracked[0]).unwrap(), "+new"));

        let oid = stashes[0].oid().to_owned();
        repo.run_operation(&Operation::StashPop { oid }).unwrap();
        assert_eq!(repo.changes().unwrap().unstaged().len(), 2);
        assert_eq!(repo.stashes().unwrap(), []);
    }

    #[test]
    fn stashing_nothing_or_only_untracked_files_without_asking_is_an_error() {
        let dir = init();
        write(dir.path(), "new.txt", "new\n");
        let repo = Repository::discover(dir.path()).unwrap();

        repo.run_operation(&stash("", false)).unwrap_err();

        assert!(dir.path().join("new.txt").exists());
        repo.run_operation(&stash("", true)).unwrap();
        assert!(!dir.path().join("new.txt").exists());
    }

    #[test]
    fn dropping_a_stash_finds_it_after_the_numbers_have_moved() {
        let dir = init();
        let repo = Repository::discover(dir.path()).unwrap();
        let push = |message: &str| {
            write(dir.path(), "README.md", message);
            repo.run_operation(&stash(message, false)).unwrap();
            repo.stashes().unwrap()[0].oid().to_owned()
        };
        let old = push("old");
        let new = push("new");

        // 一覧を見た後に、番号がずれている。
        repo.run_operation(&Operation::StashDrop { oid: old.clone() })
            .unwrap();
        let left: Vec<_> = repo.stashes().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].oid(), new);

        for gone in [
            Operation::StashDrop { oid: old.clone() },
            Operation::StashApply { oid: old.clone() },
            Operation::StashPop { oid: old },
        ] {
            repo.run_operation(&gone).unwrap_err();
        }
        assert_eq!(repo.stashes().unwrap().len(), 1);
    }

    fn discover_sub(dir: &Path) -> Repository {
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        Repository::discover(&dir.join("sub")).unwrap()
    }

    /// `changes()` の、種類とパスの組。
    fn listed(files: &[super::ChangedFile]) -> Vec<(ChangeKind, String)> {
        files
            .iter()
            .map(|file| (file.kind(), file.path().to_owned()))
            .collect()
    }

    #[test]
    fn repo_path_is_relative_to_the_top_even_when_a_subdirectory_is_open() {
        let dir = init();
        let repo = discover_sub(dir.path());
        let sub = dir.path().join("sub");

        assert_eq!(repo.repo_path(&sub), Some("sub".to_owned()));
        assert_eq!(
            repo.repo_path(&sub.join("a/b.txt")),
            Some("sub/a/b.txt".to_owned())
        );
        assert_eq!(repo.repo_path(&dir.path().join("README.md")), None);
    }

    #[test]
    fn reload_for_depends_on_what_changed() {
        let dir = init();
        write(dir.path(), ".gitignore", "target/\n");
        std::fs::create_dir(dir.path().join("target")).unwrap();
        write(dir.path(), "target/app", "");
        let repo = Repository::discover(dir.path()).unwrap();
        let status = repo.snapshot(10).unwrap().tree_status();

        for (path, expected) in [
            ("README.md", Some(Reload::Changes)),
            ("new/file", Some(Reload::Changes)),
            (".gitignore", Some(Reload::Changes)),
            ("target", None),
            ("target/app", None),
            ("target/added", None),
            (".git/index", Some(Reload::Changes)),
            (".git/info/exclude", Some(Reload::Changes)),
            (".git/MERGE_HEAD", Some(Reload::Changes)),
            (".git/HEAD", Some(Reload::All)),
            (".git/refs/heads/topic", Some(Reload::All)),
            (".git/packed-refs", Some(Reload::All)),
            (".git/config", Some(Reload::All)),
            (".git/objects/ab/cdef", None),
            (".git/logs/HEAD", None),
            (".git/index.lock", None),
            (".git/refs/heads/topic.lock", None),
            (".git", None),
        ] {
            assert_eq!(
                repo.reload_for(&dir.path().join(path), &status),
                expected,
                "{path}"
            );
        }
    }

    #[test]
    fn a_git_dir_above_the_open_directory_needs_its_own_watcher() {
        let dir = init();
        let top = Repository::discover(dir.path()).unwrap();
        let sub = discover_sub(dir.path());

        assert_eq!(top.outside_git_dir(), None);
        let outside = sub.outside_git_dir().expect("outside .git");
        assert_eq!(
            outside.canonicalize().unwrap(),
            dir.path().join(".git").canonicalize().unwrap()
        );
        assert_eq!(
            sub.reload_for(&outside.join("index"), &super::TreeStatus::default()),
            Some(Reload::Changes)
        );
    }

    #[test]
    fn a_linked_work_tree_watches_the_shared_git_dir_and_reads_its_own_index() {
        let dir = init();
        let parent = tempfile::tempdir().unwrap();
        let linked = parent.path().join("linked");
        git(
            dir.path(),
            &["worktree", "add", "-q", linked.to_str().unwrap()],
        );
        let repo = Repository::discover(&linked).unwrap();
        let status = super::TreeStatus::default();

        let shared = repo.outside_git_dir().expect("outside .git").to_path_buf();

        assert_eq!(
            shared.canonicalize().unwrap(),
            dir.path().join(".git").canonicalize().unwrap()
        );
        // 専用のディレクトリの index と、共有のブランチの両方に気づく。
        let own = shared.join("worktrees/linked/index");
        assert_eq!(repo.reload_for(&own, &status), Some(Reload::Changes));
        let branch = shared.join("refs/heads/linked");
        assert_eq!(repo.reload_for(&branch, &status), Some(Reload::All));
    }

    #[test]
    fn ignore_makes_git_ignore_exactly_the_given_path() {
        let dir = init();
        // 改行で終わっていない、すでにある .gitignore。
        write(dir.path(), ".gitignore", "*.log");
        std::fs::create_dir(dir.path().join("out")).unwrap();
        let names = [
            "a*.txt",
            "q?.txt",
            "[x].txt",
            "back\\slash",
            "with space",
            "trailing ",
            "#hash",
            "!bang",
        ];
        // パターンとして読まれていれば、一緒に無視されてしまう名前。
        let others = ["ab.txt", "qx.txt", "x.txt"];
        for name in names.iter().chain(&others) {
            write(dir.path(), name, "");
        }
        write(dir.path(), "out/file", "");
        write(dir.path(), "kept.log", "");
        let repo = Repository::discover(dir.path()).unwrap();

        for name in names {
            repo.ignore(name, false).unwrap();
        }
        repo.ignore("out", true).unwrap();

        let changes = repo.changes().unwrap();
        for name in names.iter().copied().chain(["out/", "kept.log"]) {
            assert!(
                changes.ignored().iter().any(|path| path == name),
                "{name:?}: {:?}",
                changes.ignored()
            );
        }
        for other in others {
            assert!(changes.unstaged_file(other).is_some(), "{other}");
        }
    }

    #[test]
    fn ignore_creates_the_top_gitignore_and_rejects_line_breaks() {
        let dir = init();
        let repo = discover_sub(dir.path());

        repo.ignore("sub/a.tmp", false).unwrap();
        assert!(repo.ignore("sub/a\nb", false).is_err());

        assert_eq!(
            std::fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
            "/sub/a.tmp\n"
        );
    }

    // macOS の `git` は、分解した形の名前を合成した形で扱う。ほかの OS では別の名前になる。
    #[cfg(target_os = "macos")]
    #[test]
    fn ignore_works_for_a_decomposed_japanese_name() {
        let dir = init();
        let name = "\u{304b}\u{3099}.txt";
        write(dir.path(), name, "");
        let repo = Repository::discover(dir.path()).unwrap();

        repo.ignore(&repo.repo_path(&dir.path().join(name)).unwrap(), false)
            .unwrap();

        assert_eq!(
            listed(repo.changes().unwrap().unstaged()).len(),
            1,
            ".gitignore だけ"
        );
    }

    #[cfg(unix)]
    #[test]
    fn ignore_works_for_a_link_to_a_directory() {
        let dir = init();
        std::fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.path().join("link")).unwrap();
        let repo = Repository::discover(dir.path()).unwrap();

        // ファイルツリーは、ディレクトリへのリンクをディレクトリとして渡す。
        repo.ignore("link", true).unwrap();

        assert!(repo.changes().unwrap().unstaged_file("link").is_none());
    }

    #[test]
    fn staging_and_unstaging_take_a_path_literally() {
        let dir = init();
        write(dir.path(), "a*.txt", "");
        write(dir.path(), "ab.txt", "");
        let repo = Repository::discover(dir.path()).unwrap();

        repo.run_operation(&Operation::Stage {
            paths: vec!["a*.txt".into()],
        })
        .unwrap();
        assert_eq!(
            listed(repo.changes().unwrap().staged()),
            [(ChangeKind::Added, "a*.txt".to_owned())]
        );

        git(dir.path(), &["add", "ab.txt"]);
        repo.run_operation(&Operation::Unstage {
            paths: vec!["a*.txt".into()],
        })
        .unwrap();
        assert_eq!(
            listed(repo.changes().unwrap().staged()),
            [(ChangeKind::Added, "ab.txt".to_owned())]
        );
    }

    #[test]
    fn unstaging_a_rename_with_both_paths_restores_the_index() {
        let dir = init();
        git(dir.path(), &["mv", "README.md", "NEW.md"]);
        let repo = Repository::discover(dir.path()).unwrap();

        repo.run_operation(&Operation::Unstage {
            paths: vec!["NEW.md".into(), "README.md".into()],
        })
        .unwrap();

        let changes = repo.changes().unwrap();
        assert_eq!(listed(changes.staged()), []);
        // 作業ツリーは名前を変えたまま。
        assert!(dir.path().join("NEW.md").is_file());
        assert!(!dir.path().join("README.md").exists());
    }

    #[test]
    fn unstaging_works_before_the_first_commit() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        write(dir.path(), "a.txt", "a");
        git(dir.path(), &["add", "a.txt"]);
        let repo = Repository::discover(dir.path()).unwrap();

        repo.run_operation(&Operation::Unstage {
            paths: vec!["a.txt".into()],
        })
        .unwrap();

        let changes = repo.changes().unwrap();
        assert_eq!(listed(changes.staged()), []);
        assert_eq!(
            listed(changes.unstaged()),
            [(ChangeKind::Untracked, "a.txt".to_owned())]
        );
    }

    #[test]
    fn discarding_returns_to_the_index_and_keeps_untracked_files() {
        let dir = init();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        commit(dir.path(), "d/a.txt", "committed");
        write(dir.path(), "d/a.txt", "staged\n");
        git(dir.path(), &["add", "d/a.txt"]);
        write(dir.path(), "d/a.txt", "work\n");
        write(dir.path(), "d/new.txt", "new\n");
        write(dir.path(), "README.md", "outside\n");
        let repo = Repository::discover(dir.path()).unwrap();

        repo.run_operation(&Operation::Discard {
            paths: vec!["d".into()],
        })
        .unwrap();

        let read = |file: &str| std::fs::read_to_string(dir.path().join(file)).unwrap();
        assert_eq!(read("d/a.txt"), "staged\n");
        assert_eq!(read("d/new.txt"), "new\n");
        assert_eq!(read("README.md"), "outside\n");
    }

    fn file_history(repo: &Repository, path: &str) -> PathHistory {
        repo.path_history(&HistoryTarget::new(path, false), 100)
            .unwrap()
    }

    fn subjects(history: &PathHistory) -> Vec<&str> {
        history
            .commits()
            .iter()
            .map(super::Commit::subject)
            .collect()
    }

    /// 履歴の `ix` 番目のコミットで変わった、対象のファイル（種類・元のパス・パス）。
    fn history_files(history: &PathHistory, ix: usize) -> Vec<(ChangeKind, Option<&str>, &str)> {
        history
            .files(history.commits()[ix].oid())
            .iter()
            .map(|file| (file.kind(), file.old_path(), file.path()))
            .collect()
    }

    /// 履歴の `ix` 番目のコミットの、比較のパッチ。画面と同じく、最初の親と比べる。
    fn history_patch(repo: &Repository, history: &PathHistory, ix: usize) -> String {
        let commit = &history.commits()[ix];
        let revisions = Revisions::Commit {
            oid: commit.oid().to_owned(),
            parent: commit.parents().first().cloned(),
        };
        let file = history.files(commit.oid())[0].clone();
        repo.patch(&Comparison::new(revisions, file)).unwrap()
    }

    #[test]
    fn path_history_lists_the_commits_that_changed_the_file_newest_first() {
        let dir = init();
        commit(dir.path(), "a.txt", "Add a");
        commit(dir.path(), "b.txt", "Add b");
        commit(dir.path(), "a.txt", "Change a");
        let repo = Repository::discover(dir.path()).unwrap();

        let history = file_history(&repo, "a.txt");

        assert_eq!(subjects(&history), ["Change a", "Add a"]);
        assert_eq!(
            history_files(&history, 0),
            [(ChangeKind::Modified, None, "a.txt")]
        );
        assert_eq!(
            history_files(&history, 1),
            [(ChangeKind::Added, None, "a.txt")]
        );
        assert_eq!(history.files("unknown"), []);
        assert!(!history.truncated());
    }

    #[test]
    fn path_history_follows_a_renamed_file_and_keeps_the_paths_of_that_time() {
        let dir = init();
        commit(dir.path(), "old.txt", "Add");
        git(dir.path(), &["mv", "old.txt", "new.txt"]);
        git(dir.path(), &["commit", "-q", "-m", "Rename"]);
        commit(dir.path(), "new.txt", "Change");
        let repo = Repository::discover(dir.path()).unwrap();

        let history = file_history(&repo, "new.txt");

        assert_eq!(subjects(&history), ["Change", "Rename", "Add"]);
        assert_eq!(
            history_files(&history, 1),
            [(ChangeKind::Renamed, Some("old.txt"), "new.txt")]
        );
        assert_eq!(
            history_files(&history, 2),
            [(ChangeKind::Added, None, "old.txt")]
        );
        // 当時のパスのまま、比較のパッチが読める。
        let renamed = history_patch(&repo, &history, 1);
        assert!(has_line(&renamed, "rename from old.txt"), "{renamed}");
        assert!(has_line(&renamed, "rename to new.txt"), "{renamed}");
        let added = history_patch(&repo, &history, 2);
        assert!(has_line(&added, "+++ b/old.txt"), "{added}");
        assert!(has_line(&added, "+Add"), "{added}");
    }

    #[test]
    fn path_history_of_a_directory_has_only_the_files_inside_it() {
        let dir = init();
        std::fs::create_dir(dir.path().join("d")).unwrap();
        commit(dir.path(), "d/a.txt", "Add a");
        commit(dir.path(), "outside.txt", "Outside");
        // 名前がディレクトリ名で始まるだけのものは、中ではない。
        commit(dir.path(), "d.txt", "Sibling");
        write(dir.path(), "d/b.txt", "b\n");
        write(dir.path(), "outside.txt", "changed\n");
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "Both"]);
        let repo = Repository::discover(dir.path()).unwrap();

        let history = repo
            .path_history(&HistoryTarget::new("d", true), 100)
            .unwrap();

        assert_eq!(subjects(&history), ["Both", "Add a"]);
        assert_eq!(
            history_files(&history, 0),
            [(ChangeKind::Added, None, "d/b.txt")]
        );
        assert_eq!(
            history_files(&history, 1),
            [(ChangeKind::Added, None, "d/a.txt")]
        );
    }

    #[test]
    fn path_history_stops_at_the_limit_counting_only_matching_commits() {
        let dir = init();
        for message in ["First", "Second", "Third"] {
            commit(dir.path(), "a.txt", message);
            commit(dir.path(), "other.txt", &format!("Other {message}"));
        }
        let repo = Repository::discover(dir.path()).unwrap();
        let target = HistoryTarget::new("a.txt", false);

        let limited = repo.path_history(&target, 2).unwrap();
        assert_eq!(subjects(&limited), ["Third", "Second"]);
        assert!(limited.truncated());

        let exact = repo.path_history(&target, 3).unwrap();
        assert_eq!(subjects(&exact), ["Third", "Second", "First"]);
        assert!(!exact.truncated());
    }

    #[test]
    fn path_history_is_empty_without_a_commit_of_the_path() {
        let empty = tempfile::tempdir().unwrap();
        git(empty.path(), &["init", "-q", "-b", "main"]);
        write(empty.path(), "a.txt", "a\n");
        let repo = Repository::discover(empty.path()).unwrap();
        assert_eq!(file_history(&repo, "a.txt"), PathHistory::default());

        let dir = init();
        write(dir.path(), "new.txt", "new\n");
        let repo = Repository::discover(dir.path()).unwrap();
        assert_eq!(file_history(&repo, "new.txt"), PathHistory::default());
    }

    #[test]
    fn path_history_takes_the_name_literally() {
        for name in ["a*.txt", "-n.txt", ":(top)x"] {
            let dir = init();
            commit(dir.path(), "ab.txt", "Other");
            write(dir.path(), name, "target\n");
            git(dir.path(), &["--literal-pathspecs", "add", "--", name]);
            git(dir.path(), &["commit", "-q", "-m", "Target"]);
            let repo = Repository::discover(dir.path()).unwrap();

            let history = file_history(&repo, name);

            assert_eq!(subjects(&history), ["Target"], "{name}");
            assert_eq!(
                history_files(&history, 0),
                [(ChangeKind::Added, None, name)]
            );
        }
    }

    #[test]
    fn path_history_reads_a_japanese_name() {
        let dir = init();
        std::fs::create_dir(dir.path().join("資料")).unwrap();
        commit(dir.path(), "資料/使い方ガイド.txt", "追加する");
        let repo = Repository::discover(dir.path()).unwrap();

        let history = file_history(&repo, "資料/使い方ガイド.txt");

        assert_eq!(subjects(&history), ["追加する"]);
        assert_eq!(
            history_files(&history, 0),
            [(ChangeKind::Added, None, "資料/使い方ガイド.txt")]
        );
    }

    #[test]
    fn path_history_shows_a_resolved_merge_against_its_first_parent() {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "other"]);
        commit(dir.path(), "README.md", "theirs");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "README.md", "ours");
        let repo = Repository::discover(dir.path()).unwrap();
        assert!(
            repo.run_operation(&Operation::Merge {
                rev: "other".into()
            })
            .is_err()
        );
        write(dir.path(), "README.md", "Initial commit\nours\ntheirs\n");
        git(dir.path(), &["add", "README.md"]);
        git(dir.path(), &["commit", "-q", "-m", "Merge"]);

        let history = file_history(&repo, "README.md");

        assert_eq!(history.commits()[0].subject(), "Merge");
        assert!(history.commits()[0].is_merge());
        assert_eq!(
            history_files(&history, 0),
            [(ChangeKind::Modified, None, "README.md")]
        );
        let mut rest = subjects(&history)[1..].to_vec();
        rest.sort_unstable();
        assert_eq!(rest, ["Initial commit", "ours", "theirs"]);
        let patch = history_patch(&repo, &history, 0);
        assert!(has_line(&patch, "+theirs"), "{patch}");
        assert!(has_line(&patch, " ours"), "{patch}");
    }

    #[test]
    fn path_history_works_when_a_subdirectory_is_open() {
        let dir = init();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        commit(dir.path(), "sub/a.txt", "Add a");
        let repo = discover_sub(dir.path());
        let target = repo.repo_path(&dir.path().join("sub/a.txt")).unwrap();

        let history = file_history(&repo, &target);

        assert_eq!(subjects(&history), ["Add a"]);
        let patch = history_patch(&repo, &history, 0);
        assert!(has_line(&patch, "+Add a"), "{patch}");
    }

    #[test]
    fn path_history_keeps_the_first_commit_whatever_the_users_log_settings_are() {
        let root = tempfile::tempdir().unwrap();
        git(root.path(), &["init", "-q", "-b", "main"]);
        std::fs::create_dir(root.path().join("d")).unwrap();
        write(root.path(), "d/a.txt", "a\n");
        git(root.path(), &["add", "."]);
        git(root.path(), &["commit", "-q", "-m", "Root"]);
        git(root.path(), &["config", "log.showroot", "false"]);
        let repo = Repository::discover(root.path()).unwrap();

        for target in [
            HistoryTarget::new("d/a.txt", false),
            HistoryTarget::new("d", true),
        ] {
            let history = repo.path_history(&target, 10).unwrap();

            assert_eq!(subjects(&history), ["Root"], "{target:?}");
            assert_eq!(
                history_files(&history, 0),
                [(ChangeKind::Added, None, "d/a.txt")],
                "{target:?}"
            );
        }
    }

    #[test]
    fn operations_on_several_paths_touch_exactly_those_paths() {
        let dir = init();
        for file in ["a*.txt", "ab.txt", "b.txt"] {
            write(dir.path(), file, "1\n");
        }
        git(dir.path(), &["add", "."]);
        git(dir.path(), &["commit", "-q", "-m", "Add"]);
        for file in ["a*.txt", "ab.txt", "b.txt"] {
            write(dir.path(), file, "2\n");
        }
        let repo = Repository::discover(dir.path()).unwrap();
        let paths = vec!["a*.txt".to_owned(), "b.txt".to_owned()];
        let staged = || listed(repo.changes().unwrap().staged());

        repo.run_operation(&Operation::Stage {
            paths: paths.clone(),
        })
        .unwrap();
        assert_eq!(
            staged(),
            [
                (ChangeKind::Modified, "a*.txt".to_owned()),
                (ChangeKind::Modified, "b.txt".to_owned()),
            ]
        );

        repo.run_operation(&Operation::Unstage {
            paths: paths.clone(),
        })
        .unwrap();
        assert_eq!(staged(), []);

        repo.run_operation(&Operation::Discard { paths }).unwrap();
        assert_eq!(
            listed(repo.changes().unwrap().unstaged()),
            [(ChangeKind::Modified, "ab.txt".to_owned())]
        );
    }

    /// `scope` で読んだスナップショット。
    fn scoped(dir: &Path, scope: &LogScope) -> Snapshot {
        let repo = Repository::discover(dir).unwrap();
        repo.snapshot_of(scope, 50).unwrap()
    }

    /// 件名を並べ替えたもの。範囲に何が入るかだけを比べる。
    fn scoped_subjects(snapshot: &Snapshot) -> Vec<&str> {
        let mut subjects: Vec<&str> = snapshot.commits().iter().map(Commit::subject).collect();
        subjects.sort_unstable();
        subjects
    }

    fn scope_of(kind: RefKind, name: &str) -> LogScope {
        LogScope::Ref {
            kind,
            name: name.into(),
        }
    }

    /// `main` と、そこから分かれた `topic` に 1 件ずつコミットがあるリポジトリ。
    fn forked_repo() -> tempfile::TempDir {
        let dir = init();
        git(dir.path(), &["switch", "-q", "-c", "topic"]);
        commit(dir.path(), "topic.txt", "On topic");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "main.txt", "On main");
        dir
    }

    #[test]
    fn snapshot_of_head_reads_only_the_commits_of_the_current_branch() {
        let dir = forked_repo();

        let snapshot = scoped(dir.path(), &LogScope::Head);

        assert_eq!(scoped_subjects(&snapshot), ["Initial commit", "On main"]);
        assert_eq!(snapshot.scope(), &LogScope::Head);
        // ブランチの一覧は、範囲で絞らない。
        assert!(snapshot.local_branch("topic").is_some());
    }

    #[test]
    fn snapshot_of_a_ref_reads_only_what_the_branch_or_tag_reaches() {
        let dir = forked_repo();
        git(dir.path(), &["tag", "v1", "topic"]);
        git(
            dir.path(),
            &["update-ref", "refs/remotes/origin/topic", "topic"],
        );

        for (kind, name) in [
            (RefKind::LocalBranch, "topic"),
            (RefKind::RemoteBranch, "origin/topic"),
            (RefKind::Tag, "v1"),
        ] {
            let scope = scope_of(kind, name);

            let snapshot = scoped(dir.path(), &scope);

            assert_eq!(
                scoped_subjects(&snapshot),
                ["Initial commit", "On topic"],
                "{name}"
            );
            assert_eq!(snapshot.scope(), &scope);
        }
    }

    #[test]
    fn snapshot_of_a_ref_tells_apart_a_branch_a_tag_and_a_file_of_the_same_name() {
        let dir = init();
        commit(dir.path(), "a.txt", "Tagged");
        git(dir.path(), &["tag", "same"]);
        git(dir.path(), &["switch", "-q", "-c", "same"]);
        commit(dir.path(), "b.txt", "Branched");
        git(dir.path(), &["switch", "-q", "main"]);
        commit(dir.path(), "same", "Add the file");

        let branch = scoped(dir.path(), &scope_of(RefKind::LocalBranch, "same"));
        let tag = scoped(dir.path(), &scope_of(RefKind::Tag, "same"));

        assert_eq!(
            scoped_subjects(&branch),
            ["Branched", "Initial commit", "Tagged"]
        );
        assert_eq!(scoped_subjects(&tag), ["Initial commit", "Tagged"]);
    }

    #[test]
    fn snapshot_of_a_missing_ref_reads_everything() {
        let dir = forked_repo();

        for scope in [
            scope_of(RefKind::LocalBranch, "gone"),
            // 同じ名前でも、種類が違えば別のもの。
            scope_of(RefKind::Tag, "topic"),
        ] {
            let snapshot = scoped(dir.path(), &scope);

            assert_eq!(snapshot.scope(), &LogScope::All, "{scope:?}");
            assert_eq!(
                scoped_subjects(&snapshot),
                ["Initial commit", "On main", "On topic"]
            );
        }
    }

    #[test]
    fn snapshot_of_head_in_a_repository_without_commits_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);

        let snapshot = scoped(dir.path(), &LogScope::Head);

        assert_eq!(snapshot.commits(), []);
        assert_eq!(snapshot.scope(), &LogScope::Head);
    }

    #[test]
    fn snapshot_of_head_on_an_orphan_branch_is_empty_though_other_branches_have_commits() {
        let dir = init();
        git(dir.path(), &["switch", "-q", "--orphan", "empty"]);

        let snapshot = scoped(dir.path(), &LogScope::Head);

        assert_eq!(snapshot.commits(), []);
    }

    #[test]
    fn full_path_is_the_inverse_of_repo_path_inside_and_outside_the_open_directory() {
        let dir = init();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let sub = dir.path().join("sub");
        let repo = Repository::discover(&sub).unwrap();

        // 開いたディレクトリの中は、開いたときのパスの形で返る。
        assert_eq!(repo.full_path("sub/a/b.txt"), sub.join("a/b.txt"));
        assert_eq!(
            repo.repo_path(&repo.full_path("sub/a/b.txt")),
            Some("sub/a/b.txt".to_owned())
        );
        // 外は、作業ツリーの最上位（シンボリックリンクを解決した形）から数える。
        let top = dir.path().canonicalize().unwrap();
        for outside in ["README.md", "subway/c.txt"] {
            let full = repo.full_path(outside);
            assert_eq!(full.canonicalize().unwrap_or(full), top.join(outside));
        }
    }

    #[test]
    fn full_path_from_the_top_joins_the_open_directory() {
        let dir = init();
        let repo = Repository::discover(dir.path()).unwrap();

        assert_eq!(repo.full_path("a/b.txt"), dir.path().join("a/b.txt"));
    }

    /// チェックアウトの後のフックが `script` を動かしている間に `quit` を呼ぶ。`script` は作業
    /// ツリーで動き、始まったら `pids` に番号を書くこと。操作の結果を返す。
    fn quit_during_checkout(
        dir: &Path,
        script: &str,
        quit: impl FnOnce(&Shutdown),
    ) -> super::Result<String> {
        git(dir, &["branch", "topic"]);
        write_hook(dir, "post-checkout", script);
        let repo = Repository::discover(dir).unwrap();
        let shutdown = Shutdown::default();
        std::thread::scope(|scope| {
            let operation = scope.spawn(|| {
                repo.perform(
                    &Operation::Checkout {
                        branch: "topic".into(),
                    },
                    &shutdown,
                )
            });
            wait_for_pids(&dir.join("pids"));
            quit(&shutdown);
            operation.join().unwrap()
        })
    }

    #[test]
    fn quitting_waits_for_a_running_operation() {
        let dir = init();
        let script =
            "echo $$ > tmp; mv tmp pids; while [ ! -e go ]; do sleep 0.01; done; echo > done";
        let result = quit_during_checkout(dir.path(), script, |shutdown| {
            assert!(!shutdown.is_idle());
            std::fs::write(dir.path().join("go"), "").unwrap();
            shutdown.finish();
        });
        result.unwrap();
        assert!(dir.path().join("done").exists());
    }

    #[test]
    fn a_hook_has_no_terminal_to_wait_for() {
        let dir = init();
        // 端末から動かしたテストでも止まらないよう、読まずに、開けるかだけを試す。
        let script = "if (: < /dev/tty) 2> /dev/null; then echo opened; else echo refused; fi > tty; \
                      echo $$ > tmp; mv tmp pids; while [ ! -e go ]; do sleep 0.01; done";
        let result = quit_during_checkout(dir.path(), script, |_| {
            let hook = wait_for_pids(&dir.path().join("pids"))[0];
            let session = getsid(Some(hook)).unwrap();
            let group = getpgid(Some(hook)).unwrap();
            std::fs::write(dir.path().join("go"), "").unwrap();
            // 端末のないところで動かしたテストでも、切り離したことを確かめる。
            assert_ne!(session, getsid(None).unwrap());
            assert_eq!(session, group);
        });
        result.unwrap();
        let tty = std::fs::read_to_string(dir.path().join("tty")).unwrap();
        assert_eq!(tty.trim(), "refused");
    }

    #[test]
    fn quitting_stops_an_operation_that_does_not_end_without_leaving_a_lock() {
        let dir = init();
        let script = r#"sleep 60 & echo "$$ $!" > tmp; mv tmp pids; wait"#;
        let result = quit_during_checkout(dir.path(), script, Shutdown::finish);
        assert!(result.is_err());
        wait_until_gone(&wait_for_pids(&dir.path().join("pids")));
        assert!(!dir.path().join(".git/index.lock").exists());
    }
}

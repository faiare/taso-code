//! リポジトリを変える操作。

use super::PartialStage;
use super::conflict::Side;
use super::ongoing::OngoingKind;
use super::rebase_plan::RebasePlan;
use crate::localization::{tr, tr_format};

/// `reset` で、作業ツリーとインデックスをどこまで戻すか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    /// HEAD だけを動かす。変更はインデックスに残る。
    Soft,
    /// HEAD とインデックスを動かす。変更は作業ツリーに残る。
    Mixed,
    /// 作業ツリーの変更も捨てる。
    Hard,
}

/// 利用者が選ぶ Git の操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    /// ローカルブランチに切り替える。
    Checkout {
        branch: String,
    },
    /// リモートブランチを追うローカルブランチ `local` を作って切り替える。
    CheckoutRemote {
        remote_branch: String,
        local: String,
    },
    /// コミットを直接チェックアウトする（ブランチを離れる）。
    CheckoutRevision {
        rev: String,
    },
    CreateBranch {
        name: String,
        start: String,
        checkout: bool,
    },
    RenameBranch {
        from: String,
        to: String,
    },
    DeleteBranch {
        name: String,
        force: bool,
    },
    /// リモートのブランチを消す。`name` はリモートでの名前。
    DeleteRemoteBranch {
        remote: String,
        name: String,
    },
    /// `rev` を今のブランチにマージする。
    Merge {
        rev: String,
    },
    /// 今のブランチを `onto` の上にリベースする。
    Rebase {
        onto: String,
    },
    /// 今のブランチのコミットを、計画のとおりに書き換える。
    InteractiveRebase(RebasePlan),
    /// ローカルブランチをプッシュする。`set_upstream` なら上流にも設定する。
    Push {
        branch: String,
        remote: String,
        set_upstream: bool,
    },
    /// 今のブランチに上流の変更を取り込む。
    Pull,
    /// チェックアウトしていないローカルブランチ `branch` を、`remote` の `upstream`（リモートでの名前）
    /// まで早送りする。上流がローカルのブランチなら、`remote` は `.`。
    UpdateBranch {
        branch: String,
        remote: String,
        upstream: String,
    },
    /// すべてのリモートから取ってくる。
    Fetch,
    CreateTag {
        name: String,
        rev: String,
    },
    CherryPick {
        rev: String,
    },
    Revert {
        rev: String,
    },
    Reset {
        rev: String,
        mode: ResetMode,
    },
    /// ファイルか、ディレクトリの中の変更をステージする。競合は解決済みになる。
    Stage {
        paths: Vec<String>,
    },
    /// ステージを取り消す。変更は作業ツリーに残る。名前の変更なら、元のパスも渡す。
    Unstage {
        paths: Vec<String>,
    },
    /// 比較で選んだ行だけをステージする、またはステージを取り消す。
    StageLines(PartialStage),
    /// 作業ツリーの変更を捨てて、インデックスの中身に戻す。
    Discard {
        paths: Vec<String>,
    },
    /// ステージ済みの変更をコミットする。`amend` は、直すコミット。HEAD がそれから動いていたら
    /// 失敗する。
    Commit {
        message: String,
        amend: Option<String>,
    },
    /// 変更をスタッシュに移す。
    StashPush {
        message: String,
        include_untracked: bool,
    },
    /// スタッシュを作業ツリーに戻す。`oid` はスタッシュのコミット。番号はほかの操作でずれる。
    StashApply {
        oid: String,
    },
    /// 作業ツリーに戻せたら、スタッシュを消す。
    StashPop {
        oid: String,
    },
    StashDrop {
        oid: String,
    },
    /// 競合を解決し終えた、途中の操作を続ける。
    Continue(OngoingKind),
    /// 途中の操作をやめて、始める前の状態に戻す。
    Abort(OngoingKind),
    /// 競合しているファイルを、`side` の版（なければ削除）で解決する。`fingerprint` は、選んだときに
    /// 見せていた作業ツリーのファイルのもの。
    TakeSide {
        path: String,
        side: Side,
        fingerprint: Option<u64>,
    },
}

impl Operation {
    /// 途中で競合して止まることがあるか。
    pub fn may_conflict(&self) -> bool {
        matches!(
            self,
            Self::Merge { .. }
                | Self::Rebase { .. }
                | Self::InteractiveRebase(_)
                | Self::Pull
                | Self::CherryPick { .. }
                | Self::Revert { .. }
                | Self::StashApply { .. }
                | Self::StashPop { .. }
                | Self::Continue(_)
        )
    }

    /// `git` に渡す引数。名前やリビジョンは `--` の後か、オプションと取り違えない位置に置く。
    #[expect(clippy::too_many_lines, reason = "操作ごとに引数を並べるだけ")]
    pub fn args(&self) -> Vec<String> {
        let args: Vec<&str> = match self {
            Self::Checkout { branch } => vec!["switch", "--no-guess", "--", branch],
            Self::CheckoutRemote {
                remote_branch,
                local,
            } => vec!["switch", "--create", local, "--track", remote_branch],
            Self::CheckoutRevision { rev } => vec!["switch", "--detach", rev],
            Self::CreateBranch {
                name,
                start,
                checkout: true,
            } => vec!["switch", "--create", name, start],
            Self::CreateBranch {
                name,
                start,
                checkout: false,
            } => vec!["branch", "--", name, start],
            Self::RenameBranch { from, to } => vec!["branch", "--move", "--", from, to],
            Self::DeleteBranch { name, force } => {
                vec!["branch", if *force { "-D" } else { "-d" }, "--", name]
            }
            Self::DeleteRemoteBranch { remote, name } => {
                return vec![
                    "push".into(),
                    "--".into(),
                    remote.clone(),
                    format!(":refs/heads/{name}"),
                ];
            }
            Self::Merge { rev } => vec!["merge", "--no-edit", rev],
            Self::Rebase { onto } => vec!["rebase", onto],
            // 手順の渡し方も要るので、`Repository::rebase_interactively` が決める。
            Self::InteractiveRebase(_) => vec!["rebase", "--interactive"],
            Self::Push {
                branch,
                remote,
                set_upstream,
            } => {
                let mut args = vec!["push".to_owned()];
                if *set_upstream {
                    args.push("--set-upstream".into());
                }
                args.extend(["--".into(), remote.clone(), branch.clone()]);
                return args;
            }
            Self::Pull => vec!["pull", "--no-edit"],
            // `+` を付けないので、早送りできなければ `git` が断る。取ってくる先がローカルの
            // ブランチなので、利用者の設定（`fetch.prune`）で消させない。
            Self::UpdateBranch {
                branch,
                remote,
                upstream,
            } => {
                return vec![
                    "fetch".into(),
                    "--no-prune".into(),
                    "--".into(),
                    remote.clone(),
                    format!("refs/heads/{upstream}:refs/heads/{branch}"),
                ];
            }
            Self::Fetch => vec!["fetch", "--all", "--prune"],
            Self::CreateTag { name, rev } => vec!["tag", "--", name, rev],
            Self::CherryPick { rev } => vec!["cherry-pick", rev],
            Self::Revert { rev } => vec!["revert", "--no-edit", rev],
            Self::Reset { rev, mode } => vec![
                "reset",
                match mode {
                    ResetMode::Soft => "--soft",
                    ResetMode::Mixed => "--mixed",
                    ResetMode::Hard => "--hard",
                },
                rev,
                "--",
            ],
            Self::Stage { paths } => with_paths(&["add"], paths),
            Self::Unstage { paths } => with_paths(&["reset", "--quiet"], paths),
            // パッチは `Repository::perform` が作り、標準入力に渡す。空白についての利用者の設定に、
            // 中身を変えさせない。
            Self::StageLines(part) => {
                let mut args = vec![
                    "apply",
                    "--cached",
                    "--whitespace=nowarn",
                    "--no-ignore-whitespace",
                ];
                if part.is_unstaging() {
                    args.push("--reverse");
                }
                args.push("-");
                args
            }
            Self::Discard { paths } => with_paths(&["restore", "--worktree"], paths),
            // 打った文をそのまま使う（`#` で始まる行も、利用者の設定で消させない）。
            Self::Commit { amend, .. } => {
                let mut args = vec!["commit", "--quiet", "--file=-", "--cleanup=whitespace"];
                if amend.is_some() {
                    args.push("--amend");
                }
                args
            }
            Self::StashPush {
                message,
                include_untracked,
            } => return stash_push_args(message, *include_untracked),
            // 取り出しは適用から始め、できたときだけ `Repository::perform` が消す。
            Self::StashApply { oid } | Self::StashPop { oid } => {
                vec!["stash", "apply", "--quiet", oid]
            }
            // 消す番号は、`Repository::perform` が直前に調べて足す。
            Self::StashDrop { .. } => vec!["stash", "drop", "--quiet"],
            Self::Continue(kind) => kind.continue_args().to_vec(),
            Self::Abort(kind) => kind.abort_args().to_vec(),
            // 版があるかで変わるので、`Repository::take_side` が決める。
            Self::TakeSide { path, .. } => vec!["--literal-pathspecs", "add", "--", path],
        };
        args.into_iter().map(str::to_owned).collect()
    }

    /// `git` の標準入力に渡すもの。
    pub(super) fn input(&self) -> Option<&str> {
        match self {
            Self::Commit { message, .. } => Some(message),
            _ => None,
        }
    }

    /// 実行中に出す説明。
    #[expect(clippy::too_many_lines, reason = "操作ごとに 1 つの文を並べるだけ")]
    pub fn progress_label(&self) -> String {
        match self {
            Self::Checkout { branch } => tr_format!(
                "{branch} をチェックアウトしています…",
                "Checking out {branch}…",
                "{branch} 체크아웃 중…"
            ),
            Self::CheckoutRemote { remote_branch, .. } => tr_format!(
                "{remote_branch} をチェックアウトしています…",
                "Checking out {remote_branch}…",
                "{remote_branch} 체크아웃 중…"
            ),
            Self::CheckoutRevision { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をチェックアウトしています…",
                    "Checking out {rev}…",
                    "{rev} 체크아웃 중…"
                )
            }
            Self::CreateBranch { name, .. } => tr_format!(
                "ブランチ {name} を作っています…",
                "Creating branch {name}…",
                "브랜치 {name} 만드는 중…"
            ),
            Self::RenameBranch { from, .. } => tr_format!(
                "{from} の名前を変えています…",
                "Renaming {from}…",
                "{from} 이름 변경 중…"
            ),
            Self::DeleteBranch { name, .. } => tr_format!(
                "{name} を削除しています…",
                "Deleting {name}…",
                "{name} 삭제 중…"
            ),
            Self::DeleteRemoteBranch { remote, name } => tr_format!(
                "{remote}/{name} を削除しています…",
                "Deleting {remote}/{name}…",
                "{remote}/{name} 삭제 중…"
            ),
            Self::Merge { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をマージしています…",
                    "Merging {rev}…",
                    "{rev} 병합 중…"
                )
            }
            Self::Rebase { onto } => {
                let onto = short_rev(onto);
                tr_format!(
                    "{onto} にリベースしています…",
                    "Rebasing onto {onto}…",
                    "{onto}(으)로 리베이스 중…"
                )
            }
            Self::InteractiveRebase(_) => tr!(
                "コミットを書き換えています…",
                "Rewriting commits…",
                "커밋을 다시 쓰는 중…"
            )
            .to_owned(),
            Self::Push { branch, .. } => tr_format!(
                "{branch} をプッシュしています…",
                "Pushing {branch}…",
                "{branch} 푸시 중…"
            ),
            Self::Pull => tr!("プルしています…", "Pulling…", "풀 중…").to_owned(),
            Self::UpdateBranch { branch, .. } => tr_format!(
                "{branch} を更新しています…",
                "Updating {branch}…",
                "{branch} 업데이트 중…"
            ),
            Self::Fetch => tr!("フェッチしています…", "Fetching…", "페치 중…").to_owned(),
            Self::CreateTag { name, .. } => tr_format!(
                "タグ {name} を作っています…",
                "Creating tag {name}…",
                "태그 {name} 만드는 중…"
            ),
            Self::CherryPick { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をチェリーピックしています…",
                    "Cherry-picking {rev}…",
                    "{rev} 체리픽 중…"
                )
            }
            Self::Revert { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} を元に戻しています…",
                    "Reverting {rev}…",
                    "{rev} 되돌리는 중…"
                )
            }
            Self::Reset { rev, .. } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} にリセットしています…",
                    "Resetting to {rev}…",
                    "{rev}(으)로 재설정 중…"
                )
            }
            Self::Stage { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}をステージしています…",
                    "Staging {files}…",
                    "{files} 스테이지 중…"
                )
            }
            Self::Unstage { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}をアンステージしています…",
                    "Unstaging {files}…",
                    "{files} 스테이지 해제 중…"
                )
            }
            Self::StageLines(part) => {
                let path = part.path();
                if part.is_unstaging() {
                    tr_format!(
                        "{path} の一部をアンステージしています…",
                        "Unstaging part of {path}…",
                        "{path} 일부 스테이지 해제 중…"
                    )
                } else {
                    tr_format!(
                        "{path} の一部をステージしています…",
                        "Staging part of {path}…",
                        "{path} 일부 스테이지 중…"
                    )
                }
            }
            Self::Commit { .. } => tr!("コミットしています…", "Committing…", "커밋 중…").to_owned(),
            Self::StashPush { .. } => {
                tr!("スタッシュしています…", "Stashing changes…", "스태시 중…").to_owned()
            }
            Self::StashApply { .. } => tr!(
                "スタッシュを適用しています…",
                "Applying the stash…",
                "스태시 적용 중…"
            )
            .to_owned(),
            Self::StashPop { .. } => tr!(
                "スタッシュを取り出しています…",
                "Popping the stash…",
                "스태시 꺼내는 중…"
            )
            .to_owned(),
            Self::StashDrop { .. } => tr!(
                "スタッシュを削除しています…",
                "Deleting the stash…",
                "스태시 삭제 중…"
            )
            .to_owned(),
            Self::Continue(kind) => kind.continue_progress(),
            Self::Abort(kind) => kind.abort_progress(),
            Self::TakeSide { path, .. } => tr_format!(
                "{path} の競合を解決しています…",
                "Resolving {path}…",
                "{path} 충돌 해결 중…"
            ),
            Self::Discard { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}の変更を破棄しています…",
                    "Discarding changes to {files}…",
                    "{files}의 변경 사항 버리는 중…"
                )
            }
        }
    }

    /// 成功したときに出す説明。結果がファイルツリーなどにすぐ現れる操作なら `None`。
    #[expect(clippy::too_many_lines, reason = "操作ごとに 1 つの文を並べるだけ")]
    pub fn success_label(&self) -> Option<String> {
        let label = match self {
            Self::Checkout { branch } => tr_format!(
                "{branch} をチェックアウトしました",
                "Checked out {branch}",
                "{branch}을(를) 체크아웃했습니다"
            ),
            Self::CheckoutRemote { local, .. } => tr_format!(
                "{local} をチェックアウトしました",
                "Checked out {local}",
                "{local}을(를) 체크아웃했습니다"
            ),
            Self::CheckoutRevision { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をチェックアウトしました",
                    "Checked out {rev}",
                    "{rev}을(를) 체크아웃했습니다"
                )
            }
            Self::CreateBranch { name, .. } => tr_format!(
                "ブランチ {name} を作りました",
                "Created branch {name}",
                "브랜치 {name}을(를) 만들었습니다"
            ),
            Self::RenameBranch { from, to } => tr_format!(
                "{from} を {to} に名前を変えました",
                "Renamed {from} to {to}",
                "{from}의 이름을 {to}(으)로 변경했습니다"
            ),
            Self::DeleteBranch { name, .. } => tr_format!(
                "{name} を削除しました",
                "Deleted {name}",
                "{name}을(를) 삭제했습니다"
            ),
            Self::DeleteRemoteBranch { remote, name } => tr_format!(
                "{remote}/{name} を削除しました",
                "Deleted {remote}/{name}",
                "{remote}/{name}을(를) 삭제했습니다"
            ),
            Self::Merge { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をマージしました",
                    "Merged {rev}",
                    "{rev}을(를) 병합했습니다"
                )
            }
            Self::Rebase { onto } => {
                let onto = short_rev(onto);
                tr_format!(
                    "{onto} にリベースしました",
                    "Rebased onto {onto}",
                    "{onto}(으)로 리베이스했습니다"
                )
            }
            Self::InteractiveRebase(_) => tr!(
                "コミットを書き換えました",
                "Rewrote the commits",
                "커밋을 다시 썼습니다"
            )
            .to_owned(),
            Self::Push { branch, remote, .. } => tr_format!(
                "{branch} を {remote} にプッシュしました",
                "Pushed {branch} to {remote}",
                "{branch}을(를) {remote}에 푸시했습니다"
            ),
            Self::Pull => tr!("プルしました", "Pulled", "풀했습니다").to_owned(),
            Self::UpdateBranch { branch, .. } => tr_format!(
                "{branch} を更新しました",
                "Updated {branch}",
                "{branch}을(를) 업데이트했습니다"
            ),
            Self::Fetch => tr!("フェッチしました", "Fetched", "페치했습니다").to_owned(),
            Self::CreateTag { name, .. } => tr_format!(
                "タグ {name} を作りました",
                "Created tag {name}",
                "태그 {name}을(를) 만들었습니다"
            ),
            Self::CherryPick { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をチェリーピックしました",
                    "Cherry-picked {rev}",
                    "{rev}을(를) 체리픽했습니다"
                )
            }
            Self::Revert { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} を元に戻すコミットを作りました",
                    "Created a commit that reverts {rev}",
                    "{rev}을(를) 되돌리는 커밋을 만들었습니다"
                )
            }
            Self::Reset { rev, .. } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} にリセットしました",
                    "Reset to {rev}",
                    "{rev}(으)로 재설정했습니다"
                )
            }
            Self::Commit { amend: None, .. } => {
                tr!("コミットしました", "Committed", "커밋했습니다").to_owned()
            }
            Self::Commit { .. } => tr!(
                "直前のコミットを直しました",
                "Amended the last commit",
                "마지막 커밋을 수정했습니다"
            )
            .to_owned(),
            Self::StashPush { .. } => tr!(
                "変更をスタッシュしました",
                "Stashed the changes",
                "변경 사항을 스태시했습니다"
            )
            .to_owned(),
            Self::StashApply { .. } => tr!(
                "スタッシュを適用しました",
                "Applied the stash",
                "스태시를 적용했습니다"
            )
            .to_owned(),
            Self::StashPop { .. } => tr!(
                "スタッシュを取り出しました",
                "Popped the stash",
                "스태시를 꺼냈습니다"
            )
            .to_owned(),
            Self::StashDrop { .. } => tr!(
                "スタッシュを削除しました",
                "Deleted the stash",
                "스태시를 삭제했습니다"
            )
            .to_owned(),
            Self::Continue(kind) => kind.continue_success(),
            Self::Abort(kind) => kind.abort_success(),
            Self::Discard { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}の変更を破棄しました",
                    "Discarded changes to {files}",
                    "{files}의 변경 사항을 버렸습니다"
                )
            }
            Self::Stage { .. }
            | Self::Unstage { .. }
            | Self::StageLines(_)
            | Self::TakeSide { .. } => return None,
        };
        Some(label)
    }

    /// 失敗したときの知らせの題。
    #[expect(clippy::too_many_lines, reason = "操作ごとに 1 つの文を並べるだけ")]
    pub fn failure_label(&self) -> String {
        match self {
            Self::Checkout { branch } => tr_format!(
                "{branch} をチェックアウトできませんでした",
                "Couldn't check out {branch}",
                "{branch}을(를) 체크아웃할 수 없습니다"
            ),
            Self::CheckoutRemote { remote_branch, .. } => tr_format!(
                "{remote_branch} をチェックアウトできませんでした",
                "Couldn't check out {remote_branch}",
                "{remote_branch}을(를) 체크아웃할 수 없습니다"
            ),
            Self::CheckoutRevision { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をチェックアウトできませんでした",
                    "Couldn't check out {rev}",
                    "{rev}을(를) 체크아웃할 수 없습니다"
                )
            }
            Self::CreateBranch { name, .. } => tr_format!(
                "ブランチ {name} を作れませんでした",
                "Couldn't create branch {name}",
                "브랜치 {name}을(를) 만들 수 없습니다"
            ),
            Self::RenameBranch { from, .. } => tr_format!(
                "{from} の名前を変えられませんでした",
                "Couldn't rename {from}",
                "{from}의 이름을 변경할 수 없습니다"
            ),
            Self::DeleteBranch { name, .. } => tr_format!(
                "{name} を削除できませんでした",
                "Couldn't delete {name}",
                "{name}을(를) 삭제할 수 없습니다"
            ),
            Self::DeleteRemoteBranch { remote, name } => tr_format!(
                "{remote}/{name} を削除できませんでした",
                "Couldn't delete {remote}/{name}",
                "{remote}/{name}을(를) 삭제할 수 없습니다"
            ),
            Self::Merge { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をマージできませんでした",
                    "Couldn't merge {rev}",
                    "{rev}을(를) 병합할 수 없습니다"
                )
            }
            Self::Rebase { onto } => {
                let onto = short_rev(onto);
                tr_format!(
                    "{onto} にリベースできませんでした",
                    "Couldn't rebase onto {onto}",
                    "{onto}(으)로 리베이스할 수 없습니다"
                )
            }
            Self::InteractiveRebase(_) => tr!(
                "コミットを書き換えられませんでした",
                "Couldn't rewrite the commits",
                "커밋을 다시 쓸 수 없습니다"
            )
            .to_owned(),
            Self::Push { branch, .. } => tr_format!(
                "{branch} をプッシュできませんでした",
                "Couldn't push {branch}",
                "{branch}을(를) 푸시할 수 없습니다"
            ),
            Self::Pull => {
                tr!("プルできませんでした", "Couldn't pull", "풀할 수 없습니다").to_owned()
            }
            Self::UpdateBranch { branch, .. } => tr_format!(
                "{branch} を更新できませんでした",
                "Couldn't update {branch}",
                "{branch}을(를) 업데이트할 수 없습니다"
            ),
            Self::Fetch => tr!(
                "フェッチできませんでした",
                "Couldn't fetch",
                "페치할 수 없습니다"
            )
            .to_owned(),
            Self::CreateTag { name, .. } => tr_format!(
                "タグ {name} を作れませんでした",
                "Couldn't create tag {name}",
                "태그 {name}을(를) 만들 수 없습니다"
            ),
            Self::CherryPick { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} をチェリーピックできませんでした",
                    "Couldn't cherry-pick {rev}",
                    "{rev}을(를) 체리픽할 수 없습니다"
                )
            }
            Self::Revert { rev } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} を元に戻せませんでした",
                    "Couldn't revert {rev}",
                    "{rev}을(를) 되돌릴 수 없습니다"
                )
            }
            Self::Reset { rev, .. } => {
                let rev = short_rev(rev);
                tr_format!(
                    "{rev} にリセットできませんでした",
                    "Couldn't reset to {rev}",
                    "{rev}(으)로 재설정할 수 없습니다"
                )
            }
            Self::Stage { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}をステージできませんでした",
                    "Couldn't stage {files}",
                    "{files}을(를) 스테이지할 수 없습니다"
                )
            }
            Self::Unstage { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}をアンステージできませんでした",
                    "Couldn't unstage {files}",
                    "{files}을(를) 스테이지 해제할 수 없습니다"
                )
            }
            Self::StageLines(part) => {
                let path = part.path();
                if part.is_unstaging() {
                    tr_format!(
                        "{path} の一部をアンステージできませんでした",
                        "Couldn't unstage part of {path}",
                        "{path}의 일부를 스테이지 해제할 수 없습니다"
                    )
                } else {
                    tr_format!(
                        "{path} の一部をステージできませんでした",
                        "Couldn't stage part of {path}",
                        "{path}의 일부를 스테이지할 수 없습니다"
                    )
                }
            }
            Self::Commit { .. } => tr!(
                "コミットできませんでした",
                "Couldn't commit",
                "커밋할 수 없습니다"
            )
            .to_owned(),
            Self::StashPush { .. } => tr!(
                "スタッシュできませんでした",
                "Couldn't stash the changes",
                "스태시할 수 없습니다"
            )
            .to_owned(),
            Self::StashApply { .. } => tr!(
                "スタッシュを適用できませんでした",
                "Couldn't apply the stash",
                "스태시를 적용할 수 없습니다"
            )
            .to_owned(),
            Self::StashPop { .. } => tr!(
                "スタッシュを取り出せませんでした",
                "Couldn't pop the stash",
                "스태시를 꺼낼 수 없습니다"
            )
            .to_owned(),
            Self::StashDrop { .. } => tr!(
                "スタッシュを削除できませんでした",
                "Couldn't delete the stash",
                "스태시를 삭제할 수 없습니다"
            )
            .to_owned(),
            Self::Continue(kind) => kind.continue_failure(),
            Self::Abort(kind) => kind.abort_failure(),
            Self::TakeSide { path, .. } => tr_format!(
                "{path} の競合を解決できませんでした",
                "Couldn't resolve {path}",
                "{path}의 충돌을 해결할 수 없습니다"
            ),
            Self::Discard { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}の変更を破棄できませんでした",
                    "Couldn't discard changes to {files}",
                    "{files}의 변경 사항을 버릴 수 없습니다"
                )
            }
        }
    }
}

/// 変更をスタッシュに移す引数。
fn stash_push_args(message: &str, include_untracked: bool) -> Vec<String> {
    let mut args = vec!["stash".to_owned(), "push".into()];
    if include_untracked {
        args.push("--include-untracked".into());
    }
    // `stash` は、メッセージを引数でしか受け取らない。
    if !message.is_empty() {
        args.push(format!("--message={message}"));
    }
    args
}

/// パスを受ける `command` の引数。パスに含まれる `*` などを、パターンとして読ませない。
fn with_paths<'a>(command: &[&'a str], paths: &'a [String]) -> Vec<&'a str> {
    let mut args = vec!["--literal-pathspecs"];
    args.extend(command);
    args.push("--");
    args.extend(paths.iter().map(String::as_str));
    args
}

/// 説明に出す、パスの並びの短い書き方。日本語では、すぐ後に助詞を続ける。
fn summarize(paths: &[String]) -> String {
    match paths {
        [] => String::new(),
        [path] => tr_format!("{path} ", "{path}", "{path}"),
        [first, rest @ ..] => {
            let others = rest.len();
            tr_format!(
                "{first} など",
                "{first} and {others} more",
                "{first} 외 {others}개"
            )
        }
    }
}

/// 表示に使う短い書き方。コミットハッシュなら先頭 8 文字に縮め、`refs/tags/` からの名前なら
/// タグの名前だけにする。ブランチ名などはそのまま。
pub fn short_rev(rev: &str) -> &str {
    if rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        super::log::short(rev)
    } else {
        rev.strip_prefix("refs/tags/").unwrap_or(rev)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::{Operation, ResetMode};
    use crate::localization::{self, Language};
    use crate::settings::Settings;

    #[test]
    fn names_from_the_user_cannot_become_options() {
        let op = Operation::Checkout {
            branch: "-f".into(),
        };
        assert_eq!(op.args(), ["switch", "--no-guess", "--", "-f"]);
        let op = Operation::DeleteBranch {
            name: "--all".into(),
            force: true,
        };
        assert_eq!(op.args(), ["branch", "-D", "--", "--all"]);
        let op = Operation::Push {
            branch: "main".into(),
            remote: "origin".into(),
            set_upstream: true,
        };
        assert_eq!(
            op.args(),
            ["push", "--set-upstream", "--", "origin", "main"]
        );
    }

    #[test]
    fn delete_remote_branch_pushes_an_empty_source() {
        let op = Operation::DeleteRemoteBranch {
            remote: "origin".into(),
            name: "feature/x".into(),
        };
        assert_eq!(op.args(), ["push", "--", "origin", ":refs/heads/feature/x"]);
    }

    #[test]
    fn update_branch_fetches_into_the_local_branch_without_forcing_or_pruning() {
        let op = Operation::UpdateBranch {
            branch: "topic".into(),
            remote: "origin".into(),
            upstream: "feature/x".into(),
        };
        assert_eq!(
            op.args(),
            [
                "fetch",
                "--no-prune",
                "--",
                "origin",
                "refs/heads/feature/x:refs/heads/topic"
            ]
        );
    }

    #[test]
    fn reset_passes_the_mode() {
        let op = Operation::Reset {
            rev: "abc".into(),
            mode: ResetMode::Hard,
        };
        assert_eq!(op.args(), ["reset", "--hard", "abc", "--"]);
    }

    #[test]
    fn labels_shorten_commit_hashes() {
        let op = Operation::CherryPick {
            rev: "0123456789abcdef0123456789abcdef01234567".into(),
        };
        assert_eq!(op.progress_label(), "01234567 をチェリーピックしています…");
        let op = Operation::Merge {
            rev: "feature/x".into(),
        };
        assert_eq!(
            op.success_label().as_deref(),
            Some("feature/x をマージしました")
        );
    }

    #[test]
    fn file_operations_read_the_path_literally_and_after_the_separator() {
        // オプションにも、パターンにも見える名前。
        let path = "-*[a]?".to_owned();
        for (operation, command) in [
            (
                Operation::Stage {
                    paths: vec![path.clone()],
                },
                &["add"][..],
            ),
            (
                Operation::Unstage {
                    paths: vec![path.clone(), ":(top)".into()],
                },
                &["reset", "--quiet"][..],
            ),
            (
                Operation::Discard {
                    paths: vec![path.clone()],
                },
                &["restore", "--worktree"][..],
            ),
        ] {
            let args = operation.args();
            let separator = args.iter().position(|arg| arg == "--").unwrap();

            assert_eq!(args[0], "--literal-pathspecs", "{args:?}");
            assert_eq!(args[1..separator], *command, "{args:?}");
            assert_eq!(args[separator + 1], path, "{args:?}");
        }
    }

    #[test]
    fn operations_on_several_paths_pass_all_of_them_and_name_the_first() {
        let paths = vec!["a.txt".to_owned(), "b.txt".to_owned()];
        for (operation, progress, success) in [
            (
                Operation::Stage {
                    paths: paths.clone(),
                },
                "a.txt などをステージしています…",
                None,
            ),
            (
                Operation::Unstage {
                    paths: paths.clone(),
                },
                "a.txt などをアンステージしています…",
                None,
            ),
            (
                Operation::Discard {
                    paths: paths.clone(),
                },
                "a.txt などの変更を破棄しています…",
                Some("a.txt などの変更を破棄しました"),
            ),
        ] {
            assert!(operation.args().ends_with(&paths), "{operation:?}");
            assert_eq!(operation.progress_label(), progress);
            assert_eq!(operation.success_label().as_deref(), success);
        }
        let one = Operation::Discard {
            paths: vec!["a.txt".into()],
        };
        assert_eq!(one.progress_label(), "a.txt の変更を破棄しています…");
        assert_eq!(
            one.success_label().as_deref(),
            Some("a.txt の変更を破棄しました")
        );
    }

    #[test]
    fn a_commit_message_goes_to_the_standard_input_and_hooks_are_not_skipped() {
        let commit = |amend| Operation::Commit {
            message: "--amend\n\n# body".into(),
            amend,
        };
        let new = ["commit", "--quiet", "--file=-", "--cleanup=whitespace"];
        assert_eq!(commit(None).args(), new);
        assert_eq!(commit(None).input(), Some("--amend\n\n# body"));
        let amended = commit(Some("abc".into())).args();
        assert_eq!(amended[..4], new);
        assert_eq!(amended[4..], ["--amend"]);
        assert_eq!(Operation::Pull.input(), None);
    }

    #[test]
    fn a_stash_message_cannot_become_an_option() {
        let push = |message: &str, include_untracked| Operation::StashPush {
            message: message.into(),
            include_untracked,
        };
        assert_eq!(push("", false).args(), ["stash", "push"]);
        assert_eq!(
            push("--all", true).args(),
            ["stash", "push", "--include-untracked", "--message=--all"]
        );
    }

    #[test]
    fn failures_name_what_could_not_be_done() {
        assert_eq!(Operation::Pull.failure_label(), "プルできませんでした");
        let discard = Operation::Discard {
            paths: vec!["a.txt".into(), "b.txt".into()],
        };
        assert_eq!(
            discard.failure_label(),
            "a.txt などの変更を破棄できませんでした"
        );
    }

    #[gpui_kit::test]
    fn labels_count_the_other_paths_in_english_and_korean(cx: &mut TestAppContext) {
        let stage = |paths: &[&str]| Operation::Stage {
            paths: paths.iter().map(ToString::to_string).collect(),
        };
        let (one, three) = (stage(&["a.txt"]), stage(&["a.txt", "b.txt", "c.txt"]));
        cx.update(|cx| {
            Settings::init_with_file(None, cx);
            localization::follow_settings(cx);
        });
        cx.update(|cx| Settings::set_language(Some(Language::English), cx));
        assert_eq!(one.progress_label(), "Staging a.txt…");
        assert_eq!(three.progress_label(), "Staging a.txt and 2 more…");
        cx.update(|cx| Settings::set_language(Some(Language::Korean), cx));
        assert_eq!(three.progress_label(), "a.txt 외 2개 스테이지 중…");
    }
}

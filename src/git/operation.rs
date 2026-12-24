//! リポジトリを変える操作。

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
    /// ローカルブランチをプッシュする。`set_upstream` なら上流にも設定する。
    Push {
        branch: String,
        remote: String,
        set_upstream: bool,
    },
    /// 今のブランチに上流の変更を取り込む。
    Pull,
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
    /// 作業ツリーの変更を捨てて、インデックスの中身に戻す。
    Discard {
        paths: Vec<String>,
    },
}

impl Operation {
    /// `git` に渡す引数。名前やリビジョンは `--` の後か、オプションと取り違えない位置に置く。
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
            Self::Discard { paths } => with_paths(&["restore", "--worktree"], paths),
        };
        args.into_iter().map(str::to_owned).collect()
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
            Self::Push { branch, .. } => tr_format!(
                "{branch} をプッシュしています…",
                "Pushing {branch}…",
                "{branch} 푸시 중…"
            ),
            Self::Pull => tr!("プルしています…", "Pulling…", "풀 중…").to_owned(),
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
            Self::Push { branch, remote, .. } => tr_format!(
                "{branch} を {remote} にプッシュしました",
                "Pushed {branch} to {remote}",
                "{branch}을(를) {remote}에 푸시했습니다"
            ),
            Self::Pull => tr!("プルしました", "Pulled", "풀했습니다").to_owned(),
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
            Self::Discard { paths } => {
                let files = summarize(paths);
                tr_format!(
                    "{files}の変更を破棄しました",
                    "Discarded changes to {files}",
                    "{files}의 변경 사항을 버렸습니다"
                )
            }
            Self::Stage { .. } | Self::Unstage { .. } => return None,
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
            Self::Push { branch, .. } => tr_format!(
                "{branch} をプッシュできませんでした",
                "Couldn't push {branch}",
                "{branch}을(를) 푸시할 수 없습니다"
            ),
            Self::Pull => {
                tr!("プルできませんでした", "Couldn't pull", "풀할 수 없습니다").to_owned()
            }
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

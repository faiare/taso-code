//! リポジトリを変える操作。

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
    pub fn progress_label(&self) -> String {
        match self {
            Self::Checkout { branch } => format!("{branch} をチェックアウトしています…"),
            Self::CheckoutRemote { remote_branch, .. } => {
                format!("{remote_branch} をチェックアウトしています…")
            }
            Self::CheckoutRevision { rev } => {
                format!("{} をチェックアウトしています…", short_rev(rev))
            }
            Self::CreateBranch { name, .. } => format!("ブランチ {name} を作っています…"),
            Self::RenameBranch { from, .. } => format!("{from} の名前を変えています…"),
            Self::DeleteBranch { name, .. } => format!("{name} を削除しています…"),
            Self::DeleteRemoteBranch { remote, name } => {
                format!("{remote}/{name} を削除しています…")
            }
            Self::Merge { rev } => format!("{} をマージしています…", short_rev(rev)),
            Self::Rebase { onto } => format!("{} にリベースしています…", short_rev(onto)),
            Self::Push { branch, .. } => format!("{branch} をプッシュしています…"),
            Self::Pull => "プルしています…".to_owned(),
            Self::Fetch => "フェッチしています…".to_owned(),
            Self::CreateTag { name, .. } => format!("タグ {name} を作っています…"),
            Self::CherryPick { rev } => format!("{} をチェリーピックしています…", short_rev(rev)),
            Self::Revert { rev } => format!("{} を元に戻しています…", short_rev(rev)),
            Self::Reset { rev, .. } => format!("{} にリセットしています…", short_rev(rev)),
            Self::Stage { paths } => format!("{}をステージしています…", summarize(paths)),
            Self::Unstage { paths } => {
                format!("{}をアンステージしています…", summarize(paths))
            }
            Self::Discard { paths } => format!("{}の変更を破棄しています…", summarize(paths)),
        }
    }

    /// 成功したときに出す説明。結果がファイルツリーなどにすぐ現れる操作なら `None`。
    pub fn success_label(&self) -> Option<String> {
        let label = match self {
            Self::Checkout { branch } => format!("{branch} をチェックアウトしました"),
            Self::CheckoutRemote { local, .. } => format!("{local} をチェックアウトしました"),
            Self::CheckoutRevision { rev } => {
                format!("{} をチェックアウトしました", short_rev(rev))
            }
            Self::CreateBranch { name, .. } => format!("ブランチ {name} を作りました"),
            Self::RenameBranch { from, to } => format!("{from} を {to} に名前を変えました"),
            Self::DeleteBranch { name, .. } => format!("{name} を削除しました"),
            Self::DeleteRemoteBranch { remote, name } => format!("{remote}/{name} を削除しました"),
            Self::Merge { rev } => format!("{} をマージしました", short_rev(rev)),
            Self::Rebase { onto } => format!("{} にリベースしました", short_rev(onto)),
            Self::Push { branch, remote, .. } => format!("{branch} を {remote} にプッシュしました"),
            Self::Pull => "プルしました".to_owned(),
            Self::Fetch => "フェッチしました".to_owned(),
            Self::CreateTag { name, .. } => format!("タグ {name} を作りました"),
            Self::CherryPick { rev } => format!("{} をチェリーピックしました", short_rev(rev)),
            Self::Revert { rev } => format!("{} を元に戻すコミットを作りました", short_rev(rev)),
            Self::Reset { rev, .. } => format!("{} にリセットしました", short_rev(rev)),
            Self::Discard { paths } => format!("{}の変更を破棄しました", summarize(paths)),
            Self::Stage { .. } | Self::Unstage { .. } => return None,
        };
        Some(label)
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

/// 説明に出す、パスの並びの短い書き方。すぐ後に助詞を続ける。
fn summarize(paths: &[String]) -> String {
    match paths {
        [] => String::new(),
        [path] => format!("{path} "),
        [first, ..] => format!("{first} など"),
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
    use super::{Operation, ResetMode};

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
}

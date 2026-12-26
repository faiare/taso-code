//! Git の操作の前に出すダイアログ（名前の入力と、取り消せない操作の確認）。

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::{App, Entity, ParentElement as _, SharedString, Window};

use crate::git::{Operation, ResetMode, Rollback, UnmergedBranch, short_rev};
use crate::git_state::GitState;
use crate::localization::{plural, tr, tr_format};
use crate::name_dialog::{self, NamePrompt};

/// ブランチ・タグの名前を入れるダイアログを開く。`checkout` は、作った後に切り替えるかの
/// 最初の値。`None` なら選ばせない。
fn prompt_name(
    title: impl Into<SharedString>,
    initial: &str,
    ok_label: &'static str,
    checkout: Option<bool>,
    submit: impl Fn(String, bool, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    name_dialog::open(
        NamePrompt {
            title: title.into(),
            initial: initial.to_owned(),
            selected: None,
            ok_label,
            checkbox: checkout.map(|checkout| {
                (
                    tr!(
                        "作ったブランチをチェックアウトする",
                        "Check out the new branch",
                        "만든 브랜치 체크아웃"
                    ),
                    checkout,
                )
            }),
            blank: None,
        },
        move |name, checkout, _, cx| {
            if name.contains(char::is_whitespace) {
                return Err(tr!(
                    "名前に空白は使えません",
                    "A name can't contain spaces",
                    "이름에 공백을 사용할 수 없습니다"
                )
                .into());
            }
            submit(name.to_owned(), checkout, cx);
            Ok(())
        },
        window,
        cx,
    );
}

/// 変更をスタッシュするダイアログ。`include_untracked` は、追跡していないファイルを含めるかの
/// 最初の値。
pub fn stash(
    include_untracked: bool,
    submit: impl Fn(Operation, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    name_dialog::open(
        NamePrompt {
            title: tr!("変更をスタッシュ", "Stash changes", "변경 사항 스태시").into(),
            initial: String::new(),
            selected: None,
            ok_label: tr!("スタッシュ", "Stash", "스태시"),
            checkbox: Some((
                tr!(
                    "追跡していないファイルも含める",
                    "Include untracked files",
                    "추적되지 않는 파일도 포함"
                ),
                include_untracked,
            )),
            blank: Some(|| {
                tr!(
                    "メッセージ（省略できます）",
                    "Message (optional)",
                    "메시지(선택 사항)"
                )
            }),
        },
        move |message, include_untracked, window, cx| {
            let operation = Operation::StashPush {
                message: message.to_owned(),
                include_untracked,
            };
            submit(operation, window, cx);
            Ok(())
        },
        window,
        cx,
    );
}

/// `start` から新しいブランチを作るダイアログ。
pub fn new_branch(state: Entity<GitState>, start: String, window: &mut Window, cx: &mut App) {
    let from = short_rev(&start);
    prompt_name(
        tr_format!(
            "{from} から新しいブランチを作る",
            "New branch from {from}",
            "{from}에서 새 브랜치 만들기"
        ),
        "",
        tr!("作成", "Create", "만들기"),
        Some(true),
        move |name, checkout, cx| {
            state.update(cx, |state, cx| {
                state.run(
                    Operation::CreateBranch {
                        name,
                        start: start.clone(),
                        checkout,
                    },
                    cx,
                );
            });
        },
        window,
        cx,
    );
}

pub fn rename_branch(state: Entity<GitState>, from: String, window: &mut Window, cx: &mut App) {
    prompt_name(
        tr_format!(
            "{from} の名前を変える",
            "Rename {from}",
            "{from} 이름 바꾸기"
        ),
        &from.clone(),
        tr!("名前を変更", "Rename", "이름 바꾸기"),
        None,
        move |to, _, cx| {
            state.update(cx, |state, cx| {
                state.run(
                    Operation::RenameBranch {
                        from: from.clone(),
                        to,
                    },
                    cx,
                );
            });
        },
        window,
        cx,
    );
}

pub fn new_tag(state: Entity<GitState>, rev: String, window: &mut Window, cx: &mut App) {
    let tagged = short_rev(&rev);
    prompt_name(
        tr_format!(
            "{tagged} にタグを付ける",
            "New tag at {tagged}",
            "{tagged}에 태그 만들기"
        ),
        "",
        tr!("作成", "Create", "만들기"),
        None,
        move |name, _, cx| {
            state.update(cx, |state, cx| {
                state.run(
                    Operation::CreateTag {
                        name,
                        rev: rev.clone(),
                    },
                    cx,
                );
            });
        },
        window,
        cx,
    );
}

/// 確認のダイアログの文。
pub struct Confirmation {
    pub title: String,
    pub description: String,
    pub ok_label: &'static str,
}

/// 取り消しにくい操作の前に確かめる。`text` は、言語の切り替えに追従するよう、描くたびに呼ぶ。
pub fn confirm(
    state: Entity<GitState>,
    text: impl Fn() -> Confirmation + 'static,
    operation: Operation,
    window: &mut Window,
    cx: &mut App,
) {
    ask(
        state,
        text,
        ButtonVariant::Danger,
        (operation, None),
        window,
        cx,
    );
}

/// 変更を最後のコミットに戻すかを確かめる。
pub fn roll_back(state: Entity<GitState>, plan: Rollback, window: &mut Window, cx: &mut App) {
    let Rollback { files, first, next } = plan;
    let text = move || Confirmation {
        title: if let [path] = files.as_slice() {
            tr_format!(
                "「{path}」をロールバックしますか？",
                "Roll back “{path}”?",
                "‘{path}’을(를) 롤백하시겠습니까?"
            )
        } else {
            let count = files.len();
            tr_format!(
                "{count} 個のファイルをロールバックしますか？",
                "Roll back {count} files?",
                "파일 {count}개를 롤백하시겠습니까?"
            )
        },
        description: tr!(
            "ステージ済みのものも含めて、最後のコミットより後の変更は失われ、元に戻せません。\
             コミットしたことのないファイルは、ステージを取り消すだけで残します。",
            "All changes since the last commit, including staged ones, will be lost and can't be \
             recovered. Files that were never committed are only unstaged and are kept.",
            "스테이지된 변경 사항을 포함하여 마지막 커밋 이후의 변경 사항은 사라지며 복구할 수 \
             없습니다. 커밋한 적이 없는 파일은 스테이지만 해제하고 유지합니다."
        )
        .to_owned(),
        ok_label: tr!("ロールバック", "Roll back", "롤백"),
    };
    ask(
        state,
        text,
        ButtonVariant::Danger,
        (first, next),
        window,
        cx,
    );
}

/// `ahead` 件のコミットをプッシュするかを確かめる。`push` は [`Operation::Push`]。
pub fn push(
    state: Entity<GitState>,
    push: Operation,
    ahead: usize,
    window: &mut Window,
    cx: &mut App,
) {
    let Operation::Push {
        branch,
        remote,
        set_upstream,
    } = push.clone()
    else {
        return;
    };
    let text = move || Confirmation {
        title: tr_format!(
            "「{branch}」を {remote} にプッシュしますか？",
            "Push “{branch}” to {remote}?",
            "‘{branch}’을(를) {remote}에 푸시하시겠습니까?"
        ),
        description: if set_upstream {
            tr!(
                "リモートにブランチを作り、上流にします。",
                "The branch will be created on the remote and set as upstream.",
                "원격에 브랜치를 만들고 업스트림으로 설정합니다."
            )
            .to_owned()
        } else {
            let commits = plural(ahead, "commit", "commits");
            tr_format!(
                "プッシュするコミット: {ahead} 件",
                "To push: {ahead} {commits}",
                "푸시할 커밋: {ahead}개"
            )
        },
        ok_label: tr!("プッシュ", "Push", "푸시"),
    };
    ask(
        state,
        text,
        ButtonVariant::Primary,
        (push, None),
        window,
        cx,
    );
}

/// 確かめてから操作を行う。`operations` の 2 つ目は、1 つ目が成功したときだけ続ける。
fn ask(
    state: Entity<GitState>,
    text: impl Fn() -> Confirmation + 'static,
    variant: ButtonVariant,
    operations: (Operation, Option<Operation>),
    window: &mut Window,
    cx: &mut App,
) {
    window.open_alert_dialog(cx, move |alert, _, _| {
        let Confirmation {
            title,
            description,
            ok_label,
        } = text();
        let state = state.clone();
        let operations = operations.clone();
        alert
            .title(title)
            .description(description)
            .confirm()
            .ok_text(ok_label)
            .ok_variant(variant)
            .cancel_text(tr!("キャンセル", "Cancel", "취소"))
            .on_ok(move |_, _, cx| {
                let (operation, next) = operations.clone();
                state.update(cx, |state, cx| state.run_then(operation, next, cx));
                true
            })
    });
}

/// マージされていないブランチを、強制的に削除するかを確かめる。
pub fn force_delete_branch(
    state: Entity<GitState>,
    branch: &UnmergedBranch,
    window: &mut Window,
    cx: &mut App,
) {
    let operation = Operation::DeleteBranch {
        name: branch.name.clone(),
        force: true,
    };
    let UnmergedBranch { name, lost_commits } = branch.clone();
    confirm(
        state,
        move || Confirmation {
            title: tr_format!(
                "「{name}」はマージされていません。それでも削除しますか？",
                "“{name}” is not merged. Delete it anyway?",
                "‘{name}’이(가) 병합되지 않았습니다. 그래도 삭제하시겠습니까?"
            ),
            description: lost_commits_text(lost_commits),
            ok_label: tr!("強制的に削除", "Force delete", "강제 삭제"),
        },
        operation,
        window,
        cx,
    );
}

/// マージされていないブランチを削除すると、どのブランチからもたどれなくなるコミットの説明。
fn lost_commits_text(count: usize) -> String {
    if count == 0 {
        return tr!(
            "削除しても、コミットはほかのブランチかタグに残ります。",
            "Its commits will remain on other branches or tags.",
            "삭제해도 커밋은 다른 브랜치나 태그에 남습니다."
        )
        .to_owned();
    }
    let commits = plural(count, "commit", "commits");
    tr_format!(
        "このブランチにしかないコミットが {count} 件あります。削除すると、これらは失われます。",
        "{count} {commits} found only on this branch will be lost.",
        "이 브랜치에만 있는 커밋 {count}개가 있습니다. 삭제하면 이 커밋을 잃게 됩니다."
    )
}

/// リモート `remote` のブランチ `name` を削除するかを確かめる。対応するローカルブランチ `local` が
/// あれば、一緒に削除するかも選ばせる。
pub fn delete_remote_branch(
    state: Entity<GitState>,
    remote: String,
    name: String,
    local: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let branch = format!("{remote}/{name}");
    let operation = Operation::DeleteRemoteBranch { remote, name };
    let delete_local = Rc::new(Cell::new(true));
    window.open_alert_dialog(cx, move |alert, _, _| {
        let checkbox = local.as_ref().map(|local| {
            let delete_local = delete_local.clone();
            Checkbox::new("delete-local")
                .label(tr_format!(
                    "ローカルブランチ「{local}」も削除する",
                    "Also delete the local branch “{local}”",
                    "로컬 브랜치 ‘{local}’도 삭제"
                ))
                .checked(delete_local.get())
                .on_click(move |checked, window, _| {
                    delete_local.set(*checked);
                    window.refresh();
                })
        });
        let state = state.clone();
        let operation = operation.clone();
        let local = local.clone();
        let delete_local = delete_local.clone();
        alert
            .title(tr_format!(
                "リモートのブランチ「{branch}」を削除しますか？",
                "Delete the remote branch “{branch}”?",
                "원격 브랜치 ‘{branch}’을(를) 삭제하시겠습니까?"
            ))
            .description(tr!(
                "ほかの人もこのブランチを使えなくなります。",
                "Other people will no longer be able to use this branch.",
                "다른 사람도 이 브랜치를 사용할 수 없게 됩니다."
            ))
            .children(checkbox)
            .confirm()
            .ok_text(tr!("削除", "Delete", "삭제"))
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(tr!("キャンセル", "Cancel", "취소"))
            .on_ok(move |_, _, cx| {
                let next = local
                    .clone()
                    .filter(|_| delete_local.get())
                    .map(|name| Operation::DeleteBranch { name, force: false });
                state.update(cx, |state, cx| state.run_then(operation.clone(), next, cx));
                true
            })
    });
}

/// ダブルクリックなどで選んだものをチェックアウトする。ブランチを離れるときは、
/// 気づかないまま進めないように確かめてから行う。
pub fn check_out(state: Entity<GitState>, operation: Operation, window: &mut Window, cx: &mut App) {
    let Operation::CheckoutRevision { rev } = &operation else {
        state.update(cx, |state, cx| state.run(operation, cx));
        return;
    };
    let rev = short_rev(rev).to_owned();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let state = state.clone();
        let operation = operation.clone();
        alert
            .title(tr_format!("{rev} をチェックアウトしますか？", "Check out {rev}?", "{rev}을(를) 체크아웃하시겠습니까?"))
            .description(tr!("ブランチを離れた状態になります。コミットを続けるときは、ブランチを作ってください。", "You will no longer be on a branch (detached HEAD). To keep committing, create a branch.", "브랜치에서 벗어난 상태(분리된 HEAD)가 됩니다. 커밋을 계속하려면 브랜치를 만드세요."))
            .confirm()
            .ok_text(tr!("チェックアウト", "Check out", "체크아웃"))
            .cancel_text(tr!("キャンセル", "Cancel", "취소"))
            .on_ok(move |_, _, cx| {
                let operation = operation.clone();
                state.update(cx, |state, cx| state.run(operation, cx));
                true
            })
    });
}

/// ハード リセットは作業ツリーの変更を捨てるので、確かめてから行う。
pub fn reset(
    state: Entity<GitState>,
    rev: &str,
    mode: ResetMode,
    window: &mut Window,
    cx: &mut App,
) {
    let operation = Operation::Reset {
        rev: rev.to_owned(),
        mode,
    };
    if mode == ResetMode::Hard {
        let rev = short_rev(rev).to_owned();
        confirm(
            state,
            move || Confirmation {
                title: tr_format!(
                    "現在のブランチを {rev} にハード リセットしますか？",
                    "Hard reset the current branch to {rev}?",
                    "현재 브랜치를 {rev}(으)로 하드 재설정하시겠습니까?"
                ),
                description: tr!(
                    "コミットしていない変更はすべて失われます。",
                    "All uncommitted changes will be lost.",
                    "커밋하지 않은 변경 사항을 모두 잃게 됩니다."
                )
                .to_owned(),
                ok_label: tr!("ハード リセット", "Hard reset", "하드 재설정"),
            },
            operation,
            window,
            cx,
        );
    } else {
        state.update(cx, |state, cx| state.run(operation, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds,
        WindowOptions, point, px, size,
    };

    use super::{delete_remote_branch, new_branch};
    use crate::git::Repository;
    use crate::git::test_repo::{git, init};
    use crate::git_state::GitState;

    struct Empty;
    impl gpui_kit::Render for Empty {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            gpui_kit::div()
        }
    }

    /// `dir` のリポジトリと、ダイアログを出すためのウィンドウ。
    async fn open(cx: &mut TestAppContext, dir: &Path) -> (AnyWindowHandle, Entity<GitState>) {
        cx.update(gpui_kit::init);
        let repository = Repository::discover(dir).unwrap();
        let handle = cx
            .update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(800.), px(600.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|_| Empty),
                )
            })
            .await
            .expect("open test window")
            .0;
        let state = cx.new(|cx| GitState::new(repository, cx));
        cx.run_until_parked();
        (handle, state)
    }

    /// `topic` がローカルとリモートの両方にあるリポジトリと、そのリモート。
    fn repo_with_remote() -> (tempfile::TempDir, tempfile::TempDir) {
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
        let dir = init();
        let url = remote.path().to_str().unwrap();
        git(dir.path(), &["remote", "add", "origin", url]);
        git(dir.path(), &["branch", "topic"]);
        git(dir.path(), &["push", "-q", "-u", "origin", "main", "topic"]);
        (dir, remote)
    }

    fn has_topic(dir: &Path) -> bool {
        !git(dir, &["branch", "--list", "topic"]).is_empty()
    }

    /// `origin/topic` を削除するダイアログを出し、`toggle` ならチェックを変えてから OK を押す。
    async fn delete_topic(cx: &mut TestAppContext, dir: &Path, toggle: bool) {
        let (handle, state) = open(cx, dir).await;
        cx.update_window(handle, |_, window, cx| {
            let local = Some("topic".to_owned());
            delete_remote_branch(
                state.clone(),
                "origin".into(),
                "topic".into(),
                local,
                window,
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("delete-local").checked(), Some(true));
            if toggle {
                window.click("delete-local", cx);
                window.render_frame(cx);
                assert_eq!(window.find("delete-local").checked(), Some(false));
            }
            window.click("ok", cx);
        })
        .unwrap();
        crate::test_wait::wait_until(cx, |cx| {
            cx.read(|cx| state.read(cx).running().is_none() && !state.read(cx).is_loading())
        });
    }

    #[gpui_kit::test]
    async fn deleting_a_remote_branch_deletes_the_local_one_by_default(cx: &mut TestAppContext) {
        let (dir, remote) = repo_with_remote();
        delete_topic(cx, dir.path(), false).await;
        assert!(!has_topic(remote.path()));
        assert!(!has_topic(dir.path()));
    }

    #[gpui_kit::test]
    async fn clearing_the_checkbox_keeps_the_local_branch(cx: &mut TestAppContext) {
        let (dir, remote) = repo_with_remote();
        delete_topic(cx, dir.path(), true).await;
        assert!(!has_topic(remote.path()));
        assert!(has_topic(dir.path()));
    }

    #[gpui_kit::test]
    async fn the_local_branch_stays_when_the_remote_one_cannot_be_deleted(cx: &mut TestAppContext) {
        let (dir, remote) = repo_with_remote();
        git(remote.path(), &["config", "receive.denyDeletes", "true"]);
        delete_topic(cx, dir.path(), false).await;
        assert!(has_topic(remote.path()));
        assert!(has_topic(dir.path()));
    }

    #[gpui_kit::test]
    async fn entering_a_name_in_the_dialog_creates_and_checks_out_the_branch(
        cx: &mut TestAppContext,
    ) {
        let dir = init();
        let (handle, state) = open(cx, dir.path()).await;

        cx.update_window(handle, |_, window, cx| {
            new_branch(state.clone(), "main".into(), window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.input("topic", cx);
            window.press("enter", cx);
        })
        .unwrap();
        // ブランチは切り替えより先にできるので、切り替わるまで待つ。
        crate::test_wait::wait_until(cx, |_| {
            git(dir.path(), &["branch", "--show-current"]).trim() == "topic"
        });
    }
}

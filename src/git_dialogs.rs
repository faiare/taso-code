//! Git の操作の前に出すダイアログ（名前の入力と、取り消せない操作の確認）。

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::{App, Entity, ParentElement as _, SharedString, Window};

use crate::git::{Operation, ResetMode, UnmergedBranch, short_rev};
use crate::git_state::GitState;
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
            checkbox: checkout.map(|checkout| ("作ったブランチをチェックアウトする", checkout)),
        },
        move |name, checkout, _, cx| {
            if name.contains(char::is_whitespace) {
                return Err("名前に空白は使えません".into());
            }
            submit(name.to_owned(), checkout, cx);
            Ok(())
        },
        window,
        cx,
    );
}

/// `start` から新しいブランチを作るダイアログ。
pub fn new_branch(state: Entity<GitState>, start: String, window: &mut Window, cx: &mut App) {
    prompt_name(
        format!("{} から新しいブランチを作る", short_rev(&start)),
        "",
        "作成",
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
        format!("{from} の名前を変える"),
        &from.clone(),
        "名前を変更",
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
    prompt_name(
        format!("{} にタグを付ける", short_rev(&rev)),
        "",
        "作成",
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

/// 取り消しにくい操作の前に確かめる。
pub fn confirm(
    state: Entity<GitState>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    ok_label: impl Into<SharedString>,
    operation: Operation,
    window: &mut Window,
    cx: &mut App,
) {
    let title = title.into();
    let description = description.into();
    let ok_label = ok_label.into();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let state = state.clone();
        let operation = operation.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .confirm()
            .ok_text(ok_label.clone())
            .ok_variant(ButtonVariant::Danger)
            .cancel_text("キャンセル")
            .on_ok(move |_, _, cx| {
                let operation = operation.clone();
                state.update(cx, |state, cx| state.run(operation, cx));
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
    let description = match branch.lost_commits {
        0 => "削除しても、コミットはほかのブランチかタグに残ります。".to_owned(),
        count => format!(
            "このブランチにしかないコミットが {count} 件あります。削除すると、これらは失われます。"
        ),
    };
    confirm(
        state,
        format!(
            "「{}」はマージされていません。それでも削除しますか？",
            branch.name
        ),
        description,
        "強制的に削除",
        Operation::DeleteBranch {
            name: branch.name.clone(),
            force: true,
        },
        window,
        cx,
    );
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
    let title = format!("リモートのブランチ「{remote}/{name}」を削除しますか？");
    let operation = Operation::DeleteRemoteBranch { remote, name };
    let delete_local = Rc::new(Cell::new(true));
    window.open_alert_dialog(cx, move |alert, _, _| {
        let checkbox = local.as_ref().map(|local| {
            let delete_local = delete_local.clone();
            Checkbox::new("delete-local")
                .label(format!("ローカルブランチ「{local}」も削除する"))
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
            .title(title.clone())
            .description("ほかの人もこのブランチを使えなくなります。")
            .children(checkbox)
            .confirm()
            .ok_text("削除")
            .ok_variant(ButtonVariant::Danger)
            .cancel_text("キャンセル")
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
    let title = format!("{} をチェックアウトしますか？", short_rev(rev));
    window.open_alert_dialog(cx, move |alert, _, _| {
        let state = state.clone();
        let operation = operation.clone();
        alert
            .title(title.clone())
            .description(
                "ブランチを離れた状態になります。コミットを続けるときは、ブランチを作ってください。",
            )
            .confirm()
            .ok_text("チェックアウト")
            .cancel_text("キャンセル")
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
        confirm(
            state,
            format!(
                "現在のブランチを {} にハード リセットしますか？",
                short_rev(rev)
            ),
            "コミットしていない変更はすべて失われます。",
            "ハード リセット",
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

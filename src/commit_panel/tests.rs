use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, TestAppContext, WindowBounds,
    WindowOptions, point, px, size,
};

use super::{CommitPanel, CommitPanelStore};
use crate::editor_tabs::EditorTabs;
use crate::git::Repository;
use crate::git::test_repo::{commit, git, init};
use crate::git_log::change_list::ChangeListEvent;
use crate::git_state::GitState;
use crate::notifications::record_notices;
use crate::test_wait::wait_until;

struct Opened {
    handle: AnyWindowHandle,
    panel: Entity<CommitPanel>,
    state: Entity<GitState>,
    editor: Entity<EditorTabs>,
    notices: Rc<RefCell<Vec<String>>>,
}

fn prepare(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::keymap::init);
    cx.update(|cx| CommitPanelStore::init_with_file(None, cx));
    cx.update(|cx| crate::github::GithubStore::init_with_file(None, cx));
}

/// 用意の済んだアプリで、`dir` のパネルを開く。
async fn open(cx: &mut TestAppContext, dir: &Path) -> Opened {
    let repository = Repository::discover(dir).unwrap();
    let root = dir.to_path_buf();
    let state = cx.new(|cx| GitState::new(repository, cx));
    let notices = record_notices(&state, cx);
    let (handle, panel) = cx
        .update(|cx| {
            let state = state.clone();
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(400.), px(800.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    let editor = cx.new(EditorTabs::new);
                    cx.new(|cx| CommitPanel::new(root, state, editor, window, cx))
                },
            )
        })
        .await
        .expect("open test window");
    cx.run_until_parked();
    let editor = cx.read(|cx| panel.read(cx).editor.clone());
    Opened {
        handle,
        panel,
        state,
        editor,
        notices,
    }
}

fn id(id: &str) -> ElementId {
    ElementId::Name(id.to_owned().into())
}

impl Opened {
    fn has(&self, cx: &mut TestAppContext, target: &str) -> bool {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id(target)).is_some()
        })
        .unwrap()
    }

    fn click(&self, cx: &mut TestAppContext, target: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id(target), cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// メッセージの欄に打つ。
    fn write(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            self.panel
                .update(cx, |panel, cx| panel.focus_message(window, cx));
            window.render_frame(cx);
            window.input(text, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.handle, |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn message(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| self.panel.read(cx).message.read(cx).value().to_string())
    }

    fn refresh(&self, cx: &mut TestAppContext) {
        self.state.update(cx, GitState::refresh);
        cx.run_until_parked();
    }

    fn take_notices(&self) -> Vec<String> {
        self.notices.take()
    }
}

fn commit_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    }
}

fn subjects(dir: &Path) -> Vec<String> {
    git(dir, &["log", "--format=%s"])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn staged(dir: &Path) -> String {
    git(dir, &["diff", "--cached", "--name-only"])
        .trim()
        .to_owned()
}

/// `a.txt` を書き換え、`new/b.txt` を足したリポジトリ。
fn changed_repo() -> tempfile::TempDir {
    let dir = init();
    commit(dir.path(), "a.txt", "Second");
    std::fs::write(dir.path().join("a.txt"), "changed\n").unwrap();
    std::fs::create_dir(dir.path().join("new")).unwrap();
    std::fs::write(dir.path().join("new/b.txt"), "b\n").unwrap();
    dir
}

#[gpui_kit::test]
async fn checking_a_file_and_pressing_the_key_commits_only_that_file(cx: &mut TestAppContext) {
    let dir = changed_repo();
    prepare(cx);
    let opened = open(cx, dir.path()).await;

    opened.click(cx, "check:change:unstaged:a.txt");
    assert_eq!(staged(dir.path()), "a.txt");
    opened.write(cx, "Change a");
    opened.press(cx, commit_key());

    assert_eq!(
        subjects(dir.path()),
        ["Change a", "Second", "Initial commit"]
    );
    assert_eq!(opened.take_notices(), ["コミットしました"]);
    assert_eq!(opened.message(cx), "");
    assert!(opened.has(cx, "change:untracked:new/b.txt"));
    assert!(!opened.has(cx, "change:unstaged:a.txt"));
}

#[gpui_kit::test]
async fn a_partly_staged_file_is_committed_as_staged(cx: &mut TestAppContext) {
    let dir = changed_repo();
    git(dir.path(), &["add", "a.txt"]);
    std::fs::write(dir.path().join("a.txt"), "changed\nmore\n").unwrap();
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    assert!(opened.has(cx, "change:staged:a.txt"));
    assert!(opened.has(cx, "change:unstaged:a.txt"));

    opened.write(cx, "Part");
    opened.click(cx, "commit");

    assert_eq!(git(dir.path(), &["show", "HEAD:a.txt"]), "changed\n");
    assert!(opened.has(cx, "change:unstaged:a.txt"));
}

#[gpui_kit::test]
async fn what_keeps_from_committing_is_told_and_the_message_stays(cx: &mut TestAppContext) {
    let dir = changed_repo();
    prepare(cx);
    let opened = open(cx, dir.path()).await;

    opened.write(cx, "Message");
    opened.click(cx, "commit");
    assert!(opened.take_notices()[0].contains("チェックを付けてください"));
    assert_eq!(opened.message(cx), "Message");

    git(dir.path(), &["add", "a.txt"]);
    opened.refresh(cx);
    // リモートがないので、プッシュを伴うものは始めもしない。
    opened.click(cx, "commit-and-push");
    assert!(opened.take_notices()[0].contains("プッシュする先がありません"));

    cx.update_window(opened.handle, |_, window, cx| {
        opened.panel.update(cx, |panel, cx| {
            panel.set_draft(" \n".into(), window, cx);
        });
    })
    .unwrap();
    opened.click(cx, "commit");
    assert!(opened.take_notices()[0].contains("コミットメッセージを入れてください"));
    assert_eq!(subjects(dir.path()).len(), 2);
}

#[gpui_kit::test]
async fn a_rejected_commit_keeps_the_message(cx: &mut TestAppContext) {
    let dir = changed_repo();
    git(dir.path(), &["add", "a.txt"]);
    // 署名できない設定。端末にも尋ねずに失敗する。
    git(dir.path(), &["config", "commit.gpgsign", "true"]);
    git(dir.path(), &["config", "gpg.program", "false"]);
    prepare(cx);
    let opened = open(cx, dir.path()).await;

    opened.write(cx, "Signed");
    opened.click(cx, "commit");

    let notices = opened.take_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].starts_with("コミットできませんでした: "));
    assert_eq!(opened.message(cx), "Signed");
    assert_eq!(subjects(dir.path()).len(), 2);
}

#[gpui_kit::test]
async fn amending_shows_the_last_message_and_gives_the_draft_back(cx: &mut TestAppContext) {
    let dir = changed_repo();
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    opened.write(cx, "Draft");

    opened.click(cx, "amend");
    assert_eq!(opened.message(cx).trim(), "Second");
    opened.click(cx, "amend");
    assert_eq!(opened.message(cx), "Draft");

    // 何もステージしていなくても、メッセージだけを直せる。
    opened.click(cx, "amend");
    opened.write(cx, "Fixed ");
    opened.click(cx, "commit");

    assert_eq!(subjects(dir.path()), ["Fixed Second", "Initial commit"]);
    assert_eq!(opened.take_notices(), ["直前のコミットを直しました"]);
    assert_eq!(opened.message(cx), "Draft");
    cx.update(|cx| assert!(opened.panel.read(cx).amend.is_none()));
}

#[gpui_kit::test]
async fn amending_a_pushed_commit_warns_and_does_not_push(cx: &mut TestAppContext) {
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    let dir = changed_repo();
    let url = remote.path().to_str().unwrap();
    git(dir.path(), &["remote", "add", "origin", url]);
    git(dir.path(), &["push", "-q", "-u", "origin", "main"]);
    git(dir.path(), &["add", "a.txt"]);
    prepare(cx);
    let opened = open(cx, dir.path()).await;

    opened.click(cx, "amend");
    cx.update(|cx| assert_eq!(opened.panel.read(cx).cautions().count(), 1));
    opened.click(cx, "commit-and-push");
    assert!(opened.take_notices()[0].contains("プッシュ済みのコミット"));

    // 新しいコミットなら、続けてプッシュする。
    opened.click(cx, "amend");
    opened.write(cx, "Pushed");
    opened.click(cx, "commit-and-push");
    assert_eq!(subjects(remote.path())[0], "Pushed");
}

#[gpui_kit::test]
async fn amending_stops_when_the_last_commit_changes(cx: &mut TestAppContext) {
    let dir = changed_repo();
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    opened.click(cx, "amend");
    opened.write(cx, "Edited ");

    commit(dir.path(), "c.txt", "From a terminal");
    opened.refresh(cx);

    cx.update(|cx| assert!(opened.panel.read(cx).amend.is_none()));
    assert_eq!(opened.message(cx).trim(), "Edited Second");
}

#[gpui_kit::test]
async fn a_merge_offers_its_message_and_waits_for_the_conflicts(cx: &mut TestAppContext) {
    let dir = init();
    git(dir.path(), &["switch", "-q", "-c", "topic"]);
    commit(dir.path(), "README.md", "On topic");
    git(dir.path(), &["switch", "-q", "main"]);
    commit(dir.path(), "README.md", "On main");
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    cx.update(|cx| {
        opened.state.update(cx, |state, cx| {
            state.run(
                crate::git::Operation::Merge {
                    rev: "topic".into(),
                },
                cx,
            );
        });
    });
    cx.run_until_parked();
    opened.take_notices();

    assert_eq!(opened.message(cx), "Merge branch 'topic'");
    // 押し間違いで解決済みにしないよう、チェックボックスを出さない。
    assert!(opened.has(cx, "change:conflicts:README.md"));
    assert!(!opened.has(cx, "check:change:conflicts:README.md"));
    assert!(!opened.has(cx, "check:conflicts"));
    opened.click(cx, "commit");
    assert!(opened.take_notices()[0].contains("競合を解決し"));

    git(dir.path(), &["checkout", "-q", "--ours", "README.md"]);
    git(dir.path(), &["add", "README.md"]);
    opened.refresh(cx);
    opened.click(cx, "commit");
    assert_eq!(subjects(dir.path())[0], "Merge branch 'topic'");
    assert_eq!(opened.message(cx), "");
}

#[gpui_kit::test]
async fn the_draft_and_the_layout_return_when_reopened(cx: &mut TestAppContext) {
    let dir = changed_repo();
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    opened.write(cx, "Line 1\nLine 2");
    opened.click(cx, "changes-tree");
    assert!(opened.has(cx, "changes:untracked:new/"));
    cx.update_window(opened.handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();

    let opened = open(cx, dir.path()).await;

    assert_eq!(opened.message(cx), "Line 1\nLine 2");
    assert!(opened.has(cx, "changes:untracked:new/"));
    // ディレクトリのチェックは、中のファイルをまとめてステージする。
    opened.click(cx, "check:changes:untracked:new/");
    assert_eq!(staged(dir.path()), "new/b.txt");
}

#[gpui_kit::test]
async fn unsaved_text_is_saved_before_committing(cx: &mut TestAppContext) {
    let dir = changed_repo();
    git(dir.path(), &["add", "a.txt"]);
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    let path = dir.path().join("a.txt");
    cx.update_window(opened.handle, |_, window, cx| {
        opened
            .editor
            .update(cx, |editor, cx| editor.open(path.clone(), window, cx));
    })
    .unwrap();
    wait_until(cx, |cx| {
        cx.read(|cx| opened.editor.read(cx).active_editor().is_some())
    });
    cx.update_window(opened.handle, |_, window, cx| {
        let editor = opened.editor.read(cx).active_editor().unwrap().clone();
        editor.update(cx, |editor, cx| editor.insert("unsaved ", window, cx));
    })
    .unwrap();

    opened.write(cx, "Saved first");
    opened.click(cx, "commit");

    wait_until(cx, |_| subjects(dir.path())[0] == "Saved first");
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("unsaved ")
    );
}

#[gpui_kit::test]
async fn a_double_click_asks_for_the_diff(cx: &mut TestAppContext) {
    let dir = changed_repo();
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    let compared = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let compared = compared.clone();
        cx.subscribe(&opened.panel, move |_, event: &ChangeListEvent, _| {
            if let ChangeListEvent::Compare(comparison) = event {
                compared
                    .borrow_mut()
                    .push(comparison.file().path().to_owned());
            }
        })
        .detach();
    });

    cx.update_window(opened.handle, |_, window, cx| {
        window.render_frame(cx);
        window.double_click(id("change:unstaged:a.txt"), cx);
    })
    .unwrap();
    opened.press(cx, "down");
    opened.press(cx, "enter");

    assert_eq!(*compared.borrow(), ["a.txt", "new/b.txt"]);
}

#[gpui_kit::test]
async fn a_stash_is_made_listed_and_popped(cx: &mut TestAppContext) {
    let dir = changed_repo();
    prepare(cx);
    let opened = open(cx, dir.path()).await;

    opened.click(cx, "new-stash");
    cx.update_window(opened.handle, |_, window, cx| {
        window.render_frame(cx);
        window.input("作業中", cx);
        window.render_frame(cx);
        window.click("option", cx);
        window.render_frame(cx);
        window.click("ok", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(opened.take_notices(), ["変更をスタッシュしました"]);
    assert!(!opened.has(cx, "change:unstaged:a.txt"));
    assert!(!dir.path().join("new/b.txt").exists());

    cx.update_window(opened.handle, |_, window, cx| {
        opened
            .panel
            .update(cx, |panel, cx| panel.focus_stashes(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    let oid = git(dir.path(), &["rev-parse", "stash@{0}"]);
    assert!(opened.has(cx, &format!("stash:{}", oid.trim())));
    assert!(opened.has(cx, "change:stash:a.txt"));
    assert!(opened.has(cx, "change:stash-untracked:new/b.txt"));

    opened.click(cx, "stash-pop");
    assert_eq!(git(dir.path(), &["stash", "list"]), "");
    assert!(dir.path().join("new/b.txt").exists());
    assert!(!opened.has(cx, "change:stash:a.txt"));
}

#[gpui_kit::test]
async fn deleting_a_stash_asks_first(cx: &mut TestAppContext) {
    let dir = changed_repo();
    git(dir.path(), &["stash", "push", "-q"]);
    prepare(cx);
    let opened = open(cx, dir.path()).await;
    cx.update_window(opened.handle, |_, window, cx| {
        opened
            .panel
            .update(cx, |panel, cx| panel.focus_stashes(window, cx));
    })
    .unwrap();
    cx.run_until_parked();

    opened.click(cx, "stash-drop");

    cx.update_window(opened.handle, |_, window, cx| {
        assert!(window.has_active_dialog(cx));
    })
    .unwrap();
    assert_eq!(git(dir.path(), &["stash", "list"]).lines().count(), 1);
    opened.click(cx, "ok");
    assert_eq!(git(dir.path(), &["stash", "list"]), "");
}

#[gpui_kit::test]
async fn revealing_a_file_opens_its_directory_and_keeps_the_checks(cx: &mut TestAppContext) {
    prepare(cx);
    let dir = init();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    commit(dir.path(), "sub/a.txt", "Add a");
    commit(dir.path(), "sub/b.txt", "Add b");
    for name in ["README.md", "sub/a.txt", "sub/b.txt"] {
        std::fs::write(dir.path().join(name), "changed\n").unwrap();
    }
    git(dir.path(), &["add", "README.md"]);
    let opened = open(cx, dir.path()).await;
    assert!(opened.has(cx, "change:staged:README.md"));
    opened.click(cx, "changes-tree");
    opened.click(cx, "changes:unstaged:sub/");
    assert!(!opened.has(cx, "change:unstaged:sub/b.txt"));

    cx.update_window(opened.handle, |_, window, cx| {
        opened.panel.update(cx, |panel, cx| {
            panel.reveal(&["sub/b.txt".to_owned()], window, cx);
        });
    })
    .unwrap();

    assert!(opened.has(cx, "change:unstaged:sub/b.txt"));
    let selected = cx.read(|cx| {
        let panel = opened.panel.read(cx);
        panel.shown_changes(cx).read(cx).selected_path()
    });
    assert_eq!(selected, Some(("sub/b.txt".to_owned(), false)));
    assert_eq!(staged(dir.path()), "README.md");
}

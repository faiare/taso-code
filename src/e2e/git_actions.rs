//! Git の操作のポップアップとキーから、差分・ロールバック・注釈・プッシュなどを行う流れ。

use gpui_kit::TestAppContext;
use gpui_kit::test::TestQueryExt as _;

use super::refactoring::wait_notice;
use super::shortcuts::macos_key;
use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, start, wait_for, wait_for_project_window,
};
use crate::git::test_repo::git;
use crate::settings::{KeymapScheme, Settings};
use crate::windows;
use crate::workbench::OpenCommitPanel;
use crate::workbench::git_actions::{
    CompareChanges, CopyBranchName, OpenGitPopup, PullBranch, PushBranch, RollBackChanges,
};

const POPUP: &str = "git-popup";
const ROLL_BACK: &str = "ロールバック…";
const COMPARE: &str = "差分を表示";
const PUSH: &str = "プッシュ…";
const NO_CHANGES: &str = "対象のファイルに、コミットしていない変更はありません。";

/// ポップアップを開き、`enabled` の項目が選べるようになるまで（Git を読み終えるまで）開き直す。
#[track_caller]
fn open_popup(cx: &mut TestAppContext, window: Win, enabled: &str) {
    wait_for(cx, &format!("「{enabled}」が選べるの"), |cx| {
        if window.has(cx, POPUP) {
            window.press(cx, "escape");
        }
        macos_key(cx, window, "ctrl-v", OpenGitPopup);
        // できない操作の名前には「（使用できません）」が付くので、この名前では見つからない。
        window.frame(cx, |window, _| {
            !window.find_all_by_label(enabled).is_empty()
        })
    });
}

fn is_disabled(cx: &mut TestAppContext, window: Win, label: &str) -> bool {
    let label = format!("{label}（使用できません）");
    window.frame(cx, |window, _| !window.find_all_by_label(&label).is_empty())
}

/// 最初の項目が選ばれたポップアップで、「下」を `downs` 回押して選ぶ。
fn choose_below(cx: &mut TestAppContext, window: Win, downs: usize) {
    // ファイルの履歴が選べれば、Git と前面のファイルは読み終わっている。
    open_popup(cx, window, "履歴を表示");
    for _ in 0..2 {
        window.frame(cx, gpui_kit::Window::simulate_next_frame);
    }
    for _ in 0..downs {
        window.press(cx, "down");
    }
    window.press(cx, "enter");
    window.wait_gone(cx, POPUP);
}

/// 変更のないファイルを前面にして、`downs` 回下の、いまできない操作を選ぶと、理由が知らされる。
fn assert_unavailable_item_explains_why(cx: &mut TestAppContext, downs: usize) {
    let (project, _data, window) = project(cx);
    open_file(cx, window, &project, "a.txt");

    choose_below(cx, window, downs);

    wait_notice(cx, window, NO_CHANGES);
    assert!(!window.has(cx, "ok"));
    assert_eq!(git(&project.path, &["status", "--porcelain"]), "");
    assert_eq!(project.read("a.txt"), "one\ntwo\n");
}

#[gpui_kit::test]
fn the_down_key_stops_at_the_unavailable_commit_of_the_file(cx: &mut TestAppContext) {
    assert_unavailable_item_explains_why(cx, 1);
}

#[gpui_kit::test]
fn the_down_key_stops_at_the_unavailable_rollback(cx: &mut TestAppContext) {
    assert_unavailable_item_explains_why(cx, 2);
}

fn project(cx: &mut TestAppContext) -> (Dir, Dir, Win) {
    let project = Dir::repository(&[("a.txt", "one\ntwo\n"), ("b.txt", "same\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    (project, data, window)
}

#[gpui_kit::test]
fn the_popup_acts_on_the_front_file_by_digits_and_by_enter(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    project.write("a.txt", "one\nchanged\n");
    open_file(cx, window, &project, "a.txt");

    open_popup(cx, window, COMPARE);
    window.press(cx, "escape");
    window.wait_gone(cx, POPUP);
    // フォーカスはエディタに戻る。
    window.wait_editor(cx, "one\nchanged\n");

    // 最初の項目（コミット）が選んである。
    open_popup(cx, window, ROLL_BACK);
    for _ in 0..2 {
        window.frame(cx, gpui_kit::Window::simulate_next_frame);
    }
    window.press(cx, "down");
    window.press(cx, "down");
    window.press(cx, "enter");
    window.wait(cx, "ok");
    assert!(!window.has(cx, POPUP));
    assert_eq!(project.read("a.txt"), "one\nchanged\n");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    wait_for(cx, "ファイルが戻るの", |_| {
        project.read("a.txt") == "one\ntwo\n"
    });

    // 変更がなくなったので、選べない。
    wait_for(cx, "変更の読み直し", |cx| {
        if window.has(cx, POPUP) {
            window.press(cx, "escape");
        }
        macos_key(cx, window, "ctrl-v", OpenGitPopup);
        is_disabled(cx, window, ROLL_BACK) && is_disabled(cx, window, COMPARE)
    });
    window.press(cx, "4");
    window.wait_gone(cx, POPUP);
    window.wait(cx, "close-history");
    window.wait_for_label(cx, "Add files");

    // できない操作も数字で選べて、理由が知らされる。
    open_popup(cx, window, "ブランチ…");
    window.press(cx, "3");
    window.wait_gone(cx, POPUP);
    wait_notice(cx, window, NO_CHANGES);
    assert!(!window.has(cx, "ok"));
    assert_eq!(project.read("a.txt"), "one\ntwo\n");
}

/// ステージ済みのファイルのパス。
fn staged(project: &Dir) -> String {
    git(&project.path, &["diff", "--cached", "--name-only"])
}

#[gpui_kit::test]
fn the_front_file_is_selected_in_the_commit_panel_without_staging_it(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    project.write("a.txt", "one\nchanged\n");
    project.write("b.txt", "changed\n");
    git(&project.path, &["add", "b.txt"]);
    open_file(cx, window, &project, "a.txt");
    // 同じ変更の並ぶ Git のツールウィンドウは、閉じておく。
    if window.tool_open(cx, "git") {
        window.toggle_tool(cx, "git");
    }

    open_popup(cx, window, "ファイルのコミット…");
    window.press(cx, "2");
    window.wait_gone(cx, POPUP);
    window.wait(cx, "change:unstaged:a.txt");
    assert_eq!(staged(&project), "b.txt\n");

    // 一覧で選んでいるので、そのままステージできる。
    window.press(cx, "space");
    window.wait(cx, "change:staged:a.txt");
    assert_eq!(staged(&project), "a.txt\nb.txt\n");
}

#[gpui_kit::test]
fn the_file_selected_in_the_commit_panel_is_compared_and_rolled_back(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    project.write("a.txt", "one\nchanged\n");
    project.write("b.txt", "changed\n");
    open_file(cx, window, &project, "a.txt");
    if window.tool_open(cx, "git") {
        window.toggle_tool(cx, "git");
    }

    macos_key(cx, window, "cmd-k", OpenCommitPanel);
    window.wait(cx, "change:unstaged:b.txt");
    window.input(cx, "Message");
    window.click(cx, "change:unstaged:b.txt");
    macos_key(cx, window, "cmd-d", CompareChanges);
    window.wait_for_label(cx, "b.txt（未ステージ）");

    window.click(cx, "change:unstaged:b.txt");
    open_popup(cx, window, ROLL_BACK);
    window.press(cx, "3");
    window.wait_for_label(cx, "「b.txt」をロールバックしますか？");
    window.click(cx, "ok");
    wait_for(cx, "ファイルが戻るの", |_| {
        project.read("b.txt") == "same\n"
    });
    assert_eq!(project.read("a.txt"), "one\nchanged\n");
}

#[gpui_kit::test]
fn the_compared_file_is_rolled_back_from_its_diff(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    project.write("a.txt", "one\nchanged\n");
    project.write("b.txt", "changed\n");
    open_file(cx, window, &project, "a.txt");
    open_popup(cx, window, COMPARE);
    window.press(cx, "6");
    window.wait_for_label(cx, "a.txt（未ステージ）");

    open_popup(cx, window, ROLL_BACK);
    window.press(cx, "3");
    window.wait_for_label(cx, "「a.txt」をロールバックしますか？");
    window.click(cx, "ok");
    wait_for(cx, "ファイルが戻るの", |_| {
        project.read("a.txt") == "one\ntwo\n"
    });
    assert_eq!(project.read("b.txt"), "changed\n");
}

#[gpui_kit::test]
fn changes_are_stashed_and_the_stashes_shown_from_the_popup(cx: &mut TestAppContext) {
    const STASH: &str = "変更のスタッシュ…";
    let (project, _data, window) = project(cx);
    project.write("a.txt", "one\nchanged\n");
    open_file(cx, window, &project, "a.txt");

    open_popup(cx, window, STASH);
    window.press(cx, "9");
    window.wait(cx, "ok");
    assert_eq!(git(&project.path, &["stash", "list"]), "");
    window.click(cx, "ok");
    wait_for(cx, "スタッシュ", |_| {
        project.read("a.txt") == "one\ntwo\n"
    });

    open_popup(cx, window, "変更のスタッシュ解除…");
    window.press(cx, "0");
    window.wait_gone(cx, POPUP);
    window.wait(cx, "change:stash:a.txt");
}

#[gpui_kit::test]
fn the_popup_compares_what_is_selected_in_the_tree(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    project.write("b.txt", "staged\n");
    git(&project.path, &["add", "b.txt"]);
    open_file(cx, window, &project, "a.txt");

    window.click(cx, &project.row("b.txt"));
    window.frame(cx, |window, cx| {
        // 1 度のクリックは仮に見せるだけなので、フォーカスはツリーにある。
        assert!(window.focused(cx).is_some());
    });
    open_popup(cx, window, COMPARE);
    window.press(cx, "6");

    window.wait_gone(cx, POPUP);
    window.wait_for_label(cx, "b.txt（ステージ済み）");
}

#[gpui_kit::test]
fn annotations_are_shown_until_the_text_or_the_head_changes(cx: &mut TestAppContext) {
    const ANNOTATE: &str = "Git Blame で注釈を付ける";
    let (project, _data, window) = project(cx);
    open_file(cx, window, &project, "a.txt");

    open_popup(cx, window, ANNOTATE);
    window.press(cx, "5");
    window.wait(cx, "annotations");
    window.input(cx, "x");
    assert!(!window.has(cx, "annotations"));

    open_popup(cx, window, ANNOTATE);
    window.press(cx, "5");
    window.wait(cx, "annotations");
    // 編集は、調べる前に保存される。
    assert_eq!(project.read("a.txt"), "xone\ntwo\n");
    open_popup(cx, window, "Git Blame の注釈を閉じる");
    window.press(cx, "5");
    window.wait_gone(cx, "annotations");

    open_popup(cx, window, ANNOTATE);
    window.press(cx, "5");
    window.wait(cx, "annotations");
    git(&project.path, &["commit", "-qam", "Second"]);
    wait_for(cx, "コミットで注釈が消えるの", |cx| {
        // 見張りを待たずに読み直す。
        window.frame(cx, |window, cx| {
            crate::workbench::tests::git_state(window, cx)
                .update(cx, crate::git_state::GitState::refresh);
        });
        !window.has(cx, "annotations")
    });
}

#[gpui_kit::test]
fn pushing_asks_first_and_pulling_without_an_upstream_is_explained(cx: &mut TestAppContext) {
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    let project = Dir::repository(&[("a.txt", "one\n")]);
    let url = remote.path().to_str().unwrap();
    git(&project.path, &["remote", "add", "origin", url]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_popup(cx, window, PUSH);
    window.press(cx, "escape");

    macos_key(cx, window, "cmd-t", PullBranch);
    wait_notice(cx, window, "今のブランチに上流がないため、プルできません。");

    macos_key(cx, window, "cmd-shift-k", PushBranch);
    window.wait_for_label(cx, "「main」を origin にプッシュしますか？");
    assert_eq!(git(remote.path(), &["branch"]), "");
    window.click(cx, "ok");
    wait_for(cx, "プッシュ", |_| {
        git(remote.path(), &["branch"]) == "* main\n"
    });
}

#[gpui_kit::test]
fn a_worktree_and_a_branch_can_be_chosen_from_the_popup(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    let other = Dir::empty();
    let path = other.path.join("tree");
    git(
        &project.path,
        &["worktree", "add", "-qb", "topic", path.to_str().unwrap()],
    );

    open_popup(cx, window, "ブランチ…");
    window.press(cx, "7");
    window.wait_for_label(cx, "topic");
    window.press(cx, "escape");
    window.wait_gone(cx, POPUP);

    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(CopyBranchName), cx);
    });
    cx.run_until_parked();
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some("main"));

    let before = cx.windows();
    cx.update(|cx| crate::trust::TrustStore::trust(path.canonicalize().unwrap(), cx));
    open_popup(cx, window, "ワークツリー…");
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(crate::workbench::git_actions::ShowWorktrees), cx);
    });
    let shown = path.canonicalize().unwrap().display().to_string();
    let label = format!("topic — {shown}");
    window.wait_for_label(cx, &label);
    window.frame(cx, |window, cx| {
        use gpui_kit::test::TestEventExt as _;
        let position = window.find_by_label(&label).bounds().center();
        window.pointer_down(position, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(position, gpui_kit::MouseButton::Left, cx);
    });
    let opened = wait_for_project_window(cx, &before);
    opened.wait(
        cx,
        &path
            .canonicalize()
            .unwrap()
            .join("a.txt")
            .display()
            .to_string(),
    );
}

#[gpui_kit::test]
fn restricted_mode_explains_why_git_is_unavailable(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("a.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let before = cx.windows();
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);

    macos_key(cx, window, "ctrl-v", OpenGitPopup);
    wait_notice(cx, window, "制限モードでは、Git を使えません。");
    assert!(!window.has(cx, POPUP));
}

#[gpui_kit::test]
fn the_diff_key_works_in_the_changes_and_still_duplicates_in_the_editor(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    project.write("b.txt", "changed\n");
    open_file(cx, window, &project, "a.txt");
    if cfg!(target_os = "macos") {
        window.press(cx, "cmd-d");
        window.wait_editor(cx, "one\none\ntwo\n");
    }

    window.wait(cx, "change:unstaged:b.txt");
    window.click(cx, "change:unstaged:b.txt");
    macos_key(cx, window, "cmd-d", CompareChanges);
    window.wait_for_label(cx, "b.txt（未ステージ）");
}

#[gpui_kit::test]
fn the_vim_keymap_keeps_ctrl_v_for_the_block_selection(cx: &mut TestAppContext) {
    let (project, _data, window) = project(cx);
    cx.update(|cx| Settings::set_keymap(KeymapScheme::Vim, cx));
    open_file(cx, window, &project, "a.txt");
    wait_for(cx, "Git", |cx| window.has(cx, "branch"));

    window.press(cx, "ctrl-v");
    assert!(!window.has(cx, POPUP));
    window.press(cx, "escape");
    macos_key(cx, window, "ctrl-shift-v", OpenGitPopup);
    assert!(window.has(cx, POPUP));
    window.press(cx, "escape");
    assert!(!window.has(cx, POPUP));

    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RollBackChanges), cx);
    });
    wait_notice(cx, window, NO_CHANGES);
}

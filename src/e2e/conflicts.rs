//! マージやリベースの競合を、画面だけで最後まで終えるか、中止する流れ。

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

use super::refactoring::wait_notice;
use super::{Dir, Win, open_file, open_trusted, start, wait_for, wait_for_watcher};
use crate::git::test_repo::git;
use crate::workbench::OpenCommitPanel;
use crate::workbench::ongoing::{AbortOperation, ContinueOperation, ResolveConflicts};

const BASE: &str = "start\none\n1\n2\n3\n4\n5\ntwo\nend\n";
const BANNER: &str = "ongoing-banner";

/// `a.txt` の 2 か所（近いと `git` が 1 つにまとめる）と `gone.txt` が競合する、`main` と `topic` のあるリポジトリ。`main` にいる。
fn diverged() -> Dir {
    let dir = Dir::repository(&[("a.txt", BASE), ("gone.txt", "base\n")]);
    let commit = |message| {
        git(&dir.path, &["add", "-A"]);
        git(&dir.path, &["commit", "-q", "-m", message]);
    };
    git(&dir.path, &["switch", "-q", "-c", "topic"]);
    dir.write("a.txt", "start\ntopic one\n1\n2\n3\n4\n5\ntopic two\nend\n");
    dir.write("gone.txt", "topic\n");
    commit("On topic");
    git(&dir.path, &["switch", "-q", "main"]);
    dir.write("a.txt", "start\nmain one\n1\n2\n3\n4\n5\nmain two\nend\n");
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    commit("On main");
    dir
}

/// 競合して止まる `git` を実行する。
fn git_stops(dir: &Dir, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(&dir.path)
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{args:?} should stop");
}

fn head(dir: &Dir) -> String {
    git(&dir.path, &["rev-parse", "HEAD"])
}

fn status(dir: &Dir) -> String {
    git(&dir.path, &["status", "--porcelain", "-uno"])
}

fn dispatch(cx: &mut TestAppContext, window: Win, action: impl gpui_kit::Action) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(action), cx);
    });
}

/// 部品の、競合 `ix` を選ぶボタンを押す。
fn choose(cx: &mut TestAppContext, window: Win, button: &'static str, ix: usize) {
    let id = gpui_kit::ElementId::from((button, ix));
    wait_for(cx, "競合を選ぶボタン", |cx| {
        window.frame(cx, |window, _| window.try_find(id.clone()).is_some())
    });
    window.frame(cx, |window, cx| {
        use gpui_kit::test::TestEventExt as _;
        let at = window.find(id).bounds().center();
        window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
    });
}

/// 残りの競合を解決し終えて、続ける。
fn resolve_everything_and_continue(cx: &mut TestAppContext, window: Win, dir: &Dir) {
    dispatch(cx, window, ResolveConflicts);
    window.wait(cx, "close:conflict:a.txt");
    choose(cx, window, "accept-current", 0);
    choose(cx, window, "accept-both", 1);
    window.click(cx, "mark-resolved");
    // 解決すると、次のファイルへ進める。
    window.wait(cx, "next-conflicted-file");
    window.click(cx, "next-conflicted-file");
    window.wait(cx, "close:conflict:gone.txt");
    window.wait(cx, "take-theirs");
    window.click(cx, "take-theirs");
    wait_for(cx, "すべての解決", |_| !status(dir).contains(['U']));
    wait_for(cx, "続けられるの", |cx| {
        window
            .label(cx, BANNER)
            .is_some_and(|label| label.contains("競合はありません。続けられます。"))
    });
    window.click(cx, "continue-operation");
    window.wait_gone(cx, BANNER);
}

#[gpui_kit::test]
fn a_merge_with_conflicts_is_finished_on_the_screen(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = diverged();
    git_stops(&dir, &["merge", "topic"]);
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, BANNER);

    // 一覧の競合しているファイルからも開ける。
    dispatch(cx, window, OpenCommitPanel);
    window.wait(cx, "change:conflicts:a.txt");
    window.double_click(cx, "change:conflicts:a.txt");
    window.wait(cx, "close:conflict:a.txt");

    resolve_everything_and_continue(cx, window, &dir);
    assert_eq!(
        dir.read("a.txt"),
        "start\nmain one\n1\n2\n3\n4\n5\nmain two\ntopic two\nend\n"
    );
    assert_eq!(dir.read("gone.txt"), "topic\n");
    assert_eq!(status(&dir), "");
    assert_eq!(
        git(&dir.path, &["log", "-1", "--format=%s %P"])
            .split_whitespace()
            .count(),
        // 「Merge branch 'topic'」と、2 つの親。
        5
    );
}

#[gpui_kit::test]
fn a_rebase_with_conflicts_is_finished_on_the_screen(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = diverged();
    git(&dir.path, &["switch", "-q", "topic"]);
    git_stops(&dir, &["rebase", "main"]);
    let window = open_trusted(cx, &dir.path);
    window.wait_label(
        cx,
        BANNER,
        "「topic」のリベースの途中です（1 / 1） 競合しているファイル: 残り 2 個",
    );

    resolve_everything_and_continue(cx, window, &dir);
    // リベースでは、現在の側がリベース先（main）になる。
    assert_eq!(
        dir.read("a.txt"),
        "start\nmain one\n1\n2\n3\n4\n5\nmain two\ntopic two\nend\n"
    );
    assert_eq!(
        git(&dir.path, &["log", "-2", "--format=%s"]),
        "On topic\nOn main\n"
    );
    assert_eq!(git(&dir.path, &["branch", "--show-current"]), "topic\n");
}

#[gpui_kit::test]
fn aborting_asks_first_and_returns_to_where_it_started(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = diverged();
    let before = head(&dir);
    git_stops(&dir, &["merge", "topic"]);
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, BANNER);

    // 競合が残っている間は続けられず、理由が知らされる。
    dispatch(cx, window, ContinueOperation);
    wait_notice(cx, window, "競合しているファイルが残っています");

    dispatch(cx, window, AbortOperation);
    window.wait_for_label(cx, "マージを中止しますか？");
    assert!(
        status(&dir).contains('U'),
        "nothing happens before confirming"
    );
    window.click(cx, "ok");
    window.wait_gone(cx, BANNER);
    assert_eq!((head(&dir), status(&dir)), (before, String::new()));
    assert_eq!(
        dir.read("a.txt"),
        "start\nmain one\n1\n2\n3\n4\n5\nmain two\nend\n"
    );
}

#[gpui_kit::test]
fn the_rest_can_be_resolved_by_hand(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = diverged();
    git_stops(&dir, &["merge", "topic"]);
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, BANNER);
    dispatch(cx, window, ResolveConflicts);

    choose(cx, window, "accept-incoming", 0);
    window.click(cx, "edit-conflict");
    window.wait(cx, &dir.tab("a.txt"));
    let text = dir.read("a.txt");
    assert!(text.starts_with("start\ntopic one\n1\n2\n3\n4\n5\n<<<<<<< HEAD\nmain two\n"));
    window.wait_editor(cx, &text);

    // 残りを手で直すと、選ぶ画面にも反映される。
    window.press(cx, &super::secondary("a"));
    window.input(cx, "by hand\n");
    dispatch(cx, window, ResolveConflicts);
    window.wait_for_label(cx, "解決済みにする");
    wait_for(cx, "手直しの保存", |_| {
        dir.read("a.txt") == "by hand\n"
    });
    wait_for(cx, "手直しの反映", |cx| {
        !window.has(cx, "conflicts-left")
    });
    window.click(cx, "mark-resolved");
    wait_for(cx, "ステージ", |_| status(&dir).contains("M  a.txt"));
    assert_eq!(dir.read("a.txt"), "by hand\n");
}

#[gpui_kit::test]
fn a_file_changed_outside_is_not_overwritten(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = diverged();
    git_stops(&dir, &["merge", "topic"]);
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, BANNER);
    wait_for_watcher(cx, window, &dir);
    open_file(cx, window, &dir, "a.txt");
    dispatch(cx, window, ResolveConflicts);
    choose(cx, window, "accept-current", 0);
    choose(cx, window, "accept-current", 1);

    // 見張りが知らせる前に、解決済みにする。
    let outside = dir.read("a.txt").replace("start", "changed outside");
    dir.write("a.txt", &outside);
    window.click(cx, "mark-resolved");

    wait_notice(cx, window, "表示した後にファイルが変わった");
    assert_eq!(dir.read("a.txt"), outside);
    assert!(status(&dir).contains("UU a.txt"));
}

#[gpui_kit::test]
fn unsaved_edits_in_the_editor_are_not_overwritten(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = diverged();
    git_stops(&dir, &["merge", "topic"]);
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, BANNER);
    open_file(cx, window, &dir, "a.txt");
    // 自動保存の前に外で変わると、打った分は保存できないまま残る。
    window.input(cx, "typed ");
    let outside = dir.read("a.txt").replace("start", "changed outside");
    dir.write("a.txt", &outside);

    dispatch(cx, window, ResolveConflicts);
    choose(cx, window, "accept-current", 0);
    choose(cx, window, "accept-current", 1);
    window.click(cx, "mark-resolved");

    wait_notice(cx, window, "エディタに、保存できていない変更があります");
    assert_eq!(dir.read("a.txt"), outside);
    assert!(status(&dir).contains("UU a.txt"));
}

#[gpui_kit::test]
fn a_stash_conflict_has_nothing_to_continue_or_abort(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = Dir::repository(&[("a.txt", "base\n")]);
    dir.write("a.txt", "stashed\n");
    git(&dir.path, &["stash", "-q"]);
    dir.write("a.txt", "main\n");
    git(&dir.path, &["commit", "-qam", "On main"]);
    git_stops(&dir, &["stash", "apply"]);
    let window = open_trusted(cx, &dir.path);

    window.wait(cx, BANNER);
    assert!(!window.has(cx, "continue-operation"));
    assert!(!window.has(cx, "abort-operation"));
    window.click(cx, "resolve-conflicts");
    choose(cx, window, "accept-incoming", 0);
    window.click(cx, "mark-resolved");
    window.wait_gone(cx, BANNER);
    assert_eq!(dir.read("a.txt"), "stashed\n");
}

#[gpui_kit::test]
fn revoking_trust_closes_the_conflicts(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = diverged();
    git_stops(&dir, &["merge", "topic"]);
    let window = open_trusted(cx, &dir.path);
    window.wait(cx, BANNER);
    dispatch(cx, window, ResolveConflicts);
    window.wait(cx, "close:conflict:a.txt");

    dispatch(cx, window, crate::windows::RevokeTrust);
    window.wait_gone(cx, "close:conflict:a.txt");
    assert!(!window.has(cx, BANNER));
    dispatch(cx, window, ContinueOperation);
    wait_notice(cx, window, "制限モードでは、Git を使えません。");
}

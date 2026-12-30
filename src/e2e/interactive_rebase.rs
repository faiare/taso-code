//! 対話的なリベースを、ログの右クリックから画面だけで行う流れ。

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{MouseButton, TestAppContext};

use super::refactoring::wait_notice;
use super::tools::press_label;
use super::{Dir, Win, element_id, open_trusted, start, wait_for};
use crate::git::test_repo::{commit, git};
use crate::workbench::rebase::RebaseInteractively;

const ITEM: &str = "ここから対話的にリベース…";
const BANNER: &str = "ongoing-banner";

fn oid(dir: &Dir, rev: &str) -> String {
    git(&dir.path, &["rev-parse", rev]).trim().to_owned()
}

fn subjects(dir: &Dir) -> Vec<String> {
    let output = git(&dir.path, &["log", "--format=%s"]);
    output.lines().map(str::to_owned).collect()
}

fn dispatch(cx: &mut TestAppContext, window: Win, action: impl gpui_kit::Action) {
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(action), cx);
    });
}

fn show_log(cx: &mut TestAppContext, window: Win) {
    if !window.tool_open(cx, "git") {
        window.toggle_tool(cx, "git");
    }
}

/// ログでコミット `oid` を選び、そこからのリベースのダイアログを開く。
fn open_dialog(cx: &mut TestAppContext, window: Win, oid: &str) {
    show_log(cx, window);
    window.click(cx, oid);
    dispatch(cx, window, RebaseInteractively);
    window.wait(cx, &format!("rebase:{oid}"));
}

/// 結果の、新しい順のラベル。
fn results(cx: &mut TestAppContext, window: Win) -> Vec<String> {
    window.frame(cx, |window, _| {
        (0u64..)
            .map_while(|row| {
                let id = gpui_kit::ElementId::from(("rebase-result", row));
                window.try_find(id)?.label().map(str::to_owned)
            })
            .collect()
    })
}

#[gpui_kit::test]
fn commits_are_rearranged_after_checking_the_result(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = Dir::repository(&[]);
    for name in ["a", "b", "c", "d"] {
        commit(&dir.path, name, &format!("Add {name}"));
    }
    git(
        &dir.path,
        &["update-ref", "refs/remotes/origin/main", "HEAD~3"],
    );
    let [a, c, d] = ["HEAD~3", "HEAD~1", "HEAD"].map(|rev| oid(&dir, rev));
    let window = open_trusted(cx, &dir.path);

    // 右クリックのメニューから開く。
    show_log(cx, window);
    window.wait(cx, &a);
    window.frame(cx, |window, cx| window.right_click(element_id(&a), cx));
    press_label(cx, window, ITEM, MouseButton::Left);
    window.wait(cx, &format!("rebase:{a}"));
    assert_eq!(
        results(cx, window),
        [
            "Add d, そのまま",
            "Add c, そのまま",
            "Add b, そのまま",
            "Add a, そのまま"
        ]
    );
    // 何も変えていなければ、理由を出して閉じない。
    window.click(cx, "ok");
    window.wait_label(cx, "rebase-problem", "まだ何も変えていません。");
    assert!(!window.has(cx, "rebase-published"));

    // d を c の下へ動かして b にまとめ、c を消す。キーは、フォーカスのある一覧に効く。
    window.click(cx, &format!("rebase:{c}"));
    window.press(cx, "alt-up");
    window.click(cx, "rebase-drop");
    window.click(cx, &format!("rebase:{d}"));
    window.click(cx, "rebase-squash");
    assert!(!window.has(cx, "rebase-published"));
    assert_eq!(
        results(cx, window),
        ["Add b, 2 件をまとめる", "Add a, そのまま"]
    );
    window.click(cx, "ok");
    wait_for(cx, "書き換え", |_| {
        subjects(&dir) == ["Add b", "Add a", "Initial commit"]
    });
    wait_notice(cx, window, "コミットを書き換えました");
    assert_eq!(
        git(&dir.path, &["log", "-1", "--format=%B"]).trim(),
        "Add b\n\nAdd d"
    );
    assert_eq!(oid(&dir, "HEAD~1"), a);
    assert!(dir.join("d").exists() && !dir.join("c").exists());
}

#[gpui_kit::test]
fn a_reworded_commit_warns_when_it_was_pushed_and_can_be_cancelled(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = Dir::repository(&[]);
    for name in ["a", "b"] {
        commit(&dir.path, name, &format!("Add {name}"));
    }
    git(
        &dir.path,
        &["update-ref", "refs/remotes/origin/main", "HEAD~1"],
    );
    let (a, head) = (oid(&dir, "HEAD~1"), oid(&dir, "HEAD"));
    let window = open_trusted(cx, &dir.path);

    let reword = |cx: &mut TestAppContext| {
        open_dialog(cx, window, &a);
        window.press(cx, "tab");
        wait_for(cx, "メッセージの欄", |cx| {
            window.press(cx, "tab");
            window.frame(cx, |window, cx| window.focused_input(cx).is_some())
        });
        window.input(cx, "Reworded: ");
        wait_for(cx, "結果の並び", |cx| {
            results(cx, window)
                .last()
                .is_some_and(|label| label.contains("Reworded: ") && label.ends_with("作り直す"))
        });
        assert!(
            window
                .label(cx, "rebase-published")
                .unwrap()
                .contains("プッシュ済みのコミットを 1 件")
        );
    };
    reword(cx);
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "ok");
    assert_eq!(oid(&dir, "HEAD"), head);

    reword(cx);
    window.click(cx, "ok");
    wait_for(cx, "書き換え", |_| {
        subjects(&dir)[1].contains("Reworded: ")
    });
    wait_notice(cx, window, "コミットを書き換えました");
}

#[gpui_kit::test]
fn a_conflict_is_resolved_and_continued_or_aborted(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = Dir::repository(&[("a.txt", "base\n")]);
    for text in ["one", "two"] {
        dir.write("a.txt", &format!("{text}\n"));
        git(&dir.path, &["commit", "-qam", text]);
    }
    let (one, before) = (oid(&dir, "HEAD~1"), oid(&dir, "HEAD"));
    let window = open_trusted(cx, &dir.path);
    let swap = |cx: &mut TestAppContext| {
        open_dialog(cx, window, &one);
        window.press(cx, "alt-up");
        window.click(cx, "ok");
        window.wait(cx, BANNER);
    };

    swap(cx);
    window.wait_label(
        cx,
        BANNER,
        "「main」のリベースの途中です（1 / 2） 競合しているファイル: 残り 1 個",
    );
    window.click(cx, "abort-operation");
    window.click(cx, "ok");
    window.wait_gone(cx, BANNER);
    assert_eq!(oid(&dir, "HEAD"), before);
    window.wait_dialog_closed(cx, "ok");

    wait_for(cx, "読み直し", |cx| window.has(cx, &one));
    swap(cx);
    for step in 1..=2 {
        let text = format!("（{step} / 2） 競合しているファイル: 残り 1 個");
        wait_for(cx, "競合", |cx| {
            window
                .label(cx, BANNER)
                .is_some_and(|label| label.contains(&text))
        });
        window.click(cx, "resolve-conflicts");
        let button = gpui_kit::ElementId::from(("accept-incoming", 0usize));
        wait_for(cx, "競合を選ぶボタン", |cx| {
            window.frame(cx, |window, _| window.try_find(button.clone()).is_some())
        });
        window.frame(cx, |window, cx| {
            use gpui_kit::test::TestEventExt as _;
            let at = window.find(button).bounds().center();
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
        window.click(cx, "mark-resolved");
        wait_for(cx, "続けられるの", |cx| {
            window
                .label(cx, BANNER)
                .is_some_and(|label| label.contains("続けられます。"))
        });
        window.click(cx, "continue-operation");
    }
    window.wait_gone(cx, BANNER);
    assert_eq!(
        subjects(&dir),
        ["one", "two", "Add files", "Initial commit"]
    );
}

#[gpui_kit::test]
fn what_cannot_be_rebased_is_explained(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().unwrap();
    start(cx, data.path());
    let dir = Dir::repository(&[("a.txt", "one\n")]);
    let head = oid(&dir, "HEAD");
    let window = open_trusted(cx, &dir.path);
    show_log(cx, window);
    window.wait(cx, &head);
    dispatch(cx, window, RebaseInteractively);
    wait_notice(cx, window, "いちばん古いコミットを選んでください");

    window.click(cx, &head);
    dir.write("a.txt", "changed\n");
    dispatch(cx, window, RebaseInteractively);
    wait_notice(cx, window, "コミットしていない変更があります");
    assert!(!window.has(cx, "ok"));
}

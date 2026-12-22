//! プロジェクトの開き方・起動し直し・複数のウィンドウ。

use std::fs;

use gpui_kit::{TestAppContext, px, size};

use super::{
    Dir, keep_restricted, open_file, open_trusted, open_welcome, secondary, start, wait_for,
    wait_for_project_window, welcome_window,
};

/// 最近のプロジェクトに `dir` がある状態の、データディレクトリ。
fn data_dir_with_recent(dir: &Dir) -> Dir {
    let data = Dir::empty();
    data.write("recent-projects", &format!("{}\n", dir.path.display()));
    data
}

#[gpui_kit::test]
fn trusting_a_recent_project_shows_its_tree_and_git_information(cx: &mut TestAppContext) {
    let project = Dir::repository(&[]);
    let data = data_dir_with_recent(&project);
    start(cx, &data.path);
    let welcome = open_welcome(cx);

    let before = cx.windows();
    welcome.click(cx, &project.path.display().to_string());
    let window = wait_for_project_window(cx, &before);
    window.click(cx, "ok");

    window.wait_label(cx, "branch", "main");
    window.wait(cx, &project.row("README.md"));
    window.wait_for_label(cx, "Initial commit");
    assert!(!window.has(cx, "trust"));
    wait_for(cx, "信頼の保存", |_| {
        data.read("trusted-projects") == format!("{}\n", project.path.display())
    });
}

#[gpui_kit::test]
fn restricted_mode_edits_files_without_running_git_until_trusted(cx: &mut TestAppContext) {
    let project = Dir::repository(&[("note.txt", "one\n")]);
    project.write("note.txt", "one\nchanged\n");
    // `git status` を実行すると印のファイルができる設定。
    let hook = Dir::empty();
    let ran = hook.join("ran");
    hook.write(
        "monitor.sh",
        &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display()),
    );
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(hook.join("monitor.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    crate::git::test_repo::git(
        &project.path,
        &["config", "core.fsmonitor", &hook.row("monitor.sh")],
    );
    let data = data_dir_with_recent(&project);
    start(cx, &data.path);
    let welcome = open_welcome(cx);

    let before = cx.windows();
    welcome.click(cx, &project.path.display().to_string());
    let window = wait_for_project_window(cx, &before);
    keep_restricted(cx, window);

    open_file(cx, window, &project, "note.txt");
    window.input(cx, "two ");
    window.press(cx, &secondary("s"));
    wait_for(cx, "保存", |_| {
        project.read("note.txt") == "two one\nchanged\n"
    });

    // 保存まで終わっても、Git は呼ばれていない。
    assert!(!ran.exists());
    assert!(window.has(cx, "trust"));
    assert!(!window.has(cx, "branch"));
    assert!(!window.has(cx, "working-changes"));
    assert_eq!(
        window.label(cx, &project.row("note.txt")).as_deref(),
        Some("note.txt")
    );
    assert_eq!(data.read("trusted-projects"), "");

    // 帯から信頼すると、Git が動き出す。
    window.click(cx, "trust");
    window.wait_label(cx, "branch", "main");
    window.wait_label(cx, &project.row("note.txt"), "note.txt、変更・未ステージ");
    assert!(ran.exists());
}

#[gpui_kit::test]
fn restarting_restores_recent_projects_trust_window_size_and_panes(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let project = Dir::repository(&[]);
    let data = Dir::empty();
    let resized = size(px(1000.), px(700.));

    start(first, &data.path);
    let window = open_trusted(first, &project.path);
    window.wait_label(first, "branch", "main");
    first.simulate_window_resize(window.0, resized);
    first.run_until_parked();
    window.toggle_tool(first, "git");
    window.toggle_tool(first, "notifications");
    // 終了の直前の変更も、終了時に書き出される。
    first.quit();

    start(second, &data.path);
    let welcome = open_welcome(second);
    let before = second.windows();
    welcome.click(second, &project.path.display().to_string());
    let window = wait_for_project_window(second, &before);

    // ブランチが出るのは、信頼が残っているから。
    window.wait_label(second, "branch", "main");
    assert!(!window.has(second, "ok"));
    assert!(!window.has(second, "trust"));
    assert_eq!(
        window.frame(second, |window, _| window.viewport_size()),
        resized
    );
    assert!(window.tool_open(second, "project"));
    assert!(!window.tool_open(second, "git"));
    assert!(window.tool_open(second, "notifications"));
    assert!(!window.has(second, "working-changes"));
}

#[gpui_kit::test]
fn two_project_windows_work_independently_and_welcome_returns_after_both(cx: &mut TestAppContext) {
    let alpha = Dir::repository(&[("note.txt", "alpha\n")]);
    let beta = Dir::repository(&[("note.txt", "beta\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let first = open_trusted(cx, &alpha.path);
    let second = open_trusted(cx, &beta.path);
    assert_eq!(cx.windows().len(), 2);
    first.wait_label(cx, "branch", "main");
    second.wait_label(cx, "branch", "main");

    open_file(cx, first, &alpha, "note.txt");
    first.input(cx, "edited ");
    first.press(cx, &secondary("s"));
    first.wait_label(cx, &alpha.row("note.txt"), "note.txt、変更・未ステージ");
    first.toggle_tool(cx, "git");

    assert_eq!(beta.read("note.txt"), "beta\n");
    assert!(second.tool_open(cx, "git"));
    assert!(!second.has(cx, &beta.tab("note.txt")));
    assert_eq!(
        second.label(cx, &beta.row("note.txt")).as_deref(),
        Some("note.txt")
    );

    // 片方を閉じても、もう片方が残り、ウェルカム画面は出ない。
    first.press(cx, &secondary("w"));
    assert!(first.is_open(cx));
    first.press(cx, &secondary("w"));
    wait_for(cx, "1 つ目を閉じるの", |cx| !first.is_open(cx));
    assert_eq!(cx.windows(), [second.0]);
    assert!(welcome_window(cx).is_none());

    second.wait(cx, &beta.row("note.txt"));
    second.press(cx, &secondary("w"));
    wait_for(cx, "ウェルカム画面に戻るの", |cx| {
        !second.is_open(cx) && welcome_window(cx).is_some()
    });
    assert_eq!(cx.windows().len(), 1);
}

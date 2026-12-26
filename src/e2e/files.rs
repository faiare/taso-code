//! プロジェクトを開かずに、ファイルだけを編集する流れ。

use std::path::PathBuf;

use futures::channel::mpsc;
use gpui_kit::{TestAppContext, VisualTestContext, px, size};

use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, open_welcome, secondary, start, wait_for,
    wait_for_project_window, welcome_window,
};
use crate::windows;

fn open_paths(cx: &mut TestAppContext, paths: &[PathBuf]) {
    let paths = paths.to_vec();
    cx.update(|cx| windows::open_paths(paths, cx));
    cx.run_until_parked();
}

/// `dir` の `name` を単体で開き、中身が出るまで待つ。
#[track_caller]
pub(super) fn open_single(cx: &mut TestAppContext, dir: &Dir, name: &str) -> Win {
    open_paths(cx, &[dir.join(name)]);
    wait_for(cx, "ファイルのウィンドウ", |cx| {
        cx.windows()
            .into_iter()
            .any(|window| Win(window).has(cx, &dir.tab(name)))
    });
    let window = cx
        .windows()
        .into_iter()
        .map(Win)
        .find(|window| window.has(cx, &dir.tab(name)))
        .expect("file window");
    window.wait_editor(cx, &dir.read(name));
    window
}

#[gpui_kit::test]
fn files_chosen_in_the_welcome_window_are_edited_without_a_project(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = open_welcome(cx);

    welcome.click(cx, "open-files");
    let chosen = vec![files.join("a.txt"), files.join("b.txt")];
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.files && options.multiple && !options.directories);
        Some(chosen)
    });
    wait_for(cx, "ウェルカム画面が閉じるの", |cx| {
        welcome_window(cx).is_none()
    });

    // 2 つのファイルは、1 つのウィンドウのタブになる。
    assert_eq!(cx.windows().len(), 1);
    let window = Win(cx.windows()[0]);
    window.wait(cx, &files.tab("a.txt"));
    window.wait(cx, &files.tab("b.txt"));
    // 信頼を尋ねず、ツールウィンドウも持たない。
    assert!(!window.has(cx, "ok"));
    assert!(!window.has(cx, "project"));

    let window = open_single(cx, &files, "a.txt");
    assert_eq!(cx.windows().len(), 1);
    let title = VisualTestContext::from_window(window.0, cx).window_title();
    assert!(title.is_some_and(|title| title.starts_with("a.txt — ")));
    window.input(cx, "x");
    wait_for(cx, "自動保存", |_| files.read("a.txt") == "xone\n");
    window.press(cx, &secondary("d"));
    window.wait_editor(cx, "xone\nxone\n");
    wait_for(cx, "自動保存", |_| {
        files.read("a.txt") == "xone\nxone\n"
    });

    // ⌘W はタブを閉じ、タブがなくなればウィンドウを閉じる。
    for _ in 0..3 {
        window.press(cx, &secondary("w"));
    }
    wait_for(cx, "ウェルカム画面に戻るの", |cx| {
        welcome_window(cx).is_some()
    });
    assert_eq!(cx.windows().len(), 1);
    assert_eq!(data.read("recent-projects"), "");
}

#[gpui_kit::test]
fn a_file_inside_an_open_project_opens_in_the_innermost_one(cx: &mut TestAppContext) {
    let outer = Dir::with_files(&[("outer.txt", "outer\n"), ("inner/inner.txt", "inner\n")]);
    let other = Dir::with_files(&[("other.txt", "other\n")]);
    std::os::unix::fs::symlink(other.join("other.txt"), outer.join("link.txt")).unwrap();
    let data = Dir::empty();
    start(cx, &data.path);
    let outer_window = open_trusted(cx, &outer.path);
    let inner_window = open_trusted(cx, &outer.join("inner"));

    assert!(open_single(cx, &outer, "inner/inner.txt") == inner_window);
    assert!(open_single(cx, &outer, "outer.txt") == outer_window);
    // プロジェクトの中のリンクは、行き先が外にあってもプロジェクトのもの。
    assert!(open_single(cx, &outer, "link.txt") == outer_window);
    assert_eq!(cx.windows().len(), 2);

    let single = open_single(cx, &other, "other.txt");
    assert!(single != outer_window && single != inner_window);
    assert_eq!(cx.windows().len(), 3);
}

#[gpui_kit::test]
fn a_directory_and_its_file_opened_together_share_the_project_window(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);

    open_paths(cx, &[project.path.clone(), project.join("a.txt")]);

    let window = wait_for_project_window(cx, &[]);
    window.wait(cx, &project.tab("a.txt"));
    assert_eq!(cx.windows().len(), 1);
    // 信頼を尋ねている間に打った文字は、裏のエディタに届かない。
    window.wait(cx, "ok");
    window.input(cx, "x");
    keep_restricted(cx, window);
    open_file(cx, window, &project, "a.txt");
    assert_eq!(window.editor_text(cx).as_deref(), Some("one\n"));
}

#[gpui_kit::test]
fn missing_paths_are_reported_and_the_others_are_opened(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("a.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);

    open_paths(cx, &[files.join("gone.txt")]);
    wait_for(cx, "ウェルカム画面", |cx| {
        welcome_window(cx).is_some()
    });
    let welcome = welcome_window(cx).expect("welcome window");
    let error = welcome.label(cx, "open-error").expect("error");
    assert!(error.ends_with("gone.txt がありません"), "{error}");

    open_paths(cx, &[files.join("gone.txt"), files.join("a.txt")]);
    let window = open_single(cx, &files, "a.txt");
    assert!(!welcome.is_open(cx));
    assert_eq!(cx.windows(), [window.0]);
}

#[gpui_kit::test]
fn changes_on_disk_are_shown_and_never_overwritten_silently(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("a.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_single(cx, &files, "a.txt");

    // 見張りは始まる前の変更を知らせないので、届くまで書き直す。
    let mut count = 0;
    wait_for(cx, "外での変更", |cx| {
        count += 1;
        files.write("a.txt", &format!("{count}\n"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        window.editor_text(cx).is_some_and(|text| text != "one\n")
    });
    // 見張りの残りの知らせが届いて、最後の中身に落ち着くのを待つ。
    window.wait_editor(cx, &format!("{count}\n"));

    window.input(cx, "mine ");
    files.write("a.txt", "outside\n");
    assert!(!window.request_close(cx));
    window.click(cx, "cancel");
    window.wait_dialog_closed(cx, "save");
    assert_eq!(files.read("a.txt"), "outside\n");

    // 終了でも、同じように尋ねる。
    window.press(cx, &secondary("q"));
    window.click(cx, "discard");
    assert_eq!(files.read("a.txt"), "outside\n");
    // 終了が決まったので、閉じてもウェルカム画面に戻らない。
    window.frame(cx, |window, _| window.remove_window());
    cx.run_until_parked();
    assert_eq!(cx.windows(), []);
}

#[gpui_kit::test]
fn the_window_size_is_remembered_apart_from_projects(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let files = Dir::with_files(&[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let data = Dir::empty();
    let resized = size(px(800.), px(500.));
    start(first, &data.path);
    let window = open_single(first, &files, "a.txt");
    first.simulate_window_resize(window.0, resized);
    first.run_until_parked();
    first.quit();

    start(second, &data.path);
    let window = open_single(second, &files, "b.txt");

    assert_eq!(
        window.frame(second, |window, _| window.viewport_size()),
        resized
    );
    // 前に開いていたファイルは戻さない。
    assert!(!window.has(second, &files.tab("a.txt")));
    for name in [
        "window-states",
        "recent-projects",
        "trusted-projects",
        "sessions",
    ] {
        assert_eq!(data.read(name), "", "{name}");
    }
}

/// OS が渡す URL の列に `paths` を入れたもの。空白などは `%20` の形になる。
fn urls(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| format!("file://{}", path.display()).replace(' ', "%20"))
        .collect()
}

#[gpui_kit::test]
fn paths_handed_over_before_and_after_the_launch_are_opened(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("a.txt", "one\n"), ("b c.txt", "two\n")]);
    let project = Dir::with_files(&[("in.txt", "three\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let (sender, receiver) = mpsc::unbounded();
    // 起動が終わる前に届いたもの。
    sender
        .unbounded_send(urls(&[files.join("b c.txt")]))
        .unwrap();
    let arguments = vec![files.join("a.txt")];
    cx.update(|cx| windows::launch(arguments, receiver, cx));

    wait_for(cx, "2 つのタブ", |cx| {
        cx.windows().into_iter().any(|window| {
            let window = Win(window);
            window.has(cx, &files.tab("a.txt")) && window.has(cx, &files.tab("b c.txt"))
        })
    });
    assert_eq!(cx.windows().len(), 1);

    // 起動した後に、ディレクトリ（URL は `/` で終わる）とその中のファイルが届いた。
    let mut opened = urls(&[project.path.clone(), project.join("in.txt")]);
    opened[0].push('/');
    opened.push("https://example.com/".to_owned());
    sender.unbounded_send(opened).unwrap();
    wait_for(cx, "プロジェクトのタブ", |cx| {
        cx.windows()
            .into_iter()
            .any(|window| Win(window).has(cx, &project.tab("in.txt")))
    });
    assert_eq!(cx.windows().len(), 2);
}

#[gpui_kit::test]
fn launching_without_paths_shows_the_welcome_window(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let (_sender, receiver) = mpsc::unbounded();
    cx.update(|cx| windows::launch(Vec::new(), receiver, cx));
    wait_for(cx, "ウェルカム画面", |cx| {
        welcome_window(cx).is_some()
    });
    assert_eq!(cx.windows().len(), 1);
}

#[gpui_kit::test]
fn a_development_build_explains_why_the_command_cannot_be_installed(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = open_welcome(cx);

    cx.dispatch_action(welcome.0, windows::InstallCommandLineTool);

    welcome.wait(cx, "command-line-tool-failure");
    let reason = welcome.label(cx, "command-line-tool-failure").unwrap();
    assert!(reason.contains("開発用のビルド"), "{reason}");
}

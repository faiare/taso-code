//! ファイルツリーでディレクトリを除外する流れ。

use gpui_kit::{MouseButton, TestAppContext};

use super::shortcuts::{open_search, results, wait_first_result};
use super::tools::press_label;
use super::{Dir, Win, open_trusted, start, wait_for};
use crate::windows;

#[gpui_kit::test]
fn directories_are_excluded_from_the_tree_and_the_choice_is_kept(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("Cargo.toml", ""),
        ("target/built.txt", ""),
        ("legacy/ancient.txt", ""),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, &project.row("target"), "target、除外");
    window.wait_label(cx, &project.row("legacy"), "legacy");

    press_label(cx, window, "legacy", MouseButton::Right);
    press_label(cx, window, "除外する", MouseButton::Left);
    window.wait_label(cx, &project.row("legacy"), "legacy、除外");
    press_label(cx, window, "target、除外", MouseButton::Right);
    press_label(cx, window, "除外を解除", MouseButton::Left);
    window.wait_label(cx, &project.row("target"), "target");

    // 除外したものも、ツリーから開ける。
    window.click(cx, &project.row("legacy"));
    window.wait_label(cx, &project.row("legacy/ancient.txt"), "ancient.txt、除外");
    window.click(cx, &project.row("legacy/ancient.txt"));
    window.wait(cx, &project.tab("legacy/ancient.txt"));
    window.click(cx, &project.tab("legacy/ancient.txt"));
    open_search(cx, window);
    window.input(cx, "txt");
    wait_first_result(cx, window, "built.txt");
    let found = results(cx, window);
    assert!(!found.contains(&"ancient.txt".to_owned()), "{found:?}");
    window.press(cx, "escape");

    // 開き直しても、決めたとおりになる。
    window.frame(cx, |window, _| window.remove_window());
    cx.run_until_parked();
    let before = cx.windows();
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    wait_for(cx, "開き直したウィンドウ", |cx| {
        cx.windows().iter().any(|window| !before.contains(window))
    });
    let reopened = cx
        .windows()
        .into_iter()
        .find(|window| !before.contains(window))
        .map(Win)
        .expect("project window");
    reopened.wait_label(cx, &project.row("legacy"), "legacy、除外");
    reopened.wait_label(cx, &project.row("target"), "target");
}

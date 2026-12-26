//! ファイルツリーで、子がディレクトリ 1 つだけの並びを 1 行にまとめ、分ける流れ。

use gpui_kit::{MouseButton, TestAppContext};

use super::tools::press_label;
use super::{Dir, Win, open_trusted, start, wait_for, wait_for_watcher};
use crate::windows;

#[gpui_kit::test]
fn nested_directories_share_a_row_until_they_are_split(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("jp/co/taso/Main.kt", ""), ("a.txt", "")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let taso = project.row("jp/co/taso");
    window.wait_label(cx, &taso, "jp/co/taso");
    window.click(cx, &taso);
    window.wait(cx, &project.row("jp/co/taso/Main.kt"));

    // 外での変更で、途中の階層が分かれ、また 1 行に戻る。開いていたものは開いたまま。
    wait_for_watcher(cx, window, &project);
    project.write("jp/notes.txt", "");
    window.wait(cx, &project.row("jp/notes.txt"));
    window.wait_label(cx, &project.row("jp"), "jp");
    window.wait_label(cx, &taso, "co/taso");
    assert!(window.has(cx, &project.row("jp/co/taso/Main.kt")));
    std::fs::remove_file(project.join("jp/notes.txt")).unwrap();
    window.wait_label(cx, &taso, "jp/co/taso");
    assert!(window.has(cx, &project.row("jp/co/taso/Main.kt")));

    press_label(cx, window, "jp/co/taso", MouseButton::Right);
    press_label(cx, window, "ツリー", MouseButton::Left);
    press_label(cx, window, "階層ごとの行に分ける", MouseButton::Left);
    for (path, label) in [("jp", "jp"), ("jp/co", "co"), ("jp/co/taso", "taso")] {
        window.wait_label(cx, &project.row(path), label);
    }

    // 開き直しても、分けて出し、開いていたものを開く。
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
    reopened.wait_label(cx, &taso, "taso");
    reopened.wait(cx, &project.row("jp/co/taso/Main.kt"));

    press_label(cx, reopened, "co", MouseButton::Right);
    press_label(cx, reopened, "ツリー", MouseButton::Left);
    press_label(cx, reopened, "1 行にまとめる", MouseButton::Left);
    reopened.wait_label(cx, &taso, "jp/co/taso");
}

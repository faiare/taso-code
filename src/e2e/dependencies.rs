//! `package.json` の依存の版を、開いた画面から使う流れ。レジストリは偽物。

use gpui_kit::TestAppContext;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use serde_json::json;

use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, start, wait_for, wait_for_watcher,
};
use crate::dependencies::tests::{FakeRegistry, MANIFEST, lock};
use crate::lsp::tests::FakePhpServer;
use crate::windows;
use crate::workbench::tests::language_servers;

fn project() -> Dir {
    Dir::with_files(&[
        ("package.json", MANIFEST),
        ("package-lock.json", &lock("1.0.0")),
    ])
}

fn menu(cx: &mut TestAppContext, window: Win) -> Vec<String> {
    window.frame(cx, |window, cx| match window.focused_input(cx) {
        Some(AnyInputState::Editor(state)) => {
            let menu = state.read(cx).completion_menu_state();
            let labels = menu.items.iter().map(|item| item.label.clone());
            if menu.open {
                labels.collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    })
}

#[gpui_kit::test]
fn a_vulnerable_dependency_is_a_problem_until_the_lock_file_is_updated(cx: &mut TestAppContext) {
    let project = project();
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(FakeRegistry::install);
    // JSON のサーバーを動かす Node.js は、見つからないことにする。
    let empty = FakePhpServer::new(&json!({}));
    let window = open_trusted(cx, &project.path);
    let servers = language_servers(cx, window.0);
    cx.update(|cx| servers.update(cx, |servers, _| empty.serve(servers)));
    wait_for_watcher(cx, window, &project);
    window.toggle_tool(cx, "problems");
    open_file(cx, window, &project, "package.json");
    window.wait_label(
        cx,
        "problem:1",
        "警告、3 行、a 1.0.0 には既知の脆弱性が 1 件あります",
    );

    project.write("package-lock.json", &lock("1.2.0"));
    window.wait_gone(cx, "problem:1");

    // `"a": "` の後ろで打つ。
    window.press(cx, "down");
    window.press(cx, "down");
    for _ in 0..10 {
        window.press(cx, "right");
    }
    window.press(cx, "shift-end");
    window.input(cx, "~");
    wait_for(cx, "版の候補", |cx| {
        menu(cx, window) == ["~2.1.0", "~1.2.0", "~1.0.1", "~1.0.0"]
    });
    window.press(cx, "enter");
    window.wait_editor(cx, &MANIFEST.replace("\"^1.0.0\",", "\"~2.1.0"));
}

#[gpui_kit::test]
fn restricted_mode_asks_no_registry(cx: &mut TestAppContext) {
    let project = project();
    let data = Dir::empty();
    start(cx, &data.path);
    let registry = cx.update(FakeRegistry::install);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .expect("open project");
    let window = super::wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "package.json");
    cx.run_until_parked();
    assert_eq!(registry.take_asked(), [""; 0]);
}

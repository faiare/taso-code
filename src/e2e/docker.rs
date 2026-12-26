//! Compose のファイルと Dockerfile の中のパスから、そのファイルへ移動する流れ。

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext};

use super::files::open_single;
use super::tools::{focused_editor, secondary_click};
use super::{
    Dir, Win, element_id, keep_restricted, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window,
};
use crate::windows;

const COMPOSE: &str = "\
services:
  web:
    build:
      context: ./app
      dockerfile: dev.Dockerfile
    env_file: gone.env
";

/// フォーカスのあるエディタで、`written` の最初の文字を ⌘ クリックする。
fn click_path(cx: &mut TestAppContext, window: Win, written: &str) {
    let text = window.editor_text(cx).expect("editor");
    // 例は ASCII だけなので、バイトの位置で足りる。
    let at = text.find(written).expect("written");
    secondary_click(cx, window, at..at + 1);
}

fn is_selected(cx: &mut TestAppContext, window: Win, row: &str) -> bool {
    window.frame(cx, |window, _| {
        window
            .try_find(element_id(row))
            .is_some_and(|row| row.selected() == Some(true))
    })
}

#[gpui_kit::test]
fn paths_in_docker_files_are_followed_even_in_restricted_mode(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("compose.yaml", COMPOSE),
        ("app/dev.Dockerfile", "FROM alpine\nCOPY conf/a.txt /x\n"),
        ("app/conf/a.txt", "conf\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);
    open_file(cx, window, &project, "compose.yaml");

    // Dockerfile の中のパスは、Compose のファイルの `context` から探す。
    click_path(cx, window, "dev.Dockerfile");
    window.wait_editor(cx, &project.read("app/dev.Dockerfile"));
    click_path(cx, window, "conf/a.txt");
    window.wait_editor(cx, "conf\n");

    window.click(cx, "go-back");
    window.wait_editor(cx, &project.read("app/dev.Dockerfile"));
    window.click(cx, "go-back");
    window.wait_editor(cx, COMPOSE);

    // 実在しないものは、知らせるだけ。
    click_path(cx, window, "gone.env");
    wait_for(cx, "見つからない知らせ", |cx| {
        window.frame(cx, |window, cx| window.notifications(cx).len() == 1)
    });
    window.wait_editor(cx, COMPOSE);
    window.toggle_tool(cx, "notifications");
    let label = window.frame(cx, |window, _| {
        window
            .find(ElementId::from(("notification", 0u64)))
            .label()
            .map(str::to_owned)
    });
    let label = label.expect("row label");
    assert!(label.contains("gone.env が見つかりません"), "{label}");

    // ディレクトリは、ツリーで選ぶ。
    click_path(cx, window, "./app");
    wait_for(cx, "ツリーでの選択", |cx| {
        is_selected(cx, window, &project.row("app"))
    });
}

#[gpui_kit::test]
fn the_shortcut_follows_a_path_after_the_file_becomes_a_compose_file(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("compose.yaml", "include: [other.yaml]\n"),
        ("other.yaml", "services: {}\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "compose.yaml");
    let has_provider = |cx: &mut TestAppContext| {
        window.frame(cx, |window, cx| {
            let editor = focused_editor(window, cx);
            editor.read(cx).lsp().definition_provider.is_some()
        })
    };
    assert!(has_provider(cx));

    // 種類を選び直すと、言語サーバーの受け口の付け外しの後でも、種類に合ったものになる。
    for (query, connected) in [("プレーン", false), ("yml", true)] {
        window.click(cx, "file-type");
        window.wait(cx, "command");
        window.input(cx, query);
        window.press(cx, "enter");
        window.wait_gone(cx, "command");
        window.wait_editor(cx, "include: [other.yaml]\n");
        assert_eq!(has_provider(cx), connected, "{query}");
    }

    for _ in 0..12 {
        window.press(cx, "right");
    }
    window.press(cx, &secondary("b"));
    window.wait_editor(cx, "services: {}\n");
}

#[gpui_kit::test]
fn a_dockerfile_opened_alone_leads_to_the_files_next_to_it(cx: &mut TestAppContext) {
    let files = Dir::with_files(&[("Dockerfile", "COPY a.txt /x\n"), ("a.txt", "one\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_single(cx, &files, "Dockerfile");
    click_path(cx, window, "a.txt");
    window.wait_editor(cx, "one\n");
}

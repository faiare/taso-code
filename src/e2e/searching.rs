//! ファイルの中身を検索し、見つかった行へ移動する流れ。

use gpui_kit::{MouseButton, TestAppContext};

use super::shortcuts::macos_key;
use super::tools::press_label;
use super::{Dir, Win, keep_restricted, open_trusted, secondary, start, wait_for_project_window};
use crate::windows::{FindInFiles, RevokeTrust};

const RESTRICTED: &str = "制限モードでは Git を使えないので、ファイルの中身を検索できません";

fn find(cx: &mut TestAppContext, window: Win) {
    macos_key(cx, window, "cmd-shift-f", FindInFiles);
}

#[gpui_kit::test]
fn contents_are_found_and_clicking_a_line_moves_there(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        (".gitignore", ".env\n"),
        (".env", "KEY=needle\n"),
        ("Cargo.toml", ""),
        ("src/a.txt", "first\n日本 Needle needle\n"),
        ("target/built.txt", "needle\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, &project.row("target"), "target、除外");

    find(cx, window);
    window.input(cx, "needle");
    window.wait_label(cx, "text-search-status", "2 行（2 ファイル）");
    window.wait_label(cx, "match:0", ".env、1 件");
    window.wait_label(cx, "match:1", "1 行、KEY=needle");
    window.wait_label(cx, "match:2", "src/a.txt、1 件");
    window.wait_label(cx, "match:3", "2 行、日本 Needle needle");

    window.click(cx, "match:3");
    window.wait_editor(cx, "first\n日本 Needle needle\n");
    window.wait_label(cx, "cursor-position", "2 行、4 列");

    // まだ保存していない変更も見つかる。
    window.input(cx, "fresh ");
    find(cx, window);
    window.input(cx, "FRESH");
    window.wait_label(cx, "match:1", "2 行、日本 fresh Needle needle");
    window.click(cx, "search-case");
    window.wait_label(cx, "text-search-message", "見つかりません");
    window.click(cx, "search-regex");
    find(cx, window);
    window.input(cx, "fr(");
    window.wait_label(
        cx,
        "text-search-message",
        "正規表現が正しくありません: ( に対応する ) がありません",
    );
}

#[gpui_kit::test]
fn the_selection_is_searched_and_excluding_a_directory_takes_effect(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "needle\n"), ("old/b.txt", "needle\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.click(cx, &project.row("a.txt"));
    window.wait_editor(cx, "needle\n");
    window.press(
        cx,
        if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        },
    );

    find(cx, window);
    window.wait_label(cx, "text-search-status", "2 行（2 ファイル）");

    press_label(cx, window, "old", MouseButton::Right);
    press_label(cx, window, "除外する", MouseButton::Left);
    window.wait_label(cx, &project.row("old"), "old、除外");
    find(cx, window);
    window.wait_label(cx, "text-search-status", "1 行（1 ファイル）");
    window.wait_label(cx, "match:0", "a.txt、1 件");

    // 信頼を取り消すと結果も消え、ウィンドウのキーは効き続ける。
    window.frame(cx, |window, cx| {
        window.dispatch_action(Box::new(RevokeTrust), cx);
    });
    window.wait_label(cx, "text-search-message", RESTRICTED);
    assert!(!window.has(cx, "match:0"));
    window.press(cx, "alt-f12");
    window.wait_gone(cx, "text-search-message");
}

#[gpui_kit::test]
fn the_filter_narrows_the_search_and_is_told_with_the_result(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("a.rs", "needle\n"),
        ("a.test.ts", "needle\n"),
        ("src/b.ts", "needle\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    find(cx, window);
    window.input(cx, "needle");
    window.wait_label(cx, "text-search-status", "3 行（3 ファイル）");

    window.click(cx, "text-search-filter");
    window.input(cx, "*.ts, !*.test.ts");
    window.wait_label(
        cx,
        "text-search-status",
        "1 行（1 ファイル）、絞り込み: *.ts, !*.test.ts",
    );
    window.wait_label(cx, "match:0", "src/b.ts、1 件");

    // もう一度開いても、絞り込みは残る。
    find(cx, window);
    window.input(cx, "nothing");
    window.wait_label(
        cx,
        "text-search-message",
        "見つかりません（絞り込み: *.ts, !*.test.ts）",
    );

    window.click(cx, "text-search-filter");
    window.press(cx, &secondary("a"));
    window.input(cx, "!");
    window.wait_label(
        cx,
        "text-search-message",
        "絞り込みの書き方が正しくありません: ! の後に、除くものがありません",
    );
}

#[gpui_kit::test]
fn a_directory_is_searched_from_the_tree(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("Cargo.toml", ""),
        ("a*, !b/in.txt", "needle\n"),
        ("aX, !b/out.txt", "needle\n"),
        ("target/built.txt", "needle\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, &project.row("target"), "target、除外");

    press_label(cx, window, "a*, !b", MouseButton::Right);
    press_label(cx, window, "この中を検索", MouseButton::Left);
    window.wait_label(
        cx,
        "text-search-message",
        "プロジェクトのファイルの中から探す文を入れてください",
    );
    // 探す文の欄に、続けて打てる。
    window.input(cx, "needle");
    window.wait_label(
        cx,
        "text-search-status",
        r"1 行（1 ファイル）、絞り込み: a\*\, !b/",
    );
    window.wait_label(cx, "match:0", "a*, !b/in.txt、1 件");

    // 探す文は残り、そのまま探し直す。
    press_label(cx, window, "target、除外", MouseButton::Right);
    press_label(cx, window, "この中を検索", MouseButton::Left);
    window.wait_label(
        cx,
        "text-search-message",
        "見つかりません。「target」は除外しているディレクトリなので、中を探していません\
         （ツリーの右クリックの「除外を解除」で探せます）",
    );
}

#[gpui_kit::test]
fn restricted_mode_tells_why_contents_cannot_be_searched(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "needle\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    cx.update(|cx| crate::windows::open_project(&project.path, cx))
        .unwrap();
    let window = wait_for_project_window(cx, &[]);
    keep_restricted(cx, window);

    find(cx, window);

    window.wait_label(cx, "text-search-message", RESTRICTED);
}

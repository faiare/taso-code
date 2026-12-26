//! ファイルの中身を検索し、見つかった行へ移動する流れと、まとめて置き換える流れ。

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::test::TestQueryExt as _;
use gpui_kit::{EntityInputHandler as _, MouseButton, TestAppContext};

use super::refactoring::wait_notice;
use super::shortcuts::macos_key;
use super::tools::press_label;
use super::{
    Dir, Win, keep_restricted, open_file, open_trusted, secondary, start, wait_for,
    wait_for_project_window,
};
use crate::windows::{FindInFiles, ReplaceInFiles, RevokeTrust};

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
    window.double_click(cx, &project.row("a.txt"));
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

    replace(cx, window);
    window.wait_label(cx, "text-search-message", RESTRICTED);
    assert!(!window.has(cx, "text-search-replacement"));
}

fn replace(cx: &mut TestAppContext, window: Win) {
    macos_key(cx, window, "cmd-shift-r", ReplaceInFiles);
}

/// 検索の欄に `text`、置換の欄に `new` を入れる。
#[track_caller]
fn fill(cx: &mut TestAppContext, window: Win, text: &str, new: &str) {
    replace(cx, window);
    window.input(cx, text);
    window.click(cx, "text-search-replacement");
    window.press(cx, &secondary("a"));
    window.input(cx, new);
}

#[gpui_kit::test]
fn all_matches_are_replaced_after_confirming_and_undone_at_once(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("Cargo.toml", ""),
        ("a.txt", "one needle\r\nneedle needle"),
        ("src/b.txt", "needle\n"),
        ("target/built.txt", "needle\n"),
    ]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    window.wait_label(cx, &project.row("target"), "target、除外");
    open_file(cx, window, &project, "a.txt");
    // まだ保存していない変更にも効く。
    window.input(cx, "my ");

    fill(cx, window, "needle", "pin");
    window.wait_label(cx, "text-search-status", "3 行（2 ファイル）");
    window.wait_label(cx, "match:1", "1 行、my one needle → my one pin");
    window.wait_label(cx, "match:2", "2 行、needle needle → pin pin");

    window.click(cx, "replace-all");
    window.wait_for_label(cx, "すべて置換");
    assert_eq!(project.read("src/b.txt"), "needle\n");
    window.click(cx, "ok");
    window.wait_dialog_closed(cx, "ok");
    window.wait_label(cx, "text-search-message", "見つかりません");
    assert_eq!(project.read("a.txt"), "my one pin\r\npin pin");
    assert_eq!(project.read("src/b.txt"), "pin\n");
    assert_eq!(project.read("target/built.txt"), "needle\n");
    wait_notice(cx, window, "4 か所（2 ファイル）を置き換えました");

    // 開いているファイルにも反映している。
    window.double_click(cx, &project.row("a.txt"));
    window.wait_editor(cx, "my one pin\r\npin pin");

    window.click(cx, &project.row("src"));
    window.press(cx, &secondary("z"));
    wait_for(cx, "置換の取り消し", |_| {
        project.read("a.txt") == "my one needle\r\nneedle needle"
            && project.read("src/b.txt") == "needle\n"
    });
}

#[gpui_kit::test]
fn a_line_or_a_file_is_replaced_and_the_field_can_be_hidden(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "f(1) f(2)\nf(3)\n"), ("b.txt", "f(4)\nf(5)\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    find(cx, window);
    window.wait(cx, "text-search-message");
    assert!(!window.has(cx, "text-search-replacement"));
    window.click(cx, "search-regex");

    fill(cx, window, r"f\((\d)\)", "$2");
    window.wait_label(
        cx,
        "text-search-replacement-error",
        "$2 に当たる ( ) がありません（正規表現の ( ) は 1 個です）",
    );
    window.press(cx, &secondary("a"));
    window.input(cx, "g[$1]");
    window.wait_label(cx, "match:1", "1 行、f(1) f(2) → g[1] g[2]");

    window.click(cx, "replace:1");
    window.wait_label(cx, "text-search-status", "3 行（2 ファイル）");
    assert_eq!(project.read("a.txt"), "g[1] g[2]\nf(3)\n");
    window.wait_label(cx, "match:2", "b.txt、2 件");
    window.click(cx, "replace:2");
    window.wait_label(cx, "text-search-status", "1 行（1 ファイル）");
    assert_eq!(project.read("b.txt"), "g[4]\ng[5]\n");

    find(cx, window);
    assert!(!window.has(cx, "text-search-replacement"));
    assert!(!window.has(cx, "replace:1"));
    window.wait_label(cx, "match:1", "2 行、f(3)");
}

#[gpui_kit::test]
fn a_file_changed_after_the_search_is_told_and_the_others_are_replaced(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "needle\n"), ("b.txt", "needle\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    fill(cx, window, "needle", "");
    window.wait_label(cx, "match:1", "1 行、needle → ");
    project.write("a.txt", "my needle\n");

    window.click(cx, "replace-all");
    window.click(cx, "ok");

    wait_notice(cx, window, "a.txt: 検索した後に中身が変わっています");
    assert_eq!(project.read("a.txt"), "my needle\n");
    assert_eq!(project.read("b.txt"), "\n");
}

#[gpui_kit::test]
fn cut_results_are_not_replaced_all_at_once(cx: &mut TestAppContext) {
    let text = "needle\n".repeat(5_001);
    let project = Dir::with_files(&[("a.txt", &text)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    fill(cx, window, "needle", "pin");
    window.wait_label(cx, "text-search-status", "上限の 5000 行まで（1 ファイル）");

    window.click(cx, "replace-all");
    wait_notice(cx, window, "対象を絞り込んでから置き換えてください");
    assert!(!window.has(cx, "ok"));
    assert_eq!(project.read("a.txt"), text);
}

#[gpui_kit::test]
fn results_are_chosen_and_opened_with_keys_from_the_field(cx: &mut TestAppContext) {
    let many = "needle\n".repeat(60);
    let project = Dir::with_files(&[("a.txt", "needle 1\n-\nneedle 2\n"), ("b.txt", &many)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    let selected = |cx: &mut TestAppContext| {
        window.frame(cx, |window, _| {
            let rows = window.elements();
            let row = rows.iter().find(|row| {
                row.selected() == Some(true) && format!("{:?}", row.path()).contains("match:")
            });
            row.and_then(|row| row.label().map(str::to_owned))
        })
    };
    find(cx, window);
    // 結果が出る前の Enter は、待たずに探すだけで、開かない。
    window.input(cx, "needle");
    window.press(cx, "enter");
    window.wait_label(cx, "text-search-status", "62 行（2 ファイル）");
    assert!(!window.has(cx, &project.tab("a.txt")));
    assert_eq!(selected(cx).as_deref(), Some("1 行、needle 1"));

    window.press(cx, "up");
    assert_eq!(selected(cx).as_deref(), Some("1 行、needle 1"));
    // 見出しは飛ばし、画面の外の行も見えるまで送る。
    for _ in 0..40 {
        window.press(cx, "down");
    }
    assert_eq!(selected(cx).as_deref(), Some("39 行、needle"));
    for _ in 0..39 {
        window.press(cx, "up");
    }
    assert_eq!(selected(cx).as_deref(), Some("3 行、needle 2"));
    // 欄にフォーカスが残っているので、続けて打てる。
    window.input(cx, " 2");
    window.wait_label(cx, "text-search-status", "1 行（1 ファイル）");
    window.press(cx, "enter");
    window.wait_editor(cx, "needle 1\n-\nneedle 2\n");
    window.wait_label(cx, "cursor-position", "3 行、1 列");
}

#[gpui_kit::test]
fn escape_clears_the_field_and_then_closes_the_panel(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "needle\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    open_file(cx, window, &project, "a.txt");
    macos_key(cx, window, "cmd-shift-r", ReplaceInFiles);
    window.input(cx, "needle");
    window.wait_label(cx, "text-search-status", "1 行（1 ファイル）");

    // 絞り込みと置換の欄でも、その欄だけを消す。
    window.click(cx, "text-search-filter");
    window.input(cx, "*.rs");
    window.wait_label(
        cx,
        "text-search-message",
        "見つかりません（絞り込み: *.rs）",
    );
    window.press(cx, "escape");
    window.wait_label(cx, "text-search-status", "1 行（1 ファイル）");
    window.click(cx, "text-search-replacement");
    window.input(cx, "pin");
    window.wait_label(cx, "match:1", "1 行、needle → pin");
    window.press(cx, "escape");
    window.wait_label(cx, "match:1", "1 行、needle → ");

    // 切り替えのボタンを押しても、検索の欄で続けられる。
    window.click(cx, "search-case");
    window.wait_label(cx, "text-search-status", "1 行（1 ファイル）");
    window.press(cx, "escape");
    window.wait_label(
        cx,
        "text-search-message",
        "プロジェクトのファイルの中から探す文を入れてください",
    );
    window.press(cx, "escape");
    assert!(!window.tool_open(cx, "search"));
    window.wait_editor(cx, "needle\n");
    assert_eq!(project.read("a.txt"), "needle\n");
}

#[gpui_kit::test]
fn keys_pressed_while_composing_are_left_to_the_input_method(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[("a.txt", "needle\nneedle 2\n")]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    find(cx, window);
    window.input(cx, "needle");
    window.wait_label(cx, "text-search-status", "2 行（1 ファイル）");

    for key in ["down", "enter", "escape"] {
        window.frame(cx, |window, cx| {
            let Some(AnyInputState::Input(field)) = window.focused_input(cx) else {
                panic!("the field has the focus");
            };
            field.update(cx, |field, cx| {
                field.replace_and_mark_text_in_range(None, "に", None, window, cx);
                assert!(field.is_composing());
            });
        });
        window.press(cx, key);
        assert!(!window.has(cx, &project.tab("a.txt")), "{key}");
        assert!(window.tool_open(cx, "search"), "{key}");
        // Esc は変換を終えるだけで、文は消さない。
        window.frame(cx, |window, cx| {
            let Some(AnyInputState::Input(field)) = window.focused_input(cx) else {
                panic!("the field has the focus");
            };
            assert!(field.read(cx).value().starts_with("needle"), "{key}");
        });
    }
}

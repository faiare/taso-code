//! ステータスバーのパンくずと、そこからファイルツリーへの移動。

use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{MouseButton, TestAppContext, px};

use super::files::open_single;
use super::{Dir, Win, element_id, open_trusted, secondary, start, wait_for};

const CRUMBS: &str = "breadcrumbs";

fn is_selected(cx: &mut TestAppContext, window: Win, row: &str) -> bool {
    window.frame(cx, |window, _| {
        window
            .try_find(element_id(row))
            .is_some_and(|row| row.selected() == Some(true))
    })
}

/// パンくずを右の端から左へ順にクリックして、`row` が選ばれる階層を押す。階層の要素はラベルで
/// 引けず、文字の幅にもよるので、位置を決め打ちしない。右から押すので、`row` より上の階層には
/// 届かない。
#[track_caller]
fn click_crumb_for(cx: &mut TestAppContext, window: Win, row: &str) {
    let bounds = window.frame(cx, |window, _| window.find(element_id(CRUMBS)).bounds());
    let mut at = bounds.center();
    at.x = bounds.right() - px(2.);
    while at.x > bounds.left() {
        window.frame(cx, |window, cx| {
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        });
        cx.run_until_parked();
        if is_selected(cx, window, row) {
            return;
        }
        at.x -= px(4.);
    }
    panic!("「{row}」を選ぶ階層がありません");
}

#[track_caller]
fn wait_row_selected(cx: &mut TestAppContext, window: Win, row: &str) {
    wait_for(cx, &format!("行「{row}」が選ばれるの"), |cx| {
        is_selected(cx, window, row)
    });
}

#[gpui_kit::test]
fn breadcrumbs_follow_the_active_tab_and_show_a_directory_in_the_tree(cx: &mut TestAppContext) {
    let project = Dir::with_files(&[
        ("src/inner/a.txt", "a\n"),
        ("src/b.txt", "b\n"),
        ("top.txt", "top\n"),
    ]);
    let name = project.path.file_name().unwrap().to_str().unwrap();
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_trusted(cx, &project.path);
    assert!(!window.has(cx, CRUMBS));

    let src = project.row("src");
    let inner = project.row("src/inner");
    let file = project.row("src/inner/a.txt");
    window.click(cx, &src);
    window.click(cx, &inner);
    window.double_click(cx, &file);
    let nested = format!("{name} › src › inner › a.txt");
    window.wait_label(cx, CRUMBS, &nested);
    window.double_click(cx, &project.row("top.txt"));
    window.wait_label(cx, CRUMBS, &format!("{name} › top.txt"));

    // 前のタブに戻っても追従する。
    window.double_click(cx, &file);
    window.wait_label(cx, CRUMBS, &nested);

    // 親を閉じて行を隠しても、階層のクリックで開いて選び、フォーカスがツリーに移る。
    window.click(cx, &src);
    window.wait_gone(cx, &inner);
    click_crumb_for(cx, window, &inner);
    assert_eq!(window.editor_text(cx), None);
    // 上のキーは、ツリーの選択を動かす。
    window.press(cx, "up");
    wait_row_selected(cx, window, &src);

    // すべて閉じると消える。1 つ目の ⌘W は、フォーカスのあるツリーのパネルを閉じる。
    for _ in 0..3 {
        window.press(cx, &secondary("w"));
    }
    window.wait_gone(cx, CRUMBS);
}

#[gpui_kit::test]
fn a_copy_of_a_standard_library_is_named_after_the_library_and_cannot_be_edited(
    cx: &mut TestAppContext,
) {
    const PATH: &str = "ty/vendored/typeshed/abc/stdlib/os/path.pyi";
    const STUB: &str = "def join(a: str) -> str: ...\n";
    let files = Dir::with_files(&[(PATH, STUB)]);
    let data = Dir::empty();
    start(cx, &data.path);
    let window = open_single(cx, &files, PATH);

    window.wait_label(cx, CRUMBS, "Python 標準ライブラリ › os › path.pyi");
    window.wait(cx, "readonly-file-banner");
    window.input(cx, "x");
    window.press(cx, &secondary("d"));
    window.press(cx, &secondary("s"));
    assert_eq!(window.editor_text(cx).as_deref(), Some(STUB));
    assert_eq!(files.read(PATH), STUB);
}

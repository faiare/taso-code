//! メニューから、アプリに同梱したオープンソースのライセンス文を開く流れ。

use std::os::unix::fs::symlink;

use gpui_kit::TestAppContext;

use super::files::open_single;
use super::{Dir, Win, open_welcome, secondary, start, wait_for, welcome_window};
use crate::{open_source_licenses, windows};

const BANNER: &str = "readonly-file-banner";

/// 偽のアプリの中の、同梱したファイル。
const LICENSES: &str = "app/Taso Code.app/Contents/Resources/THIRD_PARTY_LICENSES.txt";

#[gpui_kit::test]
fn the_bundled_licenses_are_opened_once_and_stay_read_only(cx: &mut TestAppContext) {
    const TEXT: &str = "MIT License\n";
    let files = Dir::with_files(&[(LICENSES, TEXT), ("notes.txt", "notes\n")]);
    // リンクをたどった先のパスで開くことを、リンクから起動して確かめる。
    symlink(files.join("app"), files.join("link")).unwrap();
    let data = Dir::empty();
    start(cx, &data.path);
    let executable = files.join("link/Taso Code.app/Contents/MacOS/taso-code");
    cx.update(|cx| open_source_licenses::init(Some(&executable), cx));
    cx.update(|cx| {
        assert_eq!(
            open_source_licenses::file(cx),
            Some(files.join(LICENSES).as_path())
        );
    });
    let welcome = open_welcome(cx);

    cx.dispatch_action(welcome.0, windows::ShowOpenSourceLicenses);
    wait_for(cx, "ファイルのウィンドウ", |cx| {
        welcome_window(cx).is_none()
            && cx
                .windows()
                .into_iter()
                .any(|window| Win(window).has(cx, &files.tab(LICENSES)))
    });
    assert_eq!(cx.windows().len(), 1);
    let window = Win(cx.windows()[0]);
    window.wait_editor(cx, TEXT);
    window.wait(cx, BANNER);

    window.input(cx, "x");
    window.press(cx, &secondary("d"));
    window.press(cx, &secondary("s"));
    assert_eq!(window.editor_text(cx).as_deref(), Some(TEXT));
    assert_eq!(files.read(LICENSES), TEXT);

    // ふつうのファイルは、同じウィンドウで今までどおり編集できる。
    assert!(open_single(cx, &files, "notes.txt") == window);
    assert!(!window.has(cx, BANNER));
    window.input(cx, "x");
    wait_for(cx, "自動保存", |_| {
        files.read("notes.txt") == "xnotes\n"
    });

    // もう一度選ぶと、開いているタブが前面に出る。
    cx.dispatch_action(window.0, windows::ShowOpenSourceLicenses);
    window.wait_editor(cx, TEXT);
    assert_eq!(cx.windows(), [window.0]);
    // タブは増えていないので、1 つ閉じればライセンス文はなくなる。
    window.press(cx, &secondary("w"));
    window.wait_gone(cx, &files.tab(LICENSES));
    assert!(window.has(cx, &files.tab("notes.txt")));
}

#[gpui_kit::test]
fn a_development_build_explains_why_there_are_no_licenses(cx: &mut TestAppContext) {
    let data = Dir::empty();
    start(cx, &data.path);
    let welcome = open_welcome(cx);

    cx.dispatch_action(welcome.0, windows::ShowOpenSourceLicenses);

    welcome.wait(cx, "open-error");
    let reason = welcome.label(cx, "open-error").unwrap();
    // 文の途中に、ソースの字下げが混ざらない。
    assert!(
        reason.contains("起動した開発用のビルドにはありません"),
        "{reason:?}"
    );
    assert_eq!(cx.windows(), [welcome.0]);
}

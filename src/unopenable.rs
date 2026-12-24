//! エディタでも画像のタブでも開けないファイルの案内。理由と、ほかの開き方を出す。

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::{
    App, ParentElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::file_ops::display_name;
use crate::file_tree::REVEAL_LABEL;

/// 既定のアプリで開いてよい拡張子。開くだけではプログラムが動かない形式だけを挙げる
/// （マクロを持てる古い Office の形式や、スクリプトの動く HTML・SVG は入れない）。
const PASSIVE_EXTENSIONS: &[&str] = &[
    // 文書
    "pdf", "docx", "xlsx", "pptx", "pages", "numbers", "key", "rtf", "epub", //
    // テキスト（UTF-8 でないもの・大きすぎるもの）
    "txt", "log", "md", "csv", "tsv", "json", "xml", //
    // 画像
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "icns", "tif", "tiff", "heic", "heif",
    "avif", "psd", //
    // 音声と動画
    "mp3", "m4a", "aac", "wav", "flac", "ogg", "opus", "aif", "aiff", "mp4", "m4v", "mov", "avi",
    "mkv", "webm", //
    // フォント
    "ttf", "otf", "ttc", "woff", "woff2", //
    // 書庫
    "zip", "tar", "gz", "tgz", "bz2", "xz", "7z", "rar", //
    // データベース
    "sqlite", "sqlite3", "db", "db3",
];

/// 実行できるファイルの先頭のバイト（スクリプト・ELF・Windows・Mach-O）。
const PROGRAM_MAGICS: &[&[u8]] = &[
    b"#!",
    b"\x7fELF",
    b"MZ",
    b"\xfe\xed\xfa\xce",
    b"\xfe\xed\xfa\xcf",
    b"\xce\xfa\xed\xfe",
    b"\xcf\xfa\xed\xfe",
    b"\xca\xfe\xba\xbe",
];

/// 開けないファイルについて、案内に出すこと。
#[derive(Debug)]
pub struct Unopenable {
    path: PathBuf,
    reason: String,
    /// 既定のアプリで開いてよければ、そのときに開くパス。
    passive: Option<PathBuf>,
}

impl Unopenable {
    /// `path` を調べる。ディスクを読むので、バックグラウンドで呼ぶ。
    pub fn new(path: &Path, reason: String) -> Self {
        Self {
            path: path.to_path_buf(),
            reason,
            passive: passive_target(path),
        }
    }
}

/// `path` を開いてもプログラムが動かないと分かれば、開くべき実体のパスを返す。
///
/// シンボリックリンクは、名前と違う種類のファイルを指せるので、リンク先で判断して、開くのも
/// リンク先にする。
fn passive_target(path: &Path) -> Option<PathBuf> {
    let target = path.canonicalize().ok()?;
    let extension = target.extension()?.to_str()?.to_ascii_lowercase();
    if !PASSIVE_EXTENSIONS.contains(&extension.as_str()) {
        return None;
    }
    let file = fs::File::open(&target).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut head = Vec::new();
    file.take(4).read_to_end(&mut head).ok()?;
    let program = PROGRAM_MAGICS.iter().any(|magic| head.starts_with(magic));
    (!program).then_some(target)
}

/// 開けない理由と、ほかの開き方を出す。`allow_default_app` でなければ、既定のアプリで開く
/// 操作は出さない。
pub fn show(unopenable: Unopenable, allow_default_app: bool, window: &mut Window, cx: &mut App) {
    let Unopenable {
        path,
        reason,
        passive,
    } = unopenable;
    let title = format!("{} を開けません", display_name(&path));
    let passive = passive.filter(|_| allow_default_app);
    window.open_dialog(cx, move |dialog, _, cx| {
        let path = path.clone();
        dialog
            .title(title.clone())
            .w(px(480.))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(reason.clone()),
            )
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().child(Button::new("cancel").label("閉じる")))
                    .when_some(passive.clone(), |footer, target| {
                        footer.child(
                            Button::new("open-with-default-app")
                                .label("既定のアプリで開く")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    cx.open_with_system(&target);
                                }),
                        )
                    })
                    .child(
                        DialogAction::new()
                            .child(Button::new("reveal").primary().label(REVEAL_LABEL)),
                    ),
            )
            .on_ok(move |_, _, cx| {
                cx.reveal_path(&path);
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::passive_target;

    #[test]
    fn only_formats_that_run_nothing_are_opened_with_the_default_app() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let target = |name: &str, content: &[u8]| {
            let path = root.join(name);
            fs::write(&path, content).unwrap();
            passive_target(&path)
        };
        assert_eq!(target("a.pdf", b"%PDF-1.7"), Some(root.join("a.pdf")));
        assert_eq!(target("A.SQLITE", b"SQLite"), Some(root.join("A.SQLITE")));
        for name in [
            "tool",
            "a.command",
            "a.sh",
            "a.exe",
            "a.dmg",
            "a.pkg",
            "a.jar",
            "a.webloc",
            "a.html",
            "a.docm",
            "a.unknown",
        ] {
            assert_eq!(target(name, b"\0\x01"), None, "{name}");
        }
    }

    #[test]
    fn a_program_named_like_a_document_is_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        for content in [&b"#!/bin/sh\n"[..], b"\x7fELF\x02", b"\xcf\xfa\xed\xfe\x07"] {
            let path = dir.path().join("a.pdf");
            fs::write(&path, content).unwrap();
            assert_eq!(passive_target(&path), None, "{content:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_judged_by_what_it_points_to() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::write(root.join("run.command"), b"\0").unwrap();
        fs::write(root.join("real.pdf"), b"%PDF").unwrap();
        fs::create_dir(root.join("dir.pdf")).unwrap();
        symlink(root.join("run.command"), root.join("a.pdf")).unwrap();
        symlink(root.join("real.pdf"), root.join("b")).unwrap();
        assert_eq!(passive_target(&root.join("a.pdf")), None);
        assert_eq!(passive_target(&root.join("b")), Some(root.join("real.pdf")));
        assert_eq!(passive_target(&root.join("dir.pdf")), None);
        assert_eq!(passive_target(&root.join("none.pdf")), None);
    }
}

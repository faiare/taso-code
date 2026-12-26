//! プレビューの部品のテスト。タブの切り替えや編集と合わせて確かめるので、`EditorTabs` を通す。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{AnyWindowHandle, Entity, RenderImage, TestAppContext};

use super::svg_file;
use crate::editor_tabs::EditorTabs;
use crate::editor_tabs::tests::{
    active_editor, click, files_changed, has, in_atlas, open_file, press, render, setup,
    svg_preview, type_text,
};
use crate::image_view::ImageView;
use crate::test_wait::wait_until;

const TOGGLE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-v"
} else {
    "ctrl-shift-v"
};

const RED: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30\" height=\"20\">\
                   <rect width=\"30\" height=\"20\" fill=\"red\"/></svg>";

/// `text` の SVG を開いたタブ。
struct Opened {
    _dir: tempfile::TempDir,
    path: PathBuf,
    handle: AnyWindowHandle,
    tabs: Entity<EditorTabs>,
}

impl Opened {
    async fn new(cx: &mut TestAppContext, text: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.svg");
        fs::write(&path, text).unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        Self {
            _dir: dir,
            path,
            handle,
            tabs,
        }
    }

    fn view(&self, cx: &TestAppContext) -> Option<Entity<ImageView>> {
        let preview = svg_preview(cx, &self.tabs)?;
        cx.read(|cx| preview.read(cx).image_view().cloned())
    }

    fn image(&self, cx: &TestAppContext) -> Option<Arc<RenderImage>> {
        let view = self.view(cx)?;
        Some(cx.read(|cx| view.read(cx).image().clone()))
    }

    /// `previous` と違う画像が描かれるまで待つ。
    fn wait_image(
        &self,
        cx: &mut TestAppContext,
        previous: Option<&Arc<RenderImage>>,
    ) -> Arc<RenderImage> {
        wait_until(cx, |cx| {
            render(cx, self.handle);
            self.image(cx)
                .is_some_and(|image| previous.is_none_or(|previous| !Arc::ptr_eq(&image, previous)))
        });
        render(cx, self.handle);
        self.image(cx).unwrap()
    }

    fn wait_for(&self, cx: &mut TestAppContext, id: &'static str) {
        wait_until(cx, |cx| {
            render(cx, self.handle);
            has(cx, self.handle, id)
        });
    }

    /// 本文を `text` に書き換える（ディスクで変わったのと同じ経路）。
    fn rewrite(&self, cx: &mut TestAppContext, text: &str) {
        fs::write(&self.path, text).unwrap();
        files_changed(cx, self.handle, &self.tabs, &self.path);
        let editor = active_editor(cx, &self.tabs);
        wait_until(cx, |cx| cx.read(|cx| editor.read(cx).value() == text));
    }
}

fn first_pixel(image: &RenderImage) -> &[u8] {
    &image.as_bytes(0).unwrap()[..4]
}

#[test]
fn only_svg_files_are_supported() {
    assert!(super::is_supported(Path::new("a.svg")));
    assert!(super::is_supported(Path::new("a.SVG")));
    assert!(!super::is_supported(Path::new("a.svgz")));
    assert!(!super::is_supported(Path::new("svg")));
}

#[gpui_kit::test]
async fn the_buttons_and_the_key_switch_between_the_text_and_the_image(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, RED).await;
    assert!(!has(cx, opened.handle, "svg-preview"));

    click(cx, opened.handle, "show-preview");
    let image = opened.wait_image(cx, None);
    assert_eq!(first_pixel(&image), [0, 0, 255, 255]);
    assert!(has(cx, opened.handle, "image-info"));
    assert!(in_atlas(cx, opened.handle, &image));

    press(cx, opened.handle, TOGGLE_KEY);
    assert!(!has(cx, opened.handle, "svg-preview"));
    assert!(!in_atlas(cx, opened.handle, &image));
    type_text(cx, opened.handle, "x");
    let editor = active_editor(cx, &opened.tabs);
    assert!(cx.read(|cx| editor.read(cx).value().starts_with("x<svg")));
}

#[gpui_kit::test]
async fn unsaved_text_is_drawn(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, "").await;
    type_text(cx, opened.handle, RED);

    press(cx, opened.handle, TOGGLE_KEY);

    opened.wait_image(cx, None);
    assert_eq!(fs::read_to_string(&opened.path).unwrap(), "");
}

#[gpui_kit::test]
async fn changes_are_drawn_and_broken_text_keeps_the_last_image(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, RED).await;
    press(cx, opened.handle, TOGGLE_KEY);
    let red = opened.wait_image(cx, None);

    opened.rewrite(cx, &RED.replace("red", "blue"));
    let blue = opened.wait_image(cx, Some(&red));
    assert_eq!(first_pixel(&blue), [255, 0, 0, 255]);
    assert!(!in_atlas(cx, opened.handle, &red));

    opened.rewrite(cx, "<svg");
    opened.wait_for(cx, "image-problem");
    assert!(Arc::ptr_eq(&opened.image(cx).unwrap(), &blue));

    opened.rewrite(cx, RED);
    opened.wait_image(cx, Some(&blue));
    assert!(!has(cx, opened.handle, "image-problem"));
}

#[gpui_kit::test]
async fn text_that_cannot_be_drawn_shows_only_the_reason(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, "not an svg").await;
    press(cx, opened.handle, TOGGLE_KEY);
    opened.wait_for(cx, "svg-preview-problem");
    assert!(opened.view(cx).is_none());
}

#[gpui_kit::test]
async fn text_over_the_limit_is_not_drawn(cx: &mut TestAppContext) {
    let line = format!("{}\n", " ".repeat(99));
    let padding = line.repeat(svg_file::MAX_BYTES / line.len());
    let opened = Opened::new(cx, &format!("{RED}{padding}")).await;
    press(cx, opened.handle, TOGGLE_KEY);
    assert!(has(cx, opened.handle, "svg-preview-problem"));
}

#[gpui_kit::test]
async fn renaming_to_another_kind_returns_to_the_editor(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, RED).await;
    press(cx, opened.handle, TOGGLE_KEY);
    opened.wait_image(cx, None);

    // マークダウンもプレビューできるが、同じプレビューでは見せられない。
    let to = opened.path.with_extension("md");
    cx.update(|cx| {
        opened
            .tabs
            .update(cx, |tabs, cx| tabs.path_renamed(&opened.path, &to, cx));
    });
    render(cx, opened.handle);

    assert!(!has(cx, opened.handle, "svg-preview"));
    assert!(!has(cx, opened.handle, "markdown-preview"));
    assert!(has(cx, opened.handle, "show-preview"));
}

#[gpui_kit::test]
async fn beside_the_editor_the_image_follows_the_typing(cx: &mut TestAppContext) {
    let opened = Opened::new(cx, "").await;
    click(cx, opened.handle, "show-split");
    opened.wait_for(cx, "svg-preview-problem");

    type_text(cx, opened.handle, RED);

    let image = opened.wait_image(cx, None);
    assert_eq!(first_pixel(&image), [0, 0, 255, 255]);
}

#[gpui_kit::test]
async fn a_board_is_judged_again_when_the_text_changes(cx: &mut TestAppContext) {
    let icon = |color: &str| {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30\" height=\"20\">\
             <rect width=\"15\" height=\"20\" fill=\"{color}\"/></svg>"
        )
    };
    let opened = Opened::new(cx, &icon("white")).await;
    cx.update(|cx| Theme::change(ThemeMode::Dark, None, cx));
    press(cx, opened.handle, TOGGLE_KEY);
    let white = opened.wait_image(cx, None);
    cx.run_until_parked();
    render(cx, opened.handle);
    assert!(!has(cx, opened.handle, "image-checkerboard"));

    opened.rewrite(cx, &icon("black"));
    opened.wait_image(cx, Some(&white));
    opened.wait_for(cx, "image-checkerboard");
}

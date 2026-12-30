//! プレビューの部品のテスト。タブの切り替えや保存と合わせて確かめるので、`EditorTabs` を通す。

use std::cell::Cell;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::component::input::Position;
use gpui_kit::component::text::CaretAffinity;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ClipboardItem, Entity, ListOffset, MouseButton, RenderImage,
    SharedString, TestAppContext, point, px,
};
use image::ImageFormat;

use super::{LIVE_BYTES, MAX_BYTES, MarkdownPreview, PAUSE};
use crate::editor_tabs::tests::{
    active_editor, click, files_changed, has, in_atlas, open_file, press, preview, render,
    set_root, setup, type_text,
};
use crate::editor_tabs::{
    AUTO_SAVE_DELAY, EditorTabs, EditorView, Layout, SavedTab, SavedTabs, ToggleSplitPreview,
};
use crate::image_file::tests::write_image;
use crate::notifications::record_notices;
use crate::test_wait::wait_until;

const TOGGLE_KEY: &str = if cfg!(target_os = "macos") {
    "cmd-shift-v"
} else {
    "ctrl-shift-v"
};

/// `macos` なら前の、ほかは後のキー。
fn key(macos: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        macos
    } else {
        other
    }
}

/// プロジェクトのディレクトリと、そこに開いた `EditorTabs`。
struct Project {
    /// 消えないよう持っておく。
    _temp: tempfile::TempDir,
    root: PathBuf,
    handle: AnyWindowHandle,
    tabs: Entity<EditorTabs>,
}

impl Project {
    async fn new(cx: &mut TestAppContext, files: &[(&str, &str)]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        // macOS の一時ディレクトリはシンボリックリンクの先にある。
        let root = temp.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        let (handle, tabs) = setup(cx).await;
        set_root(cx, &tabs, Some(&root));
        let project = Self {
            _temp: temp,
            root,
            handle,
            tabs,
        };
        for (name, contents) in files {
            project.write(name, contents);
        }
        project
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn write(&self, name: &str, contents: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn open(&self, cx: &mut TestAppContext, name: &str) {
        open_file(cx, self.handle, &self.tabs, &self.path(name));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        press(cx, self.handle, key);
    }

    fn preview(&self, cx: &TestAppContext) -> Entity<MarkdownPreview> {
        preview(cx, &self.tabs).expect("preview is shown")
    }

    /// `name` を開いてプレビューにする。
    fn open_preview(&self, cx: &mut TestAppContext, name: &str) -> Entity<MarkdownPreview> {
        self.open(cx, name);
        self.press(cx, TOGGLE_KEY);
        let view = self.preview(cx);
        self.wait_parsed(cx, &view);
        view
    }

    /// `name` を開いて、エディタとプレビューを並べる。
    fn open_split(&self, cx: &mut TestAppContext, name: &str) -> Entity<MarkdownPreview> {
        self.open(cx, name);
        click(cx, self.handle, "show-split");
        let view = self.preview(cx);
        self.wait_parsed(cx, &view);
        view
    }

    fn saved(&self, cx: &TestAppContext) -> SavedTabs {
        cx.read(|cx| self.tabs.read(cx).saved_tabs(cx))
    }

    /// 前面のタブの見せ方。
    fn layout(&self, cx: &TestAppContext) -> Layout {
        let path = self.active_path(cx).expect("active file");
        let saved = self.saved(cx);
        let tab = saved.tabs.iter().find(|tab| tab.path == path);
        tab.expect("saved tab").view.layout
    }

    /// エディタの一番上の行を `line` にする。
    fn scroll_editor(&self, cx: &mut TestAppContext, line: u16) {
        let editor = active_editor(cx, &self.tabs);
        cx.update(|cx| {
            editor.update(cx, |editor, cx| {
                let height = f64::from(editor.line_height().expect("rendered").as_f32());
                editor.set_scroll_y_f64(-f64::from(line) * height, cx);
            });
        });
        render(cx, self.handle);
        cx.run_until_parked();
        render(cx, self.handle);
    }

    fn wait_parsed(&self, cx: &mut TestAppContext, view: &Entity<MarkdownPreview>) {
        wait_until(cx, |cx| {
            render(cx, self.handle);
            cx.read(|cx| !view.read(cx).text.read(cx).is_parsing())
        });
        render(cx, self.handle);
    }

    fn editor_value(&self, cx: &TestAppContext) -> String {
        let editor = active_editor(cx, &self.tabs);
        cx.read(|cx| editor.read(cx).value().to_string())
    }

    fn cursor(&self, cx: &TestAppContext) -> Position {
        let editor = active_editor(cx, &self.tabs);
        cx.read(|cx| editor.read(cx).cursor_position())
    }

    fn set_cursor(&self, cx: &mut TestAppContext, line: u32) {
        let editor = active_editor(cx, &self.tabs);
        cx.update_window(self.handle, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(line, 0), window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, self.handle);
    }

    fn active_path(&self, cx: &TestAppContext) -> Option<PathBuf> {
        cx.read(|cx| self.tabs.read(cx).active_path().map(Path::to_path_buf))
    }

    fn rename(&self, cx: &mut TestAppContext, from: &str, to: &str) {
        let (from, to) = (self.path(from), self.path(to));
        fs::rename(&from, &to).unwrap();
        cx.update(|cx| {
            self.tabs
                .update(cx, |tabs, cx| tabs.path_renamed(&from, &to, cx));
        });
        cx.run_until_parked();
        render(cx, self.handle);
    }

    /// `view` に描かれた `text` のリンクの上で、ボタンを押して離す。
    ///
    /// リンクは文字の上でクリックを受けるので、本文の位置から画面の位置を求める。
    fn click_link(
        &self,
        cx: &mut TestAppContext,
        view: &Entity<MarkdownPreview>,
        text: &str,
        button: MouseButton,
    ) {
        // 描いた位置は、当たり判定を有効にした描画からだけ読める。
        cx.update(|cx| {
            let state = view.read(cx).text.clone();
            state.update(cx, |state, cx| state.set_hit_testable(true, cx));
        });
        render(cx, self.handle);
        let bounds = cx.read(|cx| {
            let state = view.read(cx).text.read(cx);
            let offset = state
                .rendered_text()
                .source()
                .find(text)
                .expect("link text");
            state
                .bounds_for_source_offset(offset, CaretAffinity::Downstream)
                .expect("painted link")
        });
        let position = point(bounds.left() + px(2.), bounds.center().y);
        cx.update_window(self.handle, |_, window, cx| {
            window.pointer_down(position, button, cx);
            window.pointer_up(position, button, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, self.handle);
    }

    /// `url` の画像が読めるか断られるまで待つ。断られたら `None`。
    fn image(
        &self,
        cx: &mut TestAppContext,
        view: &Entity<MarkdownPreview>,
        url: &str,
    ) -> Option<Arc<RenderImage>> {
        let url = SharedString::from(url.to_owned());
        let mut result = None;
        wait_until(cx, |cx| {
            render(cx, self.handle);
            result = cx.update(|cx| view.update(cx, |view, cx| view.image(&url, cx)));
            result.is_some()
        });
        render(cx, self.handle);
        result.and_then(Result::ok)
    }
}

fn rendered(cx: &TestAppContext, view: &Entity<MarkdownPreview>) -> String {
    cx.read(|cx| {
        view.read(cx)
            .text
            .read(cx)
            .rendered_text()
            .as_str()
            .to_owned()
    })
}

fn scroll_top(cx: &TestAppContext, view: &Entity<MarkdownPreview>) -> ListOffset {
    cx.read(|cx| {
        view.read(cx)
            .text
            .read(cx)
            .list_state()
            .logical_scroll_top()
    })
}

/// `count` 個の段落。
fn paragraphs(count: usize) -> String {
    (0..count).fold(String::new(), |mut text, n| {
        let _ = write!(
            text,
            "paragraph {n} with enough words to fill a line of text.\n\n"
        );
        text
    })
}

// ---- 切り替え ----

#[gpui_kit::test]
async fn only_markdown_tabs_offer_the_preview_and_start_in_the_editor(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "a"), ("b.MARKDOWN", "b"), ("c.txt", "c")]).await;

    for name in ["a.md", "b.MARKDOWN"] {
        project.open(cx, name);
        assert!(has(cx, project.handle, "show-editor"), "{name}");
        assert!(has(cx, project.handle, "show-preview"), "{name}");
        assert!(!has(cx, project.handle, "markdown-preview"), "{name}");
    }

    project.open(cx, "c.txt");
    project.press(cx, TOGGLE_KEY);

    assert!(!has(cx, project.handle, "show-editor"));
    assert!(!has(cx, project.handle, "show-preview"));
    assert!(!has(cx, project.handle, "markdown-preview"));
    type_text(cx, project.handle, "X");
    assert_eq!(project.editor_value(cx), "Xc");
}

#[gpui_kit::test]
async fn the_buttons_and_the_key_switch_to_a_preview_of_the_unsaved_text(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "saved")]).await;
    project.open(cx, "a.md");
    type_text(cx, project.handle, "unsaved ");

    click(cx, project.handle, "show-preview");
    assert!(has(cx, project.handle, "markdown-preview"));
    assert_eq!(rendered(cx, &project.preview(cx)).trim(), "unsaved saved");

    click(cx, project.handle, "show-editor");
    assert!(!has(cx, project.handle, "markdown-preview"));

    project.press(cx, TOGGLE_KEY);
    assert!(has(cx, project.handle, "markdown-preview"));
    project.press(cx, TOGGLE_KEY);
    assert!(!has(cx, project.handle, "markdown-preview"));
}

#[gpui_kit::test]
async fn returning_to_the_editor_keeps_the_cursor_scroll_and_focus(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", &"line\n\n".repeat(200))]).await;
    project.open(cx, "a.md");
    project.set_cursor(cx, 300);
    let view =
        |cx: &TestAppContext| cx.read(|cx| project.tabs.read(cx).saved_tabs(cx).tabs[0].view);
    let before = view(cx);

    project.press(cx, TOGGLE_KEY);
    project.press(cx, TOGGLE_KEY);

    assert_eq!(view(cx), before);
    type_text(cx, project.handle, "X");
    assert_eq!(project.editor_value(cx).lines().nth(300), Some("Xline"));
}

#[gpui_kit::test]
async fn editing_keys_do_not_change_the_hidden_text_and_save_still_works(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "one\ntwo\n")]).await;
    project.open(cx, "a.md");
    type_text(cx, project.handle, "X");
    project.press(cx, TOGGLE_KEY);
    cx.write_to_clipboard(ClipboardItem::new_string("pasted".to_owned()));

    type_text(cx, project.handle, "typed");
    for stroke in [
        "backspace",
        "delete",
        "enter",
        "shift-enter",
        "tab",
        key("cmd-v", "ctrl-v"),
        key("cmd-x", "ctrl-x"),
        key("cmd-z", "ctrl-z"),
        key("cmd-d", "ctrl-d"),
        key("cmd-backspace", "ctrl-shift-k"),
        key("cmd-/", "ctrl-/"),
        "alt-shift-down",
    ] {
        project.press(cx, stroke);
    }

    assert_eq!(project.editor_value(cx), "Xone\ntwo\n");
    assert!(cx.read(|cx| project.tabs.read(cx).active_editor().is_none()));
    assert!(has(cx, project.handle, "markdown-preview"));

    project.press(cx, key("cmd-s", "ctrl-s"));
    wait_until(cx, |_| {
        fs::read_to_string(project.path("a.md")).unwrap() == "Xone\ntwo\n"
    });
}

// ---- 並べて表示 ----

#[gpui_kit::test]
async fn the_split_shows_both_and_typing_goes_to_the_editor(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "text")]).await;
    let view = project.open_split(cx, "a.md");
    assert!(has(cx, project.handle, "markdown-preview"));
    assert!(cx.read(|cx| project.tabs.read(cx).active_editor().is_some()));
    // エディタが見えているので、ステータスバーに種類が出る。
    let file_type = cx.read(|cx| project.tabs.read(cx).active_file_type());
    assert_eq!(file_type, Some(("markdown", "markdown")));

    type_text(cx, project.handle, "typed ");

    assert_eq!(project.editor_value(cx), "typed text");
    assert_eq!(rendered(cx, &view).trim(), "typed text");
    cx.update_window(project.handle, |_, window, _| {
        let preview = window.find("markdown-preview").bounds();
        assert_eq!(preview.left(), px(450.));
        assert_eq!(preview.right(), px(900.));
    })
    .unwrap();
}

#[gpui_kit::test]
async fn each_button_and_key_selects_its_layout(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "text")]).await;
    project.open(cx, "a.md");
    assert_eq!(project.layout(cx), Layout::Editor);

    click(cx, project.handle, "show-split");
    assert_eq!(project.layout(cx), Layout::Split { editor: 0.5 });
    // 並べているときのキーは、プレビューだけにする。
    project.press(cx, TOGGLE_KEY);
    assert_eq!(project.layout(cx), Layout::Preview);
    type_text(cx, project.handle, "X");
    assert_eq!(project.editor_value(cx), "text");
    project.press(cx, TOGGLE_KEY);
    assert_eq!(project.layout(cx), Layout::Editor);

    let toggle_split = |cx: &mut TestAppContext| {
        cx.update_window(project.handle, |_, window, cx| {
            window.dispatch_action(Box::new(ToggleSplitPreview), cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, project.handle);
    };
    toggle_split(cx);
    assert_eq!(project.layout(cx), Layout::Split { editor: 0.5 });
    toggle_split(cx);
    assert_eq!(project.layout(cx), Layout::Editor);
}

#[gpui_kit::test]
async fn a_large_text_is_parsed_after_typing_pauses(cx: &mut TestAppContext) {
    let text = paragraphs(400);
    assert!(text.len() > LIVE_BYTES);
    let project = Project::new(cx, &[("a.md", &text)]).await;
    let view = project.open_split(cx, "a.md");

    type_text(cx, project.handle, "typed ");
    project.wait_parsed(cx, &view);
    assert!(!rendered(cx, &view).contains("typed"));

    cx.executor().advance_clock(PAUSE);
    wait_until(cx, |cx| {
        render(cx, project.handle);
        rendered(cx, &view).contains("typed")
    });
}

#[gpui_kit::test]
async fn dragging_the_border_changes_the_ratio_within_limits(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "a"), ("b.md", "b")]).await;
    project.open_split(cx, "a.md");
    let drag_to = |cx: &mut TestAppContext, x: f32| {
        cx.update_window(project.handle, |_, window, cx| {
            window.render_frame(cx);
            let start = window.find("resize-split").bounds().center();
            window.pointer_down(start, MouseButton::Left, cx);
            for x in [f32::midpoint(start.x.as_f32(), x), x] {
                window.pointer_move(point(px(x), start.y), Some(MouseButton::Left), cx);
            }
            window.pointer_up(point(px(x), start.y), MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
        render(cx, project.handle);
    };

    drag_to(cx, 0.);
    let Layout::Split { editor } = project.layout(cx) else {
        panic!("not split");
    };
    assert!((editor - 120. / 900.).abs() < 0.001, "{editor}");

    drag_to(cx, 270.);
    assert_eq!(project.layout(cx), Layout::Split { editor: 0.3 });

    // 次に並べるファイルも、同じ割合にする。
    project.open_split(cx, "b.md");
    assert_eq!(project.layout(cx), Layout::Split { editor: 0.3 });
}

#[gpui_kit::test]
async fn the_preview_follows_the_editor_scroll(cx: &mut TestAppContext) {
    // 見出し、100 行のコード、段落の並び。
    let text = format!(
        "# Title\n\n```\n{}```\n\n{}",
        "code\n".repeat(98),
        paragraphs(100)
    );
    let project = Project::new(cx, &[("a.md", &text)]).await;
    let view = project.open_split(cx, "a.md");

    // 1 つの長い要素の途中。
    project.scroll_editor(cx, 52);
    wait_until(cx, |cx| {
        render(cx, project.handle);
        scroll_top(cx, &view).item_ix == 1
    });
    assert!(scroll_top(cx, &view).offset_in_item > px(100.));

    // コードは 102 行目までで、その後は 2 行に 1 つの段落。
    project.scroll_editor(cx, 103 + 2 * 20);
    assert_eq!(scroll_top(cx, &view).item_ix, 22);

    project.scroll_editor(cx, 0);
    assert_eq!(scroll_top(cx, &view).item_ix, 0);
    assert_eq!(scroll_top(cx, &view).offset_in_item, px(0.));
}

#[gpui_kit::test]
async fn the_layout_of_each_tab_is_restored(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "a"), ("b.md", "b"), ("c.md", "c")]).await;
    project.open_preview(cx, "a.md");
    project.open_split(cx, "b.md");
    project.open(cx, "c.md");
    let saved = project.saved(cx);

    let (handle, tabs) = setup(cx).await;
    set_root(cx, &tabs, Some(&project.root));
    cx.update_window(handle, |_, window, cx| {
        tabs.update(cx, |tabs, cx| {
            tabs.restore(saved.clone(), &HashSet::new(), None, window, cx);
        });
    })
    .unwrap();
    // まだ読んでいないタブの見せ方も、失わない。
    assert_eq!(cx.read(|cx| tabs.read(cx).saved_tabs(cx)), saved);

    for (name, previews) in [("a.md", true), ("b.md", true), ("c.md", false)] {
        open_file(cx, handle, &tabs, &project.path(name));
        wait_until(cx, |cx| {
            render(cx, handle);
            cx.read(|cx| tabs.read(cx).active_focus(cx).is_some())
        });
        assert_eq!(has(cx, handle, "markdown-preview"), previews, "{name}");
    }
    let layouts = |saved: &SavedTabs| -> Vec<Layout> {
        saved.tabs.iter().map(|tab| tab.view.layout).collect()
    };
    let restored = cx.read(|cx| tabs.read(cx).saved_tabs(cx));
    assert_eq!(layouts(&restored), layouts(&saved));
}

// ---- 本文の反映 ----

#[gpui_kit::test]
async fn a_reload_from_disk_updates_the_preview_without_scrolling_to_the_top(
    cx: &mut TestAppContext,
) {
    let text = paragraphs(200);
    assert!(text.len() > 4 * 1024);
    let project = Project::new(cx, &[("a.md", &text)]).await;
    let view = project.open_preview(cx, "a.md");
    cx.read(|cx| {
        view.read(cx)
            .text
            .read(cx)
            .list_state()
            .scroll_to(ListOffset {
                item_ix: 80,
                offset_in_item: px(0.),
            });
    });
    render(cx, project.handle);
    assert_eq!(scroll_top(cx, &view).item_ix, 80);

    // 末尾に足すだけなら部品も位置を保つので、先頭も変えて、全体を解析し直させる。
    project.write("a.md", &format!("changed\n\n{text}added outside\n"));
    files_changed(cx, project.handle, &project.tabs, &project.path("a.md"));
    wait_until(cx, |cx| {
        render(cx, project.handle);
        rendered(cx, &view).contains("added outside")
    });
    project.wait_parsed(cx, &view);

    assert_eq!(scroll_top(cx, &view).item_ix, 80);
}

#[gpui_kit::test]
async fn a_preview_in_a_background_tab_is_parsed_only_when_shown(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "before"), ("b.txt", "b")]).await;
    let view = project.open_preview(cx, "a.md");
    project.open(cx, "b.txt");

    project.write("a.md", "after");
    files_changed(cx, project.handle, &project.tabs, &project.path("a.md"));
    wait_until(cx, |cx| {
        cx.read(|cx| view.read(cx).editor.read(cx).value() == "after")
    });
    render(cx, project.handle);
    assert_eq!(rendered(cx, &view).trim(), "before");

    project.open(cx, "a.md");

    assert!(has(cx, project.handle, "markdown-preview"));
    assert_eq!(rendered(cx, &view).trim(), "after");
}

#[gpui_kit::test]
async fn a_text_over_the_limit_shows_a_problem_instead_of_being_parsed(cx: &mut TestAppContext) {
    let line = format!("{}\n\n", "a".repeat(1022));
    let project = Project::new(cx, &[("a.md", &line.repeat(MAX_BYTES / line.len() + 1))]).await;

    let view = project.open_preview(cx, "a.md");

    assert!(has(cx, project.handle, "markdown-preview-problem"));
    assert_eq!(rendered(cx, &view), "");
}

#[gpui_kit::test]
async fn the_rendered_text_contains_each_kind_of_block(cx: &mut TestAppContext) {
    let text = "# Heading\n\n- bullet\n\n1. ordered\n\n- [x] done\n- [ ] todo\n\n\
                | head | b |\n| --- | --- |\n| cell | d |\n\n\
                ```rust\nfn code() {}\n```\n\n> quoted\n";
    let project = Project::new(cx, &[("a.md", text)]).await;

    let view = project.open_preview(cx, "a.md");

    let rendered = rendered(cx, &view);
    for word in [
        "Heading",
        "bullet",
        "ordered",
        "done",
        "todo",
        "head",
        "cell",
        "fn code() {}",
        "quoted",
    ] {
        assert!(rendered.contains(word), "{word}: {rendered:?}");
    }
}

// ---- リンク ----

#[gpui_kit::test]
async fn web_links_open_in_the_browser_and_project_files_in_tabs(cx: &mut TestAppContext) {
    let project = Project::new(
        cx,
        &[
            (
                "docs/a.md",
                "[site](https://example.com/page)\n\n[sibling](../other%20file.txt)\n",
            ),
            ("other file.txt", "other"),
        ],
    )
    .await;
    let view = project.open_preview(cx, "docs/a.md");

    project.click_link(cx, &view, "site", MouseButton::Right);
    assert_eq!(cx.opened_url(), None);
    project.click_link(cx, &view, "site", MouseButton::Left);
    assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/page"));

    project.click_link(cx, &view, "sibling", MouseButton::Left);
    wait_until(cx, |cx| {
        project.active_path(cx) == Some(project.path("other file.txt"))
    });
}

#[gpui_kit::test]
async fn without_a_project_only_files_beside_the_document_are_used(cx: &mut TestAppContext) {
    let project = Project::new(
        cx,
        &[
            (
                "docs/a.md",
                "[outside](../c.txt)\n\n[beside](sub/b.txt)\n\n![in](in.png) ![out](../out.png)\n",
            ),
            ("docs/sub/b.txt", "b"),
            ("c.txt", "c"),
        ],
    )
    .await;
    write_image(&project.path("docs/in.png"), 4, 4, ImageFormat::Png);
    write_image(&project.path("out.png"), 4, 4, ImageFormat::Png);
    set_root(cx, &project.tabs, None);
    let notices = record_notices(&project.tabs, cx);
    let view = project.open_preview(cx, "docs/a.md");
    assert!(project.image(cx, &view, "in.png").is_some());
    assert!(project.image(cx, &view, "../out.png").is_none());

    project.click_link(cx, &view, "outside", MouseButton::Left);
    wait_until(cx, |_| notices.borrow().len() == 1);
    project.click_link(cx, &view, "beside", MouseButton::Left);
    wait_until(cx, |cx| {
        project.active_path(cx) == Some(project.path("docs/sub/b.txt"))
    });
}

#[gpui_kit::test]
async fn links_that_must_not_be_opened_only_raise_a_notice(cx: &mut TestAppContext) {
    let project = Project::new(
        cx,
        &[(
            "a.md",
            "[script](javascript:alert(1))\n\n[local](file:///etc/hosts)\n\n\
             [outside](../outside.txt)\n\n[missing](missing.md)\n\n[nowhere](#nowhere)\n",
        )],
    )
    .await;
    fs::write(project.root.parent().unwrap().join("outside.txt"), "x").unwrap();
    let notices = record_notices(&project.tabs, cx);
    let view = project.open_preview(cx, "a.md");

    let links = ["script", "local", "outside", "missing", "nowhere"];
    for (count, link) in links.into_iter().enumerate() {
        project.click_link(cx, &view, link, MouseButton::Left);
        wait_until(cx, |_| notices.borrow().len() == count + 1);
    }

    assert_eq!(cx.opened_url(), None);
    assert_eq!(project.active_path(cx), Some(project.path("a.md")));
    assert_eq!(
        cx.read(|cx| project.tabs.read(cx).saved_tabs(cx).tabs.len()),
        1
    );
}

#[gpui_kit::test]
async fn a_heading_link_brings_the_heading_to_the_top(cx: &mut TestAppContext) {
    let text = format!(
        "[jump](#target-heading)\n\n{}## Target Heading\n\n{}",
        paragraphs(100),
        paragraphs(100)
    );
    let project = Project::new(cx, &[("a.md", &text)]).await;
    let view = project.open_preview(cx, "a.md");

    let notices = record_notices(&project.tabs, cx);
    project.click_link(cx, &view, "jump", MouseButton::Left);

    // 0 番目がリンク、1〜100 番目が段落。
    wait_until(cx, |cx| {
        render(cx, project.handle);
        assert_eq!(*notices.borrow(), Vec::<String>::new());
        scroll_top(cx, &view).item_ix == 101
    });
}

/// リンクをクリックして、`name` が前面に出るのを待つ。
fn follow_link(cx: &mut TestAppContext, project: &Project, link: &str, name: &str) {
    let view = project.preview(cx);
    project.click_link(cx, &view, link, MouseButton::Left);
    wait_until(cx, |cx| {
        render(cx, project.handle);
        project.active_path(cx) == Some(project.path(name))
    });
}

#[gpui_kit::test]
async fn a_linked_document_opens_in_the_layout_of_the_link(cx: &mut TestAppContext) {
    let project = Project::new(
        cx,
        &[
            ("a.md", "[next](b.md)\n\n[plain](c.txt)\n"),
            ("b.md", "[back](a.md)\n"),
            ("c.txt", "c"),
        ],
    )
    .await;
    // すでにエディタで開いているタブも、プレビューにする。
    project.open(cx, "b.md");
    project.open_preview(cx, "a.md");

    follow_link(cx, &project, "next", "b.md");
    assert_eq!(project.layout(cx), Layout::Preview);
    let view = project.preview(cx);
    project.wait_parsed(cx, &view);

    // 並べて表示から、プレビューだけのタブへ。
    click(cx, project.handle, "show-split");
    follow_link(cx, &project, "back", "a.md");
    assert_eq!(project.layout(cx), Layout::Split { editor: 0.5 });
    let view = project.preview(cx);
    project.wait_parsed(cx, &view);

    // プレビューできないファイルは、エディタで開く。
    follow_link(cx, &project, "plain", "c.txt");
    assert_eq!(project.layout(cx), Layout::Editor);
    assert_eq!(
        cx.read(|cx| project.tabs.read(cx).saved_tabs(cx).tabs.len()),
        3
    );
}

#[gpui_kit::test]
async fn a_link_to_a_heading_of_another_document_shows_the_heading(cx: &mut TestAppContext) {
    let target = format!("{}## Target\n\n{}", paragraphs(100), paragraphs(100));
    let project = Project::new(
        cx,
        &[
            ("a.md", "[next](b.md#target)\n"),
            ("b.md", &target),
            ("c.md", "[next](b.md#target)\n"),
        ],
    )
    .await;
    let shows_heading = |cx: &mut TestAppContext| {
        let view = project.preview(cx);
        wait_until(cx, |cx| {
            render(cx, project.handle);
            scroll_top(cx, &view).item_ix == 100
        });
        // 並べていても、エディタの位置に戻さない。
        for _ in 0..3 {
            cx.run_until_parked();
            render(cx, project.handle);
        }
        assert_eq!(scroll_top(cx, &view).item_ix, 100);
    };

    project.open_preview(cx, "a.md");
    follow_link(cx, &project, "next", "b.md");
    shows_heading(cx);

    // 開いているタブでも、並べて表示でも同じ。
    project.open_split(cx, "c.md");
    follow_link(cx, &project, "next", "b.md");
    assert_eq!(project.layout(cx), Layout::Split { editor: 0.5 });
    shows_heading(cx);
}

#[gpui_kit::test]
async fn a_restored_tab_opens_in_the_layout_of_the_link(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "[next](b.md)\n"), ("b.md", "b")]).await;
    let saved = SavedTabs {
        tabs: vec![SavedTab {
            path: project.path("b.md"),
            view: EditorView::default(),
        }],
        active: None,
        ..SavedTabs::default()
    };
    project.open_preview(cx, "a.md");
    cx.update_window(project.handle, |_, window, cx| {
        project.tabs.update(cx, |tabs, cx| {
            tabs.restore(saved, &HashSet::new(), None, window, cx);
        });
    })
    .unwrap();
    // 戻したことで替わった前面を、リンクのある文書に戻す。
    project.open(cx, "a.md");

    follow_link(cx, &project, "next", "b.md");
    wait_until(cx, |cx| {
        render(cx, project.handle);
        has(cx, project.handle, "markdown-preview")
    });
    assert_eq!(project.layout(cx), Layout::Preview);
}

// ---- 画像 ----

#[gpui_kit::test]
async fn a_project_image_is_drawn_reloaded_and_released_with_the_preview(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "![picture](p.png)")]).await;
    write_image(&project.path("p.png"), 30, 20, ImageFormat::Png);
    let view = project.open_preview(cx, "a.md");
    let first = project.image(cx, &view, "p.png").expect("shown");
    assert!(in_atlas(cx, project.handle, &first));

    write_image(&project.path("p.png"), 40, 10, ImageFormat::Png);
    files_changed(cx, project.handle, &project.tabs, &project.path("p.png"));
    wait_until(cx, |cx| {
        project
            .image(cx, &view, "p.png")
            .is_some_and(|image| i32::from(image.size(0).width) == 40)
    });
    let second = project.image(cx, &view, "p.png").expect("shown");
    assert!(!in_atlas(cx, project.handle, &first));
    assert!(in_atlas(cx, project.handle, &second));

    drop(view);
    project.press(cx, TOGGLE_KEY);

    assert!(!in_atlas(cx, project.handle, &second));
}

#[gpui_kit::test]
async fn other_images_and_embedded_html_never_reach_the_network(cx: &mut TestAppContext) {
    use gpui_kit::http_client::{AsyncBody, FakeHttpClient, Response};

    let text = "![web](https://example.com/a.png)\n\n\
                ![data](data:image/png;base64,iVBORw0KGgo=)\n\n\
                ![outside](../outside.png)\n\n![text](note.png)\n\n\
                <img src=\"https://example.com/b.png\">\n\n\
                <script src=\"https://example.com/c.js\">fetch('https://example.com/d')</script>\n\n\
                <iframe src=\"https://example.com/e\"></iframe>\n";
    let project = Project::new(cx, &[("a.md", text), ("note.png", "not an image")]).await;
    let outside = project.root.parent().unwrap().join("outside.png");
    write_image(&outside, 4, 4, ImageFormat::Png);
    let requests = Arc::new(AtomicUsize::new(0));
    let client = FakeHttpClient::create({
        let requests = requests.clone();
        move |_| {
            requests.fetch_add(1, Ordering::SeqCst);
            async {
                Ok(Response::builder()
                    .status(404)
                    .body(AsyncBody::default())
                    .unwrap())
            }
        }
    });
    cx.update(|cx| cx.set_http_client(client));

    let view = project.open_preview(cx, "a.md");

    for url in [
        "https://example.com/a.png",
        "data:image/png;base64,iVBORw0KGgo=",
        "../outside.png",
        "note.png",
        "https://example.com/b.png",
    ] {
        assert!(project.image(cx, &view, url).is_none(), "{url}");
    }
    assert_eq!(requests.load(Ordering::SeqCst), 0);
}

// ---- タブの操作 ----

#[gpui_kit::test]
async fn the_preview_survives_tab_switches_and_closes_with_the_tab_key(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "a"), ("b.txt", "b")]).await;
    project.open(cx, "b.txt");
    project.open_preview(cx, "a.md");

    project.press(cx, key("cmd-shift-[", "ctrl-pageup"));
    assert_eq!(project.active_path(cx), Some(project.path("b.txt")));
    project.press(cx, key("cmd-shift-]", "ctrl-pagedown"));
    assert!(has(cx, project.handle, "markdown-preview"));

    project.press(cx, key("cmd-w", "ctrl-w"));

    assert_eq!(project.active_path(cx), Some(project.path("b.txt")));
    assert_eq!(
        cx.read(|cx| project.tabs.read(cx).saved_tabs(cx).tabs.len()),
        1
    );
}

#[gpui_kit::test]
async fn auto_save_runs_while_the_preview_is_shown(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "a")]).await;
    project.open(cx, "a.md");
    type_text(cx, project.handle, "X");
    project.press(cx, TOGGLE_KEY);

    cx.executor().advance_clock(AUTO_SAVE_DELAY);

    wait_until(cx, |_| {
        fs::read_to_string(project.path("a.md")).unwrap() == "Xa"
    });
    assert!(has(cx, project.handle, "markdown-preview"));
}

#[gpui_kit::test]
async fn renaming_keeps_the_preview_only_while_the_file_is_markdown(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("docs/a.md", "![picture](p.png)")]).await;
    write_image(&project.path("docs/p.png"), 4, 4, ImageFormat::Png);
    let view = project.open_preview(cx, "docs/a.md");
    let first = project.image(cx, &view, "p.png").expect("shown");

    // ディレクトリを移すと、画像は新しい場所から読む。
    project.rename(cx, "docs", "moved");
    let second = project.image(cx, &view, "p.png").expect("shown");
    assert!(!Arc::ptr_eq(&first, &second));
    assert!(has(cx, project.handle, "markdown-preview"));

    project.rename(cx, "moved/a.md", "moved/a.txt");

    assert!(!has(cx, project.handle, "markdown-preview"));
    assert!(!has(cx, project.handle, "show-preview"));
    assert_eq!(project.editor_value(cx), "![picture](p.png)");
}

#[gpui_kit::test]
async fn opening_at_a_position_returns_to_the_editor(cx: &mut TestAppContext) {
    let project = Project::new(cx, &[("a.md", "one\ntwo\nthree\n")]).await;
    project.open_preview(cx, "a.md");
    let placed = Rc::new(Cell::new(false));

    let path = project.path("a.md");
    cx.update_window(project.handle, |_, window, cx| {
        let placed = placed.clone();
        project.tabs.update(cx, |tabs, cx| {
            let placement = Box::new(move |_: &_| {
                placed.set(true);
                Position::new(2, 1)
            });
            tabs.open_at(path, Some(placement), window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    render(cx, project.handle);

    assert!(placed.get());
    assert!(!has(cx, project.handle, "markdown-preview"));
    assert_eq!(project.cursor(cx), Position::new(2, 1));
}

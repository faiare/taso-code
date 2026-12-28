//! マークダウンのプレビュー。エディタの本文（保存前のものも含む）を、読む形で見せる。
//!
//! 開いただけで通信もプログラムの実行もしないよう、画像は [`images`]、リンクは [`links`] で
//! 確かめたものだけを扱う。HTML は部品が文字と画像だけを取り出し、スクリプトは捨てる。

mod following;
mod images;
mod links;

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::input::{EditorState, InputEvent};
use gpui_kit::component::text::{MarkdownExtensions, TextView, TextViewState};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    ImageSource, InteractiveElement as _, IntoElement, ListOffset, MouseButton, ParentElement as _,
    Render, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window, canvas, div,
};

use crate::localization::{tr, tr_format};
use crate::notifications::Notice;
use following::Following;
use images::Images;
use links::Target;

/// プレビューできる本文の大きさの上限。解析はバックグラウンドで行うが、部品がすべての段落の
/// 高さを画面のスレッドで測るので、大きいと固まる（1 MB では、解析に 5 秒、1 回の描画に 20 ミリ秒
/// かかる）。
const MAX_BYTES: usize = 256 * 1024;

/// エディタと並べている間も、打つたびに反映する本文の大きさの上限。これより大きければ、反映の後の
/// 測り直しで入力が遅れないよう、編集が止まるのを待つ。
const LIVE_BYTES: usize = 16 * 1024;

/// 編集が止まったとみなすまでの時間。
const PAUSE: Duration = Duration::from_millis(200);

/// `path` をプレビューできるか。
pub fn is_supported(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
    })
}

pub enum MarkdownPreviewEvent {
    /// プロジェクトの中のファイルへのリンクが押された。
    OpenFile {
        path: PathBuf,
        /// 開いた先で上に出す見出し。
        anchor: Option<String>,
    },
}

impl EventEmitter<MarkdownPreviewEvent> for MarkdownPreview {}
impl EventEmitter<Notice> for MarkdownPreview {}

pub struct MarkdownPreview {
    /// 文書のパス。相対パスのリンクと画像の起点。
    path: PathBuf,
    /// プロジェクトか、単体のファイルなら文書のあるディレクトリ。リンクと画像は、この中の
    /// ファイルだけを扱う。
    root: Option<PathBuf>,
    editor: Entity<EditorState>,
    text: Entity<TextViewState>,
    extensions: MarkdownExtensions,
    /// 本文が変わったが、まだ解析していない。描くときに解析するので、見えていない間は何もしない。
    stale: bool,
    too_large: bool,
    /// 解析し直した後に戻すスクロールの位置。部品は、段落の数が変わると先頭に戻してしまう。
    scroll: Option<ListOffset>,
    /// 解析が終わったら上に出す見出し。
    heading: Option<String>,
    images: Images,
    /// エディタと並べている間のスクロールの同期。プレビューだけを出していれば `None`。
    following: Option<Following>,
    /// 編集が止まるのを待っている更新。次の編集で置き換える。
    pause: Option<Task<()>>,
    _changes: Subscription,
}

impl MarkdownPreview {
    pub fn new(
        path: PathBuf,
        root: Option<PathBuf>,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.text_changed(cx);
            }
        });
        cx.on_release(|this, cx| this.images.clear(cx)).detach();
        Self {
            path,
            root,
            editor,
            text: cx.new(|cx| TextViewState::markdown("", cx)),
            extensions: MarkdownExtensions::default().frontmatter(),
            stale: true,
            too_large: false,
            scroll: None,
            heading: None,
            images: Images::default(),
            following: None,
            pause: None,
            _changes: changes,
        }
    }

    /// 文書が `path` に移った。画像は、新しい場所から読み直す。
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.path = path;
        self.images.clear(cx);
        self.text
            .update(cx, TextViewState::invalidate_inline_layout);
        cx.notify();
    }

    /// 画像のうち、外で変えられた（`is_touched`）ものを読み直す。
    pub fn files_changed(&mut self, is_touched: impl Fn(&Path) -> bool, cx: &mut Context<Self>) {
        self.images.reload(is_touched);
        self.load_next_image(cx);
    }

    fn text_changed(&mut self, cx: &mut Context<Self>) {
        if self.following.is_some() && self.editor.read(cx).text().len() > LIVE_BYTES {
            self.pause = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PAUSE).await;
                this.update(cx, |this, cx| {
                    this.pause = None;
                    this.stale = true;
                    cx.notify();
                })
                .ok();
            }));
            return;
        }
        self.pause = None;
        self.stale = true;
        cx.notify();
    }

    /// エディタの本文に合わせる。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let rope = self.editor.read(cx).text();
        self.too_large = rope.len() > MAX_BYTES;
        let text = if self.too_large {
            String::new()
        } else {
            rope.to_string()
        };
        self.images.retain_used(&text, cx);
        self.text.update(cx, |state, cx| {
            // 前の解析が終わる前なら、覚えてある位置のままにする。
            self.scroll
                .get_or_insert_with(|| state.list_state().logical_scroll_top());
            state.set_text(&text, cx);
        });
        self.find_blocks(text, cx);
    }

    fn click_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        match Target::of(url) {
            Target::Web(url) => cx.open_url(&url),
            Target::Anchor(anchor) => self.go_to_heading(anchor, cx),
            Target::Relative { path, anchor } => {
                self.open_relative(url, &path, anchor, window, cx);
            }
            Target::Unsupported => cx.emit(Self::refusal(
                url,
                tr!(
                    "この種類のリンクは開きません",
                    "Links of this kind are not opened",
                    "이 종류의 링크는 열지 않습니다"
                ),
            )),
        }
    }

    fn refusal(url: &str, reason: impl Into<SharedString>) -> Notice {
        Notice::warning(reason).title(tr_format!(
            "{url} を開けません",
            "Couldn't open {url}",
            "{url}을(를) 열 수 없습니다"
        ))
    }

    fn open_relative(
        &self,
        url: &str,
        path: &str,
        anchor: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let url = url.to_owned();
        let path = links::join(&self.path, path);
        cx.spawn_in(window, async move |this, cx| {
            let resolved = cx
                .background_spawn(async move { links::resolve(&root, &path) })
                .await;
            this.update(cx, |this, cx| match (resolved, anchor) {
                // 自分の名前を付けて書いた、見出しへのリンク。
                (Ok(path), Some(anchor)) if path == this.path => this.go_to_heading(anchor, cx),
                (Ok(path), anchor) => cx.emit(MarkdownPreviewEvent::OpenFile { path, anchor }),
                (Err(error), _) => cx.emit(Self::refusal(&url, error.to_string())),
            })
            .ok();
        })
        .detach();
    }

    /// 解析が終わるのを待って、見出し `anchor` を上に出す。
    pub fn show_heading(&mut self, anchor: String, cx: &mut Context<Self>) {
        self.heading = Some(anchor);
        if let Some(following) = &mut self.following {
            following.hold();
        }
        cx.notify();
    }

    /// 見出し `anchor` が上に来るようにスクロールする。
    fn go_to_heading(&self, anchor: String, cx: &mut Context<Self>) {
        let rendered = self.text.read(cx).rendered_text();
        cx.spawn(async move |this, cx| {
            let (anchor, heading) = cx
                .background_spawn({
                    let source = rendered.source().to_owned();
                    async move {
                        let heading = links::heading_range(&source, &anchor);
                        (anchor, heading)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(range) = heading.and_then(|heading| rendered.range_for_source(heading))
                else {
                    cx.emit(Self::refusal(
                        &format!("#{anchor}"),
                        tr!(
                            "見出しが見つかりません",
                            "Heading not found",
                            "제목을 찾을 수 없습니다"
                        ),
                    ));
                    return;
                };
                this.text.update(cx, |text, cx| {
                    // 部品は見えるところまでしか動かさないので、末尾から戻って見出しを上に出す。
                    text.list_state().scroll_to_end();
                    // 待っている間に本文が変わって範囲が外れたら、動かさない。
                    text.reveal_range(range.start..range.start, cx).ok();
                });
            })
            .ok();
        })
        .detach();
    }

    /// 解析し直した文書に、前のスクロールの位置を戻す。部品が段落を並べ直した後、測る前に呼ぶ。
    fn restore_scroll(&mut self, cx: &mut Context<Self>) {
        let text = self.text.read(cx);
        if text.is_parsing() {
            return;
        }
        if let Some(scroll) = self.scroll.take() {
            text.list_state().scroll_to(scroll);
        }
        self.follow_editor(cx);
        if let Some(anchor) = self.heading.take() {
            self.go_to_heading(anchor, cx);
        }
    }
}

impl Focusable for MarkdownPreview {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.text.read(cx).focus_handle().clone()
    }
}

impl Render for MarkdownPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.stale) {
            self.refresh(cx);
        }
        let view = cx.entity().downgrade();
        let content = TextView::new(&self.text)
            .markdown_extensions(self.extensions.clone())
            .scrollable(true)
            .selectable(true)
            .px_6()
            .py_4()
            .image_source({
                let view = view.clone();
                move |url| {
                    let view = view.clone();
                    let url = SharedString::from(url.to_string());
                    ImageSource::from(move |_: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.image(&url, cx))
                            .ok()
                            .flatten()
                    })
                }
            })
            .on_link_click({
                let view = view.clone();
                move |url, event, window, cx| {
                    if opens_link(event) {
                        view.update(cx, |this, cx| this.click_link(url, window, cx))
                            .ok();
                    }
                }
            });
        let scroll = canvas(
            move |_, _, cx| {
                view.update(cx, Self::restore_scroll).ok();
            },
            |_, (), _, _| {},
        );
        v_flex()
            .id("markdown-preview")
            .test_support()
            .relative()
            .size_full()
            // 文書より先に置く（配置を決める順に、部品が測る前に呼ばれる）。
            .child(scroll.absolute().size_0())
            .child(content)
            .children(self.too_large.then(|| {
                let limit = MAX_BYTES / 1024;
                let message = tr_format!(
                    "ファイルが大きいため、プレビューを表示できません（表示できるのは {limit} KB まで）",
                    "The file is too large to preview (the limit is {limit} KB)",
                    "파일이 커서 미리 볼 수 없습니다(최대 {limit} KB)"
                );
                div()
                    .id("markdown-preview-problem")
                    .role(Role::Label)
                    .test_support()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .aria_label(message.clone())
                    .child(message)
            }))
    }
}

/// リンクを開く操作か。部品は右クリックも届ける。
pub fn opens_link(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => {
            matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
        }
        ClickEvent::Keyboard(_) => true,
        ClickEvent::Touch(click) => !click.long_press,
    }
}

#[cfg(test)]
mod tests;

//! 画像のタブと、SVG のプレビューの中身。収まらなければ縮小し、収まれば等倍で中央に出す。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Hsla, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Pixels, Render, RenderImage, Role, SharedString, Size,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task, TestSupportExt as _,
    Window, canvas, checkerboard, div, fill, img,
};

use crate::image_backdrop::{self, Checkerboard, Judgement};
use crate::image_file::{self, ImageError, LoadedImage, Stamp};
use crate::localization::{tr, tr_format};

/// 市松模様の升目の 1 辺。
const SQUARE: f32 = 8.;

pub struct ImageView {
    image: Arc<RenderImage>,
    /// 等倍の大きさ。SVG は、画素数と違う。
    size: Size<Pixels>,
    stamp: Stamp,
    /// 今の中身を表示できない理由。その間は、最後に読んだ画像を出しておく。
    problem: Option<ImageError>,
    /// 読み直しの途中。次の読み直しで置き換える。
    reloading: Option<Task<()>>,
    /// 最後の判定。透過がなければ `None`。判定し直す間は、ちらつかないよう前のものを使う。
    judgement: Option<Judgement>,
    /// 判定した（しかけている）ときの背景の色。画像が替わったら `None`。
    judged_on: Option<Hsla>,
    judging: Option<Task<()>>,
    /// 市松模様を敷くかを手で選んだもの。選ぶまでは、判定に従う。
    chosen: Option<bool>,
}

impl ImageView {
    pub fn new(loaded: LoadedImage, cx: &mut Context<Self>) -> Self {
        // 描いた画像は GPUI のアトラスにも残るので、閉じるときに手放す。
        cx.on_release(|this, cx| cx.drop_image(this.image.clone(), None))
            .detach();
        Self {
            image: loaded.image,
            size: loaded.size,
            stamp: loaded.stamp,
            problem: None,
            reloading: None,
            judgement: None,
            judged_on: None,
            judging: None,
            chosen: None,
        }
    }

    /// ディスクの `path` が変わっていれば読み直す。読めなければ、その理由を出す。
    pub fn reload(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let shown = self.stamp;
        self.reloading = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { image_file::load_if_changed(&path, shown) })
                .await;
            this.update(cx, |this, cx| match loaded {
                Ok(Some(loaded)) => this.show(loaded, cx),
                Ok(None) => {
                    this.problem = None;
                    cx.notify();
                }
                Err(error) => this.fail(error, cx),
            })
            .ok();
        }));
    }

    /// 画像を `loaded` に替える。
    pub fn show(&mut self, loaded: LoadedImage, cx: &mut Context<Self>) {
        cx.drop_image(std::mem::replace(&mut self.image, loaded.image), None);
        self.size = loaded.size;
        self.stamp = loaded.stamp;
        self.problem = None;
        self.judged_on = None;
        cx.notify();
    }

    /// 画像か背景が変わっていれば、見えにくいかを判定し直す。
    fn judge(&mut self, cx: &mut Context<Self>) {
        let background = cx.theme().background;
        if self.judged_on.replace(background) == Some(background) {
            return;
        }
        let image = self.image.clone();
        self.judging = Some(cx.spawn(async move |this, cx| {
            let judgement = cx
                .background_spawn(async move {
                    let width = usize::try_from(i32::from(image.size(0).width)).ok()?;
                    image_backdrop::judge(image.as_bytes(0)?, width, background.into())
                })
                .await;
            this.update(cx, |this, cx| {
                this.judgement = judgement;
                cx.notify();
            })
            .ok();
        }));
    }

    /// 画像の下に敷く市松模様。
    fn board(&self) -> Option<Checkerboard> {
        let judgement = self.judgement?;
        self.chosen
            .unwrap_or(judgement.is_needed)
            .then_some(judgement.board)
    }

    /// 画像の描かれる範囲だけに敷く。
    fn render_board(&self, board: Checkerboard) -> impl IntoElement {
        let pixels = self.image.size(0);
        let [base, squares] = board.colors();
        div()
            .id("image-checkerboard")
            .test_support()
            .absolute()
            .inset_0()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, (), window, _| {
                        let bounds = ObjectFit::Contain.get_bounds(bounds, pixels);
                        // 升目は、画面の画素で数える。
                        let square = SQUARE * window.scale_factor();
                        window.paint_quad(fill(bounds, base));
                        window.paint_quad(fill(bounds, checkerboard(squares, square)));
                    },
                )
                .size_full(),
            )
    }

    /// 透過のある画像だけに出す、市松模様を敷くかのボタン。
    fn render_board_switch(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        self.judgement?;
        let shown = self.board().is_some();
        Some(
            Button::new("toggle-checkerboard")
                .ghost()
                .xsmall()
                .label(tr!("市松模様", "Checkerboard", "바둑판무늬"))
                .selected(shown)
                .toggled(shown)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chosen = Some(!shown);
                    cx.notify();
                })),
        )
    }

    /// 前の画像を残して、今の中身を表示できない理由を出す。
    pub fn fail(&mut self, error: ImageError, cx: &mut Context<Self>) {
        self.problem = Some(error);
        cx.notify();
    }

    #[cfg(test)]
    pub fn image(&self) -> &Arc<RenderImage> {
        &self.image
    }

    /// 画素の大きさとファイルの大きさ。
    fn info(&self) -> SharedString {
        let (width, height) = (length(self.size.width), length(self.size.height));
        let bytes = file_size(self.stamp.bytes);
        tr_format!(
            "{width} × {height} ピクセル、{bytes}",
            "{width} × {height} pixels, {bytes}",
            "{width} × {height}픽셀, {bytes}"
        )
        .into()
    }

    fn problem(&self) -> Option<SharedString> {
        let error = self.problem.as_ref()?;
        let text = tr_format!(
            "{error}（最後に読んだ画像を表示しています）",
            "{error} (showing the last version that was read)",
            "{error}(마지막으로 읽은 이미지를 표시하고 있습니다)"
        );
        Some(text.into())
    }
}

/// 小数点以下は、あるときだけ 2 桁まで出す。
fn length(length: Pixels) -> String {
    let text = format!("{:.2}", length.as_f32());
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// 利用者に見せる大きさ。
pub fn file_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    let (unit, name) = match bytes {
        0..KB => {
            let unit = if bytes == 1 { "byte" } else { "bytes" };
            return tr_format!("{bytes} バイト", "{bytes} {unit}", "{bytes}바이트");
        }
        KB..MB => (KB, "KB"),
        _ => (MB, "MB"),
    };
    let tenths = bytes * 10 / unit;
    format!("{}.{} {name}", tenths / 10, tenths % 10)
}

impl Render for ImageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.judge(cx);
        let info = self.info();
        v_flex()
            .size_full()
            .child(
                // 高さが決まらないと、画像の縦横比から決められて枠をはみ出すので、枠に重ねて置く。
                div().relative().flex_1().min_h_0().m_4().child(
                    h_flex().absolute().inset_0().justify_center().child(
                        div()
                            .relative()
                            .flex_none()
                            .w(self.size.width)
                            .h(self.size.height)
                            .max_w_full()
                            .max_h_full()
                            .children(self.board().map(|board| self.render_board(board)))
                            .child(
                                img(self.image.clone())
                                    .object_fit(ObjectFit::Contain)
                                    .id("image")
                                    .test_support()
                                    .absolute()
                                    .inset_0()
                                    .size_full(),
                            ),
                    ),
                ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_4()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        div()
                            .id("image-info")
                            .role(Role::Label)
                            .test_support()
                            .flex_none()
                            .aria_label(info.clone())
                            .child(info),
                    )
                    .children(self.render_board_switch(cx))
                    .children(self.problem().map(|problem| {
                        div()
                            .id("image-problem")
                            .role(Role::Label)
                            .test_support()
                            .min_w_0()
                            .text_color(cx.theme().foreground)
                            .aria_label(problem.clone())
                            .child(problem)
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::{AnyWindowHandle, TestAppContext, px};
    use image::{Rgba, RgbaImage};

    use super::{file_size, length};
    use crate::editor_tabs::tests::{click, has, open_file, render, setup};
    use crate::test_wait::wait_until;

    /// 左の半分が透明で、右の半分が `color` の画像を開く。
    async fn open_half(cx: &mut TestAppContext, color: [u8; 4]) -> AnyWindowHandle {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        RgbaImage::from_fn(40, 20, |x, _| Rgba(if x < 20 { [0; 4] } else { color }))
            .save(&path)
            .unwrap();
        let (handle, tabs) = setup(cx).await;
        cx.update(|cx| Theme::change(ThemeMode::Light, None, cx));
        open_file(cx, handle, &tabs, &path);
        wait_until(cx, |cx| {
            render(cx, handle);
            has(cx, handle, "image-info")
        });
        cx.run_until_parked();
        render(cx, handle);
        handle
    }

    fn change_theme(cx: &mut TestAppContext, handle: AnyWindowHandle, mode: ThemeMode) {
        cx.update(|cx| {
            Theme::change(mode, None, cx);
            cx.refresh_windows();
        });
        render(cx, handle);
        cx.run_until_parked();
        render(cx, handle);
    }

    #[gpui_kit::test]
    async fn a_board_is_laid_only_on_the_theme_that_hides_the_image(cx: &mut TestAppContext) {
        let handle = open_half(cx, [0, 0, 0, 255]).await;
        assert!(!has(cx, handle, "image-checkerboard"));

        change_theme(cx, handle, ThemeMode::Dark);
        assert!(has(cx, handle, "image-checkerboard"));

        change_theme(cx, handle, ThemeMode::Light);
        assert!(!has(cx, handle, "image-checkerboard"));
    }

    #[gpui_kit::test]
    async fn the_board_can_be_switched_by_hand(cx: &mut TestAppContext) {
        let handle = open_half(cx, [0, 0, 0, 255]).await;
        click(cx, handle, "toggle-checkerboard");
        assert!(has(cx, handle, "image-checkerboard"));
        click(cx, handle, "toggle-checkerboard");
        assert!(!has(cx, handle, "image-checkerboard"));
        // 選んだ後は、テーマを変えても従う。
        change_theme(cx, handle, ThemeMode::Dark);
        assert!(!has(cx, handle, "image-checkerboard"));
    }

    #[gpui_kit::test]
    async fn an_opaque_image_has_neither_a_board_nor_the_button(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        RgbaImage::from_pixel(20, 20, Rgba([255; 4]))
            .save(&path)
            .unwrap();
        let (handle, tabs) = setup(cx).await;
        open_file(cx, handle, &tabs, &path);
        wait_until(cx, |cx| {
            render(cx, handle);
            has(cx, handle, "image-info")
        });
        cx.run_until_parked();
        render(cx, handle);
        assert!(!has(cx, handle, "image-checkerboard"));
        assert!(!has(cx, handle, "toggle-checkerboard"));
    }

    #[test]
    fn lengths_show_a_fraction_only_when_there_is_one() {
        assert_eq!(length(px(300.)), "300");
        assert_eq!(length(px(16.5)), "16.5");
        assert_eq!(length(px(33.333)), "33.33");
    }

    #[test]
    fn file_sizes_are_shown_in_a_readable_unit() {
        assert_eq!(file_size(0), "0 バイト");
        assert_eq!(file_size(1023), "1023 バイト");
        assert_eq!(file_size(1024), "1.0 KB");
        assert_eq!(file_size(1_600_000), "1.5 MB");
    }
}

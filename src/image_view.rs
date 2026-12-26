//! 画像のタブと、SVG のプレビューの中身。収まらなければ縮小し、収まれば等倍で中央に出す。

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Pixels, Render, RenderImage, Role, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Task, TestSupportExt as _, Window, div, img,
};

use crate::image_file::{self, ImageError, LoadedImage, Stamp};
use crate::localization::tr_format;

pub struct ImageView {
    image: Arc<RenderImage>,
    /// 等倍の大きさ。SVG は、画素数と違う。
    size: Size<Pixels>,
    stamp: Stamp,
    /// 今の中身を表示できない理由。その間は、最後に読んだ画像を出しておく。
    problem: Option<ImageError>,
    /// 読み直しの途中。次の読み直しで置き換える。
    reloading: Option<Task<()>>,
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
        cx.notify();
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
    use gpui_kit::px;

    use super::{file_size, length};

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

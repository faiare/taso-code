//! SVG を画像にする。本文は信用せず、ほかのファイルやネットワークを読ませない。
//!
//! 描く部品（GPUI が使っている `resvg`）は既定で `<image>` の指すローカルのファイルを読むので、
//! GPUI の描画には任せず、参照を断って直接使う。

use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::thread;

use futures::channel::oneshot;
use gpui_kit::{RenderImage, px, size};
use image::{Frame, ImageReader, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, FontResolver, Group, ImageHrefResolver, ImageKind, Node, Tree, fontdb};

use crate::image_file::{ImageError, LoadedImage, Stamp};

/// 描く本文の大きさの上限。
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// 描いた画像の画素数の上限。大きな SVG は、解像度を下げて描く。
const MAX_PIXELS: f64 = 16_000_000.;

/// 描いた画像の 1 辺の上限。
const MAX_SIDE: f64 = 8_192.;

/// 不透明度やフィルタのために、描く途中で同時に持つ画素数の上限。
const MAX_LAYER_PIXELS: f64 = 64_000_000.;

/// 1 枚の途中の画像の、描く画像に対する大きさの上限（`resvg` の決まり）。
const MAX_LAYER_RATIO: f64 = 25.;

/// 埋め込まれた画像の画素数の、合計の上限。
const MAX_EMBEDDED_PIXELS: u64 = 50_000_000;

/// 要素を深く入れ子にした SVG は再帰で読まれるので、深さの上限（1024）まで足りるようにする。
/// 使った分しかメモリを取らない。
const STACK_BYTES: usize = 256 * 1024 * 1024;

/// `text` の SVG を、1 ピクセルを `scale` 画素にして描く。
///
/// 途中で止められないので、専用のスレッドで描く。時間のかかる SVG でも、ほかの処理を待たせない。
/// 部品が panic したら、壊れた画像として扱う。
pub async fn render(
    text: impl ToString + Send + 'static,
    scale: f32,
) -> Result<LoadedImage, ImageError> {
    let (done, result) = oneshot::channel();
    thread::Builder::new()
        .name("svg".to_owned())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            // 待つ側がいなくなっていれば、結果は要らない。
            let _ = done.send(draw(&text.to_string(), scale));
        })
        .map_err(ImageError::Io)?;
    result.await.unwrap_or(Err(ImageError::Broken))
}

fn draw(text: &str, scale: f32) -> Result<LoadedImage, ImageError> {
    let tree =
        Tree::from_str(text, &options()).map_err(|error| ImageError::BadSvg(error.to_string()))?;
    let natural = tree.size();
    let (width, height) = (f64::from(natural.width()), f64::from(natural.height()));
    let scale = affordable_scale(&tree, scale);
    // 上限で抑えてあるので、`u32` に収まる。
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let pixels = |length: f64| (length * scale).round().max(1.) as u32;
    let mut pixmap = Pixmap::new(pixels(width), pixels(height)).ok_or(ImageError::Broken)?;
    #[allow(clippy::cast_precision_loss)] // 1 辺の上限までは正確に表せる。
    let transform = Transform::from_scale(
        pixmap.width() as f32 / natural.width(),
        pixmap.height() as f32 / natural.height(),
    );
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let (columns, rows) = (pixmap.width(), pixmap.height());
    let mut bytes = pixmap.take_demultiplied();
    // GPUI は BGRA で受け取る。
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(columns, rows, bytes).ok_or(ImageError::Broken)?;
    Ok(LoadedImage {
        image: Arc::new(RenderImage::new([Frame::new(buffer)])),
        size: size(px(natural.width()), px(natural.height())),
        stamp: Stamp::of_text(text),
    })
}

/// `scale` を、描く画像と途中の画像が大きくなりすぎないところまで下げたもの。
fn affordable_scale(tree: &Tree, scale: f32) -> f64 {
    let (width, height) = (
        f64::from(tree.size().width()),
        f64::from(tree.size().height()),
    );
    let canvas = width * height;
    f64::from(scale)
        .min(MAX_SIDE / width.max(height))
        .min((MAX_PIXELS / canvas).sqrt())
        .min((MAX_LAYER_PIXELS / layer_pixels(tree.root(), canvas).max(1.)).sqrt())
}

/// `group` を等倍で描く途中に、同時に持つ画素数の見積もり。`canvas` は描く画像の画素数。
fn layer_pixels(group: &Group, canvas: f64) -> f64 {
    let inside = group
        .children()
        .iter()
        .map(|node| match node {
            Node::Group(group) => layer_pixels(group, canvas),
            Node::Text(text) => layer_pixels(text.flattened(), canvas),
            Node::Image(image) => match image.kind() {
                ImageKind::SVG(tree) => canvas + layer_pixels(tree.root(), canvas),
                _ => 0.,
            },
            Node::Path(_) => 0.,
        })
        .fold(0., f64::max);
    if !group.should_isolate() {
        return inside;
    }
    let bounds = group.abs_layer_bounding_box();
    let area = f64::from(bounds.width()) * f64::from(bounds.height());
    // フィルタは、途中の結果も 1 枚ずつ残す。
    let steps: usize = group
        .filters()
        .iter()
        .map(|filter| filter.primitives().len() + 1)
        .sum();
    let masks = usize::from(group.clip_path().is_some()) + 2 * usize::from(group.mask().is_some());
    #[allow(clippy::cast_precision_loss)] // 要素の数の上限までは正確に表せる。
    let copies = (1 + steps + masks) as f64;
    inside + copies * area.min(MAX_LAYER_RATIO * canvas)
}

fn options() -> usvg::Options<'static> {
    let embedded = AtomicU64::new(0);
    let decode = ImageHrefResolver::default_data_resolver();
    let select_font = FontResolver::default_font_selector();
    usvg::Options {
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(move |mime, data, options| {
                // 圧縮した SVG は、展開した大きさが分からない。
                if data.starts_with(&[0x1f, 0x8b]) {
                    return None;
                }
                if let Some(pixels) = raster_pixels(&data)
                    && embedded.fetch_add(pixels, Ordering::Relaxed) + pixels > MAX_EMBEDDED_PIXELS
                {
                    return None;
                }
                decode(mime, data, options)
            }),
            // ファイルのパスや URL。
            resolve_string: Box::new(|_, _| None),
        },
        font_resolver: FontResolver {
            select_font: Box::new(move |font, fonts| {
                if fonts.is_empty() {
                    *fonts = SYSTEM_FONTS.clone();
                }
                select_font(font, fonts).or_else(|| {
                    let sans_serif = fontdb::Query {
                        families: &[fontdb::Family::SansSerif],
                        ..Default::default()
                    };
                    fonts
                        .query(&sans_serif)
                        .or_else(|| fonts.faces().next().map(|face| face.id))
                })
            }),
            select_fallback: FontResolver::default_fallback_selector(),
        },
        ..Default::default()
    }
}

/// OS のフォントの一覧。文字のある SVG を初めて描くときに調べる。
static SYSTEM_FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

/// 埋め込まれた画像の画素数。SVG なら `None`。
fn raster_pixels(data: &[u8]) -> Option<u64> {
    let (width, height) = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()?;
    Some(u64::from(width) * u64::from(height))
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::fs;
    use std::thread;

    use futures::executor::block_on;
    use gpui_kit::{px, size};

    use resvg::usvg::Tree;

    use super::{STACK_BYTES, affordable_scale, options, render};
    use crate::image_file::{ImageError, LoadedImage};

    fn draw(text: &str, scale: f32) -> Result<LoadedImage, ImageError> {
        block_on(render(text.to_owned(), scale))
    }

    fn pixels(loaded: &LoadedImage) -> (i32, i32) {
        let size = loaded.image.size(0);
        (size.width.into(), size.height.into())
    }

    fn svg(size: &str, content: &str) -> String {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" \
             xmlns:xlink=\"http://www.w3.org/1999/xlink\" {size}>{content}</svg>"
        )
    }

    const SMALL: &str = "width=\"4\" height=\"2\"";
    const RED: &str = "<rect width=\"100%\" height=\"100%\" fill=\"red\"/>";

    #[test]
    fn the_image_is_drawn_at_the_scale_and_keeps_its_own_size() {
        let loaded = draw(&svg(SMALL, RED), 2.).unwrap();
        assert_eq!(pixels(&loaded), (8, 4));
        assert_eq!(loaded.size, size(px(4.), px(2.)));
        // BGRA。
        assert_eq!(&loaded.image.as_bytes(0).unwrap()[..4], [0, 0, 255, 255]);
    }

    #[test]
    fn half_transparent_pixels_keep_their_color() {
        let half = "<rect width=\"4\" height=\"2\" fill=\"#f00\" fill-opacity=\"0.5\"/>";
        let loaded = draw(&svg(SMALL, half), 1.).unwrap();
        let pixel = &loaded.image.as_bytes(0).unwrap()[..4];
        assert_eq!(pixel[..3], [0, 0, 255]);
        assert!((126..=129).contains(&pixel[3]), "{pixel:?}");
    }

    #[test]
    fn broken_text_is_refused_with_a_reason() {
        for text in ["", "<svg", "not xml", &svg("width=\"0\" height=\"0\"", RED)] {
            assert!(
                matches!(draw(text, 1.), Err(ImageError::BadSvg(_))),
                "{text}"
            );
        }
    }

    #[test]
    fn a_huge_image_is_drawn_at_a_lower_resolution() {
        let loaded = draw(&svg("width=\"1000000\" height=\"500000\"", RED), 2.).unwrap();
        let (width, height) = pixels(&loaded);
        assert!(width <= 8_192 && height <= 8_192, "{width} × {height}");
        assert!(i64::from(width) * i64::from(height) <= 16_100_000);
        assert_eq!(loaded.size, size(px(1_000_000.), px(500_000.)));
    }

    #[test]
    fn deeply_nested_elements_do_not_overflow_the_stack() {
        for depth in [1_000, 200_000] {
            let nested = format!("{}{RED}{}", "<g>".repeat(depth), "</g>".repeat(depth));
            // 深すぎれば断るが、どちらでもアプリは落ちない。
            let _ = draw(&svg(SMALL, &nested), 1.);
        }
    }

    #[test]
    fn nested_layers_lower_the_resolution_instead_of_using_up_memory() {
        let nested = format!(
            "{}{RED}{}",
            "<g opacity=\"0.9\">".repeat(500),
            "</g>".repeat(500)
        );
        let text = svg("width=\"4000\" height=\"4000\"", &nested);
        // 深い入れ子を読むので、描くときと同じ大きさのスタックを使う。
        let scale = thread::Builder::new()
            .stack_size(STACK_BYTES)
            .spawn(move || {
                let tree = Tree::from_str(&text, &options()).unwrap();
                affordable_scale(&tree, 1.)
            })
            .unwrap()
            .join()
            .unwrap();
        // 描く画像だけなら、等倍で描ける大きさ。
        assert!(scale < 0.1);
    }

    /// `content` だけを描いたとき、何かが描かれたか。
    fn draws(content: &str) -> bool {
        let loaded = draw(&svg(SMALL, content), 1.).unwrap();
        loaded
            .image
            .as_bytes(0)
            .unwrap()
            .chunks(4)
            .any(|pixel| pixel[3] > 0)
    }

    #[test]
    fn files_outside_the_text_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outside.svg");
        fs::write(&path, svg(SMALL, RED)).unwrap();
        let path = path.display();

        for href in [path.to_string(), format!("file://{path}")] {
            for content in [
                format!("<image width=\"4\" height=\"2\" href=\"{href}\"/>"),
                format!("<image width=\"4\" height=\"2\" xlink:href=\"{href}\"/>"),
                format!("<use href=\"{href}#a\"/>"),
                format!(
                    "<filter id=\"f\"><feImage href=\"{href}\"/></filter>\
                     <rect width=\"4\" height=\"2\" filter=\"url(#f)\"/>"
                ),
            ] {
                assert!(!draws(&content), "{content}");
            }
        }
        let entity = format!(
            "<!DOCTYPE svg [<!ENTITY e SYSTEM \"{path}\">]>{}",
            svg(SMALL, "&e;")
        );
        if let Ok(loaded) = draw(&entity, 1.) {
            assert!(
                loaded
                    .image
                    .as_bytes(0)
                    .unwrap()
                    .iter()
                    .all(|byte| *byte == 0)
            );
        }
    }

    #[test]
    fn embedded_images_are_drawn_unless_they_are_huge() {
        // 中に書かれた SVG。
        let inner = svg(SMALL, RED);
        let mut encoded = String::new();
        for byte in inner.bytes() {
            write!(encoded, "%{byte:02x}").unwrap();
        }
        let image = |data: &str| format!("<image width=\"4\" height=\"2\" href=\"{data}\"/>");
        assert!(draws(&image(&format!("data:image/svg+xml,{encoded}"))));

        // 大きさだけを書いた、画素のない BMP（見出しだけで断る）。
        let mut header = b"BM".to_vec();
        for value in [54, 0, 54, 40, 60_000_u32, 60_000, 1 | (24 << 16)] {
            header.extend(value.to_le_bytes());
        }
        header.resize(54, 0);
        assert_eq!(super::raster_pixels(&header), Some(3_600_000_000));
    }
}

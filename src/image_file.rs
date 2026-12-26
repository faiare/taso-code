//! 画像ファイルの読み込み。
//!
//! 種類は拡張子でなく先頭のバイトで決める。展開すると大きくなるので、展開する前に
//! ファイルの大きさと画素数を確かめる。

use std::fs;
use std::io::{self, BufReader, Read as _, Seek as _};
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::{Pixels, RenderImage, Size, px, size};
use image::metadata::Orientation;
use image::{DynamicImage, Frame, ImageDecoder as _, ImageFormat, ImageReader};

use crate::localization::{tr, tr_format};

/// 表示できるファイルの大きさの上限。
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// 表示できる画素数の上限。1 画素に 4 バイトを、メモリと GPU の両方で使う。
const MAX_PIXELS: u64 = 50_000_000;

/// 1 辺の上限。GPUI が 1 枚のテクスチャに載せられる大きさ。
const MAX_SIDE: u32 = 16_384;

/// 展開したときの大きさの上限（1 画素が 4 バイトを超える形式のため）。
const MAX_DECODED_BYTES: u64 = 512 * 1024 * 1024;

/// 種類を見分けるために見る、先頭のバイト数。
const SNIFF_BYTES: u64 = 32;

/// ファイルが変わったかを、中身を読まずに見分けるもの（更新日時と大きさ）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    modified: Option<SystemTime>,
    pub bytes: u64,
}

impl Stamp {
    fn of(metadata: &fs::Metadata) -> Self {
        Self {
            modified: metadata.modified().ok(),
            bytes: metadata.len(),
        }
    }

    /// 本文から描いた画像。ディスクとは比べない。
    pub fn of_text(text: &str) -> Self {
        Self {
            modified: None,
            bytes: text.len() as u64,
        }
    }
}

pub struct LoadedImage {
    pub image: Arc<RenderImage>,
    /// 等倍で見せるときの大きさ。
    pub size: Size<Pixels>,
    pub stamp: Stamp,
}

#[derive(Debug)]
pub enum ImageError {
    Io(io::Error),
    /// 画像でないか、展開できない形式。
    NotImage,
    TooLarge {
        bytes: u64,
    },
    TooManyPixels {
        width: u32,
        height: u32,
    },
    Broken,
    /// SVG として読めない。中身は部品の示す理由。
    BadSvg(String),
    SvgTooLarge {
        limit: usize,
    },
    /// 描くのに時間がかかっている。
    Slow,
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) if error.kind() == io::ErrorKind::NotFound => f.write_str(tr!(
                "ファイルが見つかりません",
                "File not found",
                "파일을 찾을 수 없습니다"
            )),
            Self::Io(error) => write!(f, "{error}"),
            Self::NotImage => f.write_str(tr!(
                "表示できる画像ではありません",
                "This is not an image that can be shown",
                "표시할 수 있는 이미지가 아닙니다"
            )),
            Self::TooLarge { bytes } => {
                let size = bytes.div_ceil(1024 * 1024);
                let limit = MAX_BYTES / 1024 / 1024;
                f.write_str(&tr_format!(
                    "画像のファイルが大きすぎます（{size} MB。表示できるのは {limit} MB まで）",
                    "The image file is too large ({size} MB; the limit is {limit} MB)",
                    "이미지 파일이 너무 큽니다({size} MB, 최대 {limit} MB)"
                ))
            }
            Self::TooManyPixels { width, height } => {
                let ten_thousands = MAX_PIXELS / 10_000;
                let megapixels = MAX_PIXELS / 1_000_000;
                f.write_str(&tr_format!(
                    "画像が大きすぎます（{width} × {height} ピクセル。表示できるのは {ten_thousands} 万画素、\
                     1 辺 {MAX_SIDE} ピクセルまで）",
                    "The image is too large ({width} × {height} pixels; the limit is {megapixels} \
                     megapixels and {MAX_SIDE} pixels per side)",
                    "이미지가 너무 큽니다({width} × {height}픽셀, 최대 {ten_thousands}만 화소, \
                     한 변 {MAX_SIDE}픽셀)"
                ))
            }
            Self::Broken => f.write_str(tr!(
                "画像を読み取れません。壊れている可能性があります",
                "The image couldn't be read. It may be damaged",
                "이미지를 읽을 수 없습니다. 손상되었을 수 있습니다"
            )),
            Self::BadSvg(reason) => f.write_str(&tr_format!(
                "SVG を読み取れません: {reason}",
                "The SVG couldn't be read: {reason}",
                "SVG를 읽을 수 없습니다: {reason}"
            )),
            Self::SvgTooLarge { limit } => {
                let limit = limit / 1024 / 1024;
                f.write_str(&tr_format!(
                    "ファイルが大きいため、プレビューを表示できません（表示できるのは {limit} MB まで）",
                    "The file is too large to preview (the limit is {limit} MB)",
                    "파일이 커서 미리 볼 수 없습니다(최대 {limit} MB)"
                ))
            }
            Self::Slow => f.write_str(tr!(
                "SVG が複雑なため、描画に時間がかかっています",
                "This SVG is complex and is taking a long time to draw",
                "SVG가 복잡하여 그리는 데 시간이 걸리고 있습니다"
            )),
        }
    }
}

/// `path` の画像を読む。アニメーションは最初の 1 枚だけを読む。
pub fn load(path: &Path) -> Result<LoadedImage, ImageError> {
    let mut file = fs::File::open(path).map_err(ImageError::Io)?;
    let stamp = Stamp::of(&file.metadata().map_err(ImageError::Io)?);
    let mut head = Vec::new();
    (&file)
        .take(SNIFF_BYTES)
        .read_to_end(&mut head)
        .map_err(ImageError::Io)?;
    file.rewind().map_err(ImageError::Io)?;
    let format = image::guess_format(&head)
        .ok()
        .filter(ImageFormat::reading_enabled)
        .ok_or(ImageError::NotImage)?;
    // 目印が 2 文字だけの形式（`BM` など）もあるので、見出しまで読めないうちは、拡張子も
    // 画像のものでなければ画像とみなさない。
    let unless_other = |error| {
        if ImageFormat::from_path(path).is_ok() {
            error
        } else {
            ImageError::NotImage
        }
    };
    if stamp.bytes > MAX_BYTES {
        return Err(unless_other(ImageError::TooLarge { bytes: stamp.bytes }));
    }
    let mut decoder = ImageReader::with_format(BufReader::new(file), format)
        .into_decoder()
        .map_err(|_| unless_other(ImageError::Broken))?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(unless_other(ImageError::Broken));
    }
    if width.max(height) > MAX_SIDE
        || u64::from(width) * u64::from(height) > MAX_PIXELS
        || decoder.total_bytes() > MAX_DECODED_BYTES
    {
        return Err(ImageError::TooManyPixels { width, height });
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| ImageError::Broken)?;
    image.apply_orientation(orientation);
    let mut pixels = image.into_rgba8();
    // GPUI は BGRA で受け取る。
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    #[allow(clippy::cast_precision_loss)] // 1 辺の上限までは正確に表せる。
    let size = size(px(pixels.width() as f32), px(pixels.height() as f32));
    Ok(LoadedImage {
        image: Arc::new(RenderImage::new([Frame::new(pixels)])),
        size,
        stamp,
    })
}

/// `path` が `shown` のときから変わっていれば読む。変わっていなければ `None`。
pub fn load_if_changed(path: &Path, shown: Stamp) -> Result<Option<LoadedImage>, ImageError> {
    let metadata = fs::metadata(path).map_err(ImageError::Io)?;
    if Stamp::of(&metadata) == shown {
        return Ok(None);
    }
    load(path).map(Some)
}

#[cfg(test)]
pub mod tests {
    use std::fs;
    use std::path::Path;

    use image::{ImageFormat, Rgb, RgbImage};

    use super::{ImageError, MAX_BYTES, MAX_SIDE, load, load_if_changed};

    /// 赤一色の画像を書く。
    pub fn write_image(path: &Path, width: u32, height: u32, format: ImageFormat) {
        RgbImage::from_pixel(width, height, Rgb([255, 0, 0]))
            .save_with_format(path, format)
            .unwrap();
    }

    fn size(path: &Path) -> (i32, i32) {
        let size = load(path).unwrap().image.size(0);
        (size.width.into(), size.height.into())
    }

    /// 大きさだけを書いた、画素のない BMP。
    fn bmp_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"BM".to_vec();
        for value in [54, 0, 54, 40, width, height, 1 | (24 << 16)] {
            bytes.extend(u32::to_le_bytes(value));
        }
        bytes.resize(54, 0);
        bytes
    }

    #[test]
    fn the_format_is_decided_by_the_content_not_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        for format in [
            ImageFormat::Png,
            ImageFormat::Gif,
            ImageFormat::Bmp,
            ImageFormat::Ico,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Tiff,
        ] {
            let path = dir.path().join("image.dat");
            if format == ImageFormat::Ico || format == ImageFormat::Gif {
                // どちらも、アルファのある画素で書く。
                image::RgbaImage::new(3, 2)
                    .save_with_format(&path, format)
                    .unwrap();
            } else {
                write_image(&path, 3, 2, format);
            }
            assert_eq!(size(&path), (3, 2), "{format:?}");
        }
    }

    #[test]
    fn pixels_are_given_in_bgra() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        write_image(&path, 1, 1, ImageFormat::Png);
        assert_eq!(
            load(&path).unwrap().image.as_bytes(0),
            Some(&[0, 0, 255, 255][..])
        );
    }

    #[test]
    fn content_that_is_not_an_image_is_refused_even_with_an_image_extension() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        fs::write(&path, b"PK\x03\x04\0\0").unwrap();
        assert!(matches!(load(&path), Err(ImageError::NotImage)));
        // 「BM」で始まるだけの、別の種類のファイル。
        let path = dir.path().join("a.dat");
        fs::write(&path, b"BM\0\x01").unwrap();
        assert!(matches!(load(&path), Err(ImageError::NotImage)));
    }

    #[test]
    fn a_truncated_image_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bmp");
        fs::write(&path, bmp_header(10, 10)).unwrap();
        assert!(matches!(load(&path), Err(ImageError::Broken)));
        fs::write(&path, b"BM").unwrap();
        assert!(matches!(load(&path), Err(ImageError::Broken)));
    }

    #[test]
    fn images_over_the_limits_are_refused_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.bmp");
        for (width, height) in [(10_000, 10_000), (MAX_SIDE + 1, 1)] {
            fs::write(&path, bmp_header(width, height)).unwrap();
            assert!(
                matches!(load(&path), Err(ImageError::TooManyPixels { .. })),
                "{width} × {height}"
            );
        }
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        assert!(matches!(load(&path), Err(ImageError::TooLarge { .. })));
    }

    #[test]
    fn an_unchanged_file_is_not_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        write_image(&path, 1, 1, ImageFormat::Png);
        let stamp = load(&path).unwrap().stamp;
        assert!(load_if_changed(&path, stamp).unwrap().is_none());
        write_image(&path, 40, 40, ImageFormat::Png);
        assert!(load_if_changed(&path, stamp).unwrap().is_some());
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            load_if_changed(&path, stamp),
            Err(ImageError::Io(_))
        ));
    }
}

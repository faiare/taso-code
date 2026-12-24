//! 開いたファイルを、何として見せるか。

use std::path::Path;

use crate::document::{self, LoadError};
use crate::image_file::{self, ImageError, LoadedImage};

pub enum Content {
    Text(String),
    Image(LoadedImage),
}

pub enum OpenError {
    /// ファイルがないなどで、読めない。
    Unreadable(std::io::Error),
    /// 読めるが、アプリでは見せられない。中身は理由。
    Unopenable(String),
}

/// `path` を読む。テキストとして読めるもの（SVG を含む）はテキストにし、残りだけを画像として
/// 確かめる。
pub fn load(path: &Path) -> Result<Content, OpenError> {
    let reason = match document::load(path) {
        Ok(text) => return Ok(Content::Text(text)),
        Err(LoadError::Io(error)) => return Err(OpenError::Unreadable(error)),
        Err(error) => match image_file::load(path) {
            Ok(image) => return Ok(Content::Image(image)),
            Err(ImageError::Io(error)) => return Err(OpenError::Unreadable(error)),
            Err(ImageError::NotImage) => error.to_string(),
            Err(error) => error.to_string(),
        },
    };
    Err(OpenError::Unopenable(reason))
}

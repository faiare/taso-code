//! ファイルのパスと `file://` の URI の変換。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use lsp_types::Uri;

/// パスの中で、そのまま書いてよいバイト（RFC 3986 の unreserved と、区切りの `/`）。
fn is_plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/')
}

/// 絶対パスを `file://` の URI にする。
pub fn from_path(path: &Path) -> Option<Uri> {
    if !path.is_absolute() {
        return None;
    }
    let path = path.to_str()?;
    let mut uri = String::from("file://");
    for byte in path.bytes() {
        if is_plain(byte) {
            uri.push(char::from(byte));
        } else {
            write!(uri, "%{byte:02X}").ok();
        }
    }
    Uri::from_str(&uri).ok()
}

/// `file://` の URI をパスにする。ほかのスキームやホスト付きのものは `None`。
pub fn to_path(uri: &Uri) -> Option<PathBuf> {
    let rest = uri.as_str().strip_prefix("file://")?;
    if !rest.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(rest.len());
    let mut input = rest.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let high = char::from(input.next()?).to_digit(16)?;
            let low = char::from(input.next()?).to_digit(16)?;
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::str::FromStr as _;

    use lsp_types::Uri;

    use super::{from_path, to_path};

    #[test]
    fn round_trips_paths_with_spaces_and_non_ascii() {
        let path = Path::new("/Users/me/my project/ソース/a#b.rs");
        let uri = from_path(path).unwrap();
        assert_eq!(
            uri.as_str(),
            "file:///Users/me/my%20project/%E3%82%BD%E3%83%BC%E3%82%B9/a%23b.rs"
        );
        assert_eq!(to_path(&uri).unwrap(), path);
    }

    #[test]
    fn rejects_relative_paths_and_other_schemes() {
        assert!(from_path(Path::new("src/main.rs")).is_none());
        assert!(to_path(&Uri::from_str("https://example.com/a").unwrap()).is_none());
        assert!(to_path(&Uri::from_str("file://host/a").unwrap()).is_none());
    }
}

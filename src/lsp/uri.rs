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

/// `path` の大文字と小文字を、ディスクにある名前に揃える。
///
/// 大文字と小文字を区別しないディスクでは、サーバーが実際と違う表記のパスを返しても開ける。
/// そのまま使うと、ツリーやタブが同じファイルを別のものとして扱う。違いが大文字と小文字だけの
/// ときに限って直すので、シンボリックリンクはたどらない。
pub fn with_disk_case(path: PathBuf) -> PathBuf {
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    match path.canonicalize() {
        Ok(real) if lower(&real) == lower(&path) => real,
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::str::FromStr as _;

    use lsp_types::Uri;

    use super::{from_path, to_path, with_disk_case};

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

    #[test]
    fn a_path_that_differs_only_in_case_takes_the_names_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let real = root.join("resources/js/Pages/qr/index.tsx");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "").unwrap();
        let given = root.join("resources/js/pages/QR/Index.tsx");
        // 大文字と小文字を区別するディスクでは、別のパスで、存在しない。
        let expected = if given.exists() { &real } else { &given };

        assert_eq!(with_disk_case(given.clone()), *expected);
        assert_eq!(with_disk_case(real.clone()), real);
    }

    #[test]
    fn a_missing_path_and_a_path_through_a_symlink_are_kept_as_given() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("packages/ui")).unwrap();
        fs::write(root.join("packages/ui/Button.tsx"), "").unwrap();
        std::os::unix::fs::symlink(root.join("packages/ui"), root.join("linked")).unwrap();

        for given in ["packages/ui/Missing.tsx", "linked/Button.tsx"] {
            let given = root.join(given);
            assert_eq!(with_disk_case(given.clone()), given);
        }
    }
}

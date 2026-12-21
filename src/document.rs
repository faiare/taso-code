//! エディタで開くファイルの読み書きと、ハイライトする言語の判定。
//!
//! 開けるのは UTF-8 のテキストで、`MAX_BYTES` 以下のものだけ。
//! バイナリや別の文字コードを開いて保存すると中身が壊れるので、読む時点で断る。

use std::fs;
use std::io::{self, Read as _};
use std::path::Path;

/// 開けるファイルの大きさの上限。エディタは数万行までを想定している。
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// バイナリかどうかを判定するために見る、先頭のバイト数。
const SNIFF_BYTES: usize = 8 * 1024;

#[derive(Debug)]
pub enum LoadError {
    Io(io::Error),
    TooLarge { bytes: u64 },
    Binary,
    NotUtf8,
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::TooLarge { bytes } => write!(
                f,
                "ファイルが大きすぎます（{} MB。開けるのは {} MB まで）",
                bytes.div_ceil(1024 * 1024),
                MAX_BYTES / 1024 / 1024
            ),
            Self::Binary => write!(f, "バイナリファイルは開けません"),
            Self::NotUtf8 => write!(f, "UTF-8 ではないファイルは開けません"),
        }
    }
}

/// `path` をテキストとして読む。
pub fn load(path: &Path) -> Result<String, LoadError> {
    let file = fs::File::open(path).map_err(LoadError::Io)?;
    let bytes = file.metadata().map_err(LoadError::Io)?.len();
    if bytes > MAX_BYTES {
        return Err(LoadError::TooLarge { bytes });
    }
    // 読んでいる間に伸びても、上限の 1 バイト先までしか読まない。
    let mut content = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut content)
        .map_err(LoadError::Io)?;
    decode(content)
}

fn decode(content: Vec<u8>) -> Result<String, LoadError> {
    let bytes = content.len() as u64;
    if bytes > MAX_BYTES {
        return Err(LoadError::TooLarge { bytes });
    }
    if content[..content.len().min(SNIFF_BYTES)].contains(&0) {
        return Err(LoadError::Binary);
    }
    String::from_utf8(content).map_err(|_| LoadError::NotUtf8)
}

/// `text` を `path` に書く。シンボリックリンクならリンク先に書き、パーミッションはそのまま残る。
pub fn save(path: &Path, text: &str) -> io::Result<()> {
    fs::write(path, text)
}

/// ハイライトに使う言語の名前（gpui-component の tree-sitter の名前）。
/// 組み込んでいない言語は `"text"`。
pub fn language_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("rs") => "rust",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "tsx",
        Some("js" | "mjs" | "cjs" | "jsx") => "javascript",
        Some("html" | "htm") => "html",
        Some("css" | "scss") => "css",
        Some("php" | "phtml") => "php",
        Some("json" | "jsonc") => "json",
        Some("toml") => "toml",
        Some("md" | "markdown") => "markdown",
        Some("yaml" | "yml") => "yaml",
        _ => "text",
    }
}

/// 新しく字下げするときの幅。Rust と PHP は 4、ほかは 2。
pub fn indent_width(language: &str) -> usize {
    match language {
        "rust" | "php" => 4,
        _ => 2,
    }
}

/// 字下げにタブを使っているファイルか。字下げした行の多数決で決める（先頭の 1,000 行まで）。
pub fn uses_hard_tabs(text: &str) -> bool {
    let (mut tabs, mut spaces) = (0usize, 0usize);
    for line in text.lines().take(1_000) {
        match line.as_bytes().first() {
            Some(b'\t') => tabs += 1,
            Some(b' ') => spaces += 1,
            _ => {}
        }
    }
    tabs > spaces
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{LoadError, MAX_BYTES, decode, language_for, load, save, uses_hard_tabs};

    #[test]
    fn loads_utf8_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "こんにちは\r\nworld\n").unwrap();
        assert_eq!(load(&path).unwrap(), "こんにちは\r\nworld\n");
    }

    #[test]
    fn refuses_binary_content() {
        assert!(matches!(
            decode(b"PK\x03\x04\0\0".to_vec()),
            Err(LoadError::Binary)
        ));
    }

    #[test]
    fn refuses_text_that_is_not_utf8() {
        // Shift_JIS の「あ」。
        assert!(matches!(decode(vec![0x82, 0xa0]), Err(LoadError::NotUtf8)));
    }

    #[test]
    fn refuses_files_over_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.txt");
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_BYTES + 1).unwrap();
        assert!(matches!(load(&path), Err(LoadError::TooLarge { .. })));
    }

    #[test]
    fn a_missing_file_is_an_io_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            load(&dir.path().join("none")),
            Err(LoadError::Io(_))
        ));
    }

    #[test]
    fn saving_replaces_the_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "old content").unwrap();
        save(&path, "new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn picks_the_language_from_the_extension() {
        assert_eq!(language_for(Path::new("src/main.rs")), "rust");
        assert_eq!(language_for(Path::new("App.TSX")), "tsx");
        assert_eq!(language_for(Path::new("index.php")), "php");
        assert_eq!(language_for(Path::new("Makefile")), "text");
    }

    #[test]
    fn detects_tab_indentation_by_majority() {
        assert!(uses_hard_tabs("all:\n\tcc a.c\n\tcc b.c\n"));
        assert!(!uses_hard_tabs("fn main() {\n    a();\n}\n"));
        assert!(!uses_hard_tabs(""));
    }
}

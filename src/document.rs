//! エディタで開くファイルの読み書き。
//!
//! 開けるのは UTF-8 のテキストで、`MAX_BYTES` 以下のものだけ。
//! バイナリや別の文字コードを開いて保存すると中身が壊れるので、読む時点で断る。

use std::fs;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{self, Read, Seek as _, Write as _};
use std::path::Path;

use crate::languages;
use crate::localization::{tr, tr_format};

/// 開けるファイルの大きさの上限。エディタのメモリは行数に比例し、短い行ばかりだと中身の
/// 30 倍ほどになる。
pub const MAX_BYTES: u64 = 20 * 1024 * 1024;

/// これを超えるファイルは、ハイライトと言語サーバーを使わずに開く。どちらも編集のたびに全体を
/// 調べ直し、メモリも中身の数十倍を使う。
pub const LIGHT_BYTES: usize = 2 * 1024 * 1024;

/// `.swiftinterface` の、[`LIGHT_BYTES`] に代わる上限。
///
/// 標準ライブラリのもの（約 2.4 MB）は、`Int` などの定義へ移動すると開く。言語サーバーを使わず、
/// 字句に分けるだけなので、解析の時間もメモリも、2 MB の JSON の 5 分の 1 ほどで済む。
const LIGHT_INTERFACE_BYTES: usize = 3 * 1024 * 1024;

/// これを超える行は、エディタが見えている部分だけを組めないと、描くのも編集も重い。
const LONG_LINE_BYTES: usize = 16 * 1024;

/// バイナリかどうかを判定するために見る、先頭のバイト数。
const SNIFF_BYTES: usize = 8 * 1024;

/// `path` を `language` として開くとき、これを超えたらハイライトを使わない大きさ。
pub fn light_bytes(path: &Path, language: &str) -> usize {
    if language == "swift" && languages::is_swift_interface(path) {
        LIGHT_INTERFACE_BYTES
    } else {
        LIGHT_BYTES
    }
}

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
            Self::TooLarge { bytes } => {
                let size = bytes.div_ceil(1024 * 1024);
                let limit = MAX_BYTES / 1024 / 1024;
                f.write_str(&tr_format!(
                    "ファイルが大きすぎます（{size} MB。開けるのは {limit} MB まで）",
                    "The file is too large ({size} MB; the limit is {limit} MB)",
                    "파일이 너무 큽니다({size} MB, 최대 {limit} MB)"
                ))
            }
            Self::Binary => f.write_str(tr!(
                "バイナリファイルは開けません",
                "Binary files can't be opened",
                "바이너리 파일은 열 수 없습니다"
            )),
            Self::NotUtf8 => f.write_str(tr!(
                "UTF-8 ではないファイルは開けません",
                "Only UTF-8 files can be opened",
                "UTF-8이 아닌 파일은 열 수 없습니다"
            )),
        }
    }
}

/// `path` をテキストとして読む。
pub fn load(path: &Path) -> Result<String, LoadError> {
    read(&fs::File::open(path).map_err(LoadError::Io)?)
}

fn read(file: &fs::File) -> Result<String, LoadError> {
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

/// [`save_over`] が書かなかった理由。
#[derive(Debug)]
pub enum SaveOverError {
    /// 中身が変わっていた。今の中身を持つ。
    Changed(String),
    /// ファイルがない、テキストでなくなっているなどで、読み書きできない。
    Failed(LoadError),
}

/// `path` の今の中身が `is_expected` を満たすときだけ、`text` で置き換える。
/// 外での変更を上書きせず、なくなったファイルを作り直さない。
pub fn save_over(
    path: &Path,
    text: &str,
    is_expected: impl FnOnce(&str) -> bool,
) -> Result<(), SaveOverError> {
    let failed = |error| SaveOverError::Failed(LoadError::Io(error));
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(failed)?;
    let current = read(&file).map_err(SaveOverError::Failed)?;
    if !is_expected(&current) {
        return Err(SaveOverError::Changed(current));
    }
    file.rewind().map_err(failed)?;
    file.set_len(0).map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)
}

/// 折り返さないと重い行があるか。
///
/// エディタは、折り返さない長い行を、等幅に並ぶ文字だけなら見えている部分だけ組む。タブや日本語が
/// 1 文字でもあると、見えない部分まで毎回組む。
pub fn needs_wrap(text: &str) -> bool {
    text.split('\n').any(|line| {
        line.len() > LONG_LINE_BYTES && !line.bytes().all(|byte| matches!(byte, b' '..=b'~'))
    })
}

/// 中身が変わったかを見分ける指紋。
pub fn fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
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

    use super::{
        LONG_LINE_BYTES, LoadError, MAX_BYTES, SaveOverError, decode, load, needs_wrap, save,
        save_over, uses_hard_tabs,
    };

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
    fn saving_over_the_expected_content_replaces_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "old content").unwrap();
        // 前より短い中身でも、古い中身の続きを残さない。
        save_over(&path, "new", |current| current == "old content").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }

    #[test]
    fn saving_over_changed_content_writes_nothing_and_returns_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "outside").unwrap();
        let result = save_over(&path, "new", |current| current == "old");
        assert!(
            matches!(&result, Err(SaveOverError::Changed(current)) if current == "outside"),
            "{result:?}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
    }

    #[test]
    fn saving_over_a_missing_file_does_not_create_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("none");
        let result = save_over(&path, "new", |_| true);
        assert!(
            matches!(result, Err(SaveOverError::Failed(LoadError::Io(_)))),
            "{result:?}"
        );
        assert!(!path.exists());
    }

    #[test]
    fn only_long_lines_off_the_character_grid_need_wrapping() {
        let long = "a".repeat(LONG_LINE_BYTES);
        assert!(needs_wrap(&format!("a\n{long}\tb\nc")));
        assert!(needs_wrap(&format!("{long}日本語")));
        // 部品は、行に \r を含めて数える。
        assert!(needs_wrap(&format!("{long}{long}\r\n")));
        // 見えている部分だけ組める。
        assert!(!needs_wrap(&format!("{long}{long}\n")));
        // 長い行と、等幅でない行が別々にある。
        assert!(!needs_wrap(&format!("{long}{long}\n日本語\tb\n")));
        assert!(!needs_wrap(""));
    }

    #[test]
    fn detects_tab_indentation_by_majority() {
        assert!(uses_hard_tabs("all:\n\tcc a.c\n\tcc b.c\n"));
        assert!(!uses_hard_tabs("fn main() {\n    a();\n}\n"));
        assert!(!uses_hard_tabs(""));
    }
}

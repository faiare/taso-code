//! アプリのデータディレクトリに置く、1 行に 1 つのパスを書いたファイルの読み書き。
//!
//! 書き込み（`SerialWriter`）は、プロジェクトごとの状態（`project_states`）も使う。

use std::io;
use std::path::{Path, PathBuf};

use futures::FutureExt as _;
use futures::future::Shared;
use gpui_kit::{App, AppContext as _, Global, Task};

/// アプリ全体で使うデータディレクトリ。`None` なら保存しない。
struct DataDir(Option<PathBuf>);

impl Global for DataDir {}

/// データディレクトリを決める。`file` を使うものより先に呼ぶ。
pub fn init(dir: Option<PathBuf>, cx: &mut App) {
    cx.set_global(DataDir(dir));
}

/// データディレクトリの中の、`name` の置き場所。データディレクトリがなければ `None`。
pub fn file(name: &str, cx: &App) -> Option<PathBuf> {
    let dir = cx.try_global::<DataDir>()?.0.as_ref()?;
    Some(dir.join(name))
}

/// 既定のデータディレクトリ。OS ごとのアプリのデータを置くディレクトリの下。
/// ホームディレクトリが分からないなど、決められなければ `None`。
pub fn default_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "macos") {
        home_dir()?.join("Library/Application Support")
    } else if cfg!(target_os = "windows") {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        match std::env::var_os("XDG_DATA_HOME") {
            Some(dir) if !dir.is_empty() => PathBuf::from(dir),
            _ => home_dir()?.join(".local/share"),
        }
    };
    Some(base.join("taso-code"))
}

/// ホームディレクトリ。分からなければ `None`。
pub fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(target_os = "windows") {
        "USERPROFILE"
    } else {
        "HOME"
    };
    std::env::var_os(var)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// 空行と重複を除いたパスの一覧として読む。
pub fn parse_paths(text: &str) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let path = PathBuf::from(line);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// 保存するファイルの中身。1 行に収まらないパス（UTF-8 でない、改行を含む）は書かない。
pub fn serialize_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .filter_map(|path| path.to_str())
        .filter(|path| !path.contains(['\n', '\r']))
        .flat_map(|path| [path, "\n"])
        .collect()
}

/// `file` からパスの一覧を読む。ファイルがなければ空。`what` はエラーの表示に使う。
pub fn load_paths(file: &Path, what: &str) -> Vec<PathBuf> {
    match std::fs::read_to_string(file) {
        Ok(text) => parse_paths(&text),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("{what}を読み込めません（{}）: {error}", file.display());
            }
            Vec::new()
        }
    }
}

/// `text` を `file` に書く。書きかけのファイルが残らないよう、隣に書いてから置き換える。
pub fn write_atomically(file: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = file.with_extension("tmp");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, file)
}

/// バックグラウンドでの保存を、頼まれた順に 1 つずつ行う。
pub struct SerialWriter {
    /// 保存先。`None` なら保存しない。
    file: Option<PathBuf>,
    what: &'static str,
    /// 実行中の保存。次の保存はこれを待ってから書く。
    saving: Option<Shared<Task<()>>>,
}

impl SerialWriter {
    pub fn new(file: Option<PathBuf>, what: &'static str) -> Self {
        Self {
            file,
            what,
            saving: None,
        }
    }

    /// `text` を書く。前の保存が終わってから書く。
    pub fn write(&mut self, text: String, cx: &App) {
        let Some(file) = self.file.clone() else {
            return;
        };
        let what = self.what;
        let previous = self.saving.take();
        let saving = cx.background_spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            if let Err(error) = write_atomically(&file, &text) {
                eprintln!("{what}を保存できません（{}）: {error}", file.display());
            }
        });
        self.saving = Some(saving.shared());
    }

    /// 頼まれた保存が、まだ終わっていないか。
    pub fn is_saving(&self) -> bool {
        self.pending()
            .is_some_and(|saving| saving.now_or_never().is_none())
    }

    /// 実行中の保存。終了時に待つのに使う。待っている間に頼まれた保存も、これの後に書く。
    pub fn pending(&self) -> Option<Shared<Task<()>>> {
        self.saving.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{load_paths, parse_paths, serialize_paths, write_atomically};

    #[test]
    fn parse_skips_blank_lines_and_duplicates() {
        assert_eq!(
            parse_paths("/a\n\n/b\n/a\n"),
            [PathBuf::from("/a"), PathBuf::from("/b")]
        );
    }

    #[test]
    fn serialize_skips_paths_with_line_breaks() {
        let paths = [
            PathBuf::from("/a"),
            PathBuf::from("/with\nbreak"),
            PathBuf::from("/b c"),
        ];
        assert_eq!(serialize_paths(&paths), "/a\n/b c\n");
    }

    #[test]
    fn write_creates_the_directory_and_load_reads_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("nested/list");
        write_atomically(&file, "/a\n/b\n").unwrap();
        assert_eq!(
            load_paths(&file, "一覧"),
            [PathBuf::from("/a"), PathBuf::from("/b")]
        );
        assert!(!file.with_extension("tmp").exists());
    }

    #[test]
    fn load_of_a_missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            load_paths(&dir.path().join("missing"), "一覧"),
            Vec::<PathBuf>::new()
        );
    }
}

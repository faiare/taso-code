//! macOS のアプリ（`macos/bundle.sh` で組み立てるもの）に同梱したファイル。

use std::path::{Path, PathBuf};

/// 実行ファイルが `executable` のアプリ（`.app` のディレクトリ）。アプリから動いていない
/// （`cargo run` など）なら `None`。
pub fn app(executable: &Path) -> Option<&Path> {
    executable
        .parent()
        .filter(|dir| dir.ends_with("Contents/MacOS"))?
        .parent()?
        .parent()
}

/// 実行ファイルが `executable` のアプリに同梱した `name`。アプリから動いていないか、同梱して
/// いなければ `None`。
pub fn resource(executable: &Path, name: &str) -> Option<PathBuf> {
    Some(app(executable)?.join("Contents/Resources").join(name)).filter(|file| file.is_file())
}

/// `path` が、起動のたびに変わる一時的な場所にあるか。ダウンロードしたまま開いたアプリは、
/// macOS がそこから動かす。
pub fn is_translocated(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == "AppTranslocation")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::resource;

    #[test]
    fn a_resource_is_found_next_to_the_executable_of_the_app() {
        let temp = tempfile::tempdir().unwrap();
        let contents = temp.path().join("Taso Code.app/Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        fs::create_dir_all(contents.join("Resources")).unwrap();
        fs::write(contents.join("Resources/notes.txt"), "notes").unwrap();

        let found = resource(&contents.join("MacOS/taso-code"), "notes.txt");

        assert_eq!(found, Some(contents.join("Resources/notes.txt")));
    }

    #[test]
    fn nothing_is_found_outside_an_app_or_without_the_file() {
        let temp = tempfile::tempdir().unwrap();
        // アプリの外（`cargo run` など）は、隣に同じ形のディレクトリがあっても探さない。
        fs::create_dir_all(temp.path().join("target/Resources")).unwrap();
        fs::write(temp.path().join("target/Resources/notes.txt"), "notes").unwrap();
        let contents = temp.path().join("Taso Code.app/Contents");
        // 同じ名前でも、ディレクトリはファイルでない。
        fs::create_dir_all(contents.join("Resources/folder")).unwrap();

        let outside = temp.path().join("target/debug/taso-code");
        assert_eq!(resource(&outside, "notes.txt"), None);
        let executable = contents.join("MacOS/taso-code");
        assert_eq!(resource(&executable, "notes.txt"), None);
        assert_eq!(resource(&executable, "folder"), None);
    }
}

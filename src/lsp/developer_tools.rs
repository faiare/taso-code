//! macOS の開発ツール（Xcode かコマンドラインツール）に入っている言語サーバーの見つけ方。

use std::path::{Path, PathBuf};

use super::servers::find_executable;

/// `search_path` か、macOS の開発ツールにある `name`。
pub fn find(name: &str, search_path: &[PathBuf]) -> Option<PathBuf> {
    // macOS の `/usr/bin` にあるのは開発ツールへの取り次ぎで、開発ツールがないと、起動したときに
    // インストールを促すダイアログを出す。取り次ぎは使わずに、開発ツールの中を直接探す。
    let dirs: Vec<PathBuf> = search_path
        .iter()
        .filter(|dir| !cfg!(target_os = "macos") || dir.as_path() != Path::new("/usr/bin"))
        .cloned()
        .collect();
    find_executable(name, &dirs).or_else(|| find_in(name, &developer_dirs()))
}

/// `xcrun` が見るのと同じ順の、macOS の開発ツールの場所。
fn developer_dirs() -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let chosen = std::env::var_os("DEVELOPER_DIR").map(PathBuf::from);
    // `xcode-select` で選んだもの。
    let selected = std::fs::read_link("/var/db/xcode_select_link").ok();
    chosen
        .into_iter()
        .chain(selected)
        .chain(
            [
                "/Applications/Xcode.app/Contents/Developer",
                "/Library/Developer/CommandLineTools",
            ]
            .map(PathBuf::from),
        )
        .collect()
}

fn find_in(name: &str, developer_dirs: &[PathBuf]) -> Option<PathBuf> {
    let bins: Vec<PathBuf> = developer_dirs
        .iter()
        .flat_map(|dir| {
            [
                dir.join("Toolchains/XcodeDefault.xctoolchain/usr/bin"),
                dir.join("usr/bin"),
            ]
        })
        .collect();
    find_executable(name, &bins)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;

    use super::{find, find_in};

    fn make_executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_server_on_the_search_path_is_used_first() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("clangd");
        make_executable(&program);
        assert_eq!(find("clangd", &[dir.path().to_path_buf()]), Some(program));
    }

    #[test]
    fn the_first_developer_directory_with_the_server_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let (gone, xcode, tools) = (
            dir.path().join("gone"),
            dir.path().join("Xcode"),
            dir.path().join("CommandLineTools"),
        );
        let in_tools = tools.join("usr/bin/clangd");
        make_executable(&in_tools);
        let dirs = [gone, xcode.clone(), tools];
        assert_eq!(find_in("clangd", &dirs), Some(in_tools));

        let in_xcode = xcode.join("Toolchains/XcodeDefault.xctoolchain/usr/bin/clangd");
        make_executable(&in_xcode);
        assert_eq!(find_in("clangd", &dirs), Some(in_xcode));
        assert_eq!(find_in("sourcekit-lsp", &dirs), None);
        assert_eq!(find_in("clangd", &[]), None);
    }
}

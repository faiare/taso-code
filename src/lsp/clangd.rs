//! C の言語サーバー（clangd）の見つけ方と、索引の消し方。
//!
//! 利用者の clangd を使い、ダウンロードはしない。`--query-driver` は渡さない（渡すと、
//! `compile_commands.json` に書かれたコンパイラを動かすようになる）。

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::index_dirs::is_reached_without_links;
use super::servers::{Launch, find_executable, plain};
use crate::localization::tr;
use crate::notifications::Notice;

/// clangd が、`compile_commands.json` などのあるディレクトリに作る索引。
const INDEX: &str = ".cache/clangd/index";

/// `search_path` か、macOS の開発ツールにある clangd。
pub fn find(search_path: &[PathBuf]) -> Option<PathBuf> {
    // macOS の `/usr/bin/clangd` は開発ツールへの取り次ぎで、開発ツールがないと、起動したときに
    // インストールを促すダイアログを出す。取り次ぎは使わずに、開発ツールの中を直接探す。
    let dirs: Vec<PathBuf> = search_path
        .iter()
        .filter(|dir| !cfg!(target_os = "macos") || dir.as_path() != Path::new("/usr/bin"))
        .cloned()
        .collect();
    find_executable("clangd", &dirs).or_else(|| find_in_developer_dirs(&developer_dirs()))
}

/// `xcrun` が見るのと同じ順の、macOS の開発ツール（Xcode かコマンドラインツール）の場所。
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

fn find_in_developer_dirs(dirs: &[PathBuf]) -> Option<PathBuf> {
    let bins: Vec<PathBuf> = dirs
        .iter()
        .flat_map(|dir| {
            [
                dir.join("Toolchains/XcodeDefault.xctoolchain/usr/bin"),
                dir.join("usr/bin"),
            ]
        })
        .collect();
    find_executable("clangd", &bins)
}

pub fn launch(program: PathBuf) -> Launch {
    Launch {
        // コンパイルの設定（`compile_commands.json` など）のない `.h` は、拡張子から C++ として
        // 読まれるので、C と決める。設定のあるファイルには使われない。
        initialization_options: json!({"fallbackFlags": ["-xc"]}),
        // 既定では、要求のたびに標準エラーに記録を書く。
        ..plain(program, &["--log=error"])
    }
}

pub fn missing_notice() -> Notice {
    Notice::warning(tr!(
        "C の診断や補完などを使うには、clangd を入れてください（macOS では、Xcode の\
         コマンドラインツールに入っています）。ほかの場所に入れてあれば、「設定…」の「ツールの場所」に足せます",
        "Install clangd to get problems, completion, and more for C. On macOS, it comes with the \
         Xcode command line tools. If it is installed elsewhere, add its directory under “Tool locations” in Settings.",
        "C의 문제 진단과 자동 완성 등을 사용하려면 clangd를 설치하세요. macOS에서는 Xcode 명령줄 \
         도구에 포함되어 있습니다. 다른 위치에 설치했다면 설정의 ‘도구 위치’에서 추가할 수 있습니다."
    ))
    .title(tr!(
        "clangd が見つかりません",
        "clangd was not found",
        "clangd를 찾을 수 없습니다"
    ))
}

pub fn unremoved_notice(dir: &Path, error: &io::Error) -> Notice {
    let dir = dir.display();
    Notice::warning(format!("{dir}: {error}")).title(tr!(
        "clangd の索引を消せません",
        "Couldn't clear the clangd index",
        "clangd 색인을 지울 수 없습니다"
    ))
}

/// `root` と、`files` のディレクトリから `root` までにある索引を消し、消せなかったものを返す。
/// clangd を止めてから、バックグラウンドで呼ぶ。
///
/// プロジェクトの外の索引（`compile_commands.json` のないファイルのものなど）は、ほかの
/// エディタと分け合うので消さない。
pub fn remove_indexes(files: &[PathBuf], root: &Path) -> Vec<(PathBuf, io::Error)> {
    let dirs: BTreeSet<&Path> = files
        .iter()
        .flat_map(|file| file.ancestors().skip(1))
        .filter(|dir| dir.starts_with(root))
        .chain([root])
        .collect();
    dirs.into_iter()
        .map(|dir| dir.join(INDEX))
        .filter(|index| is_reached_without_links(root, index))
        .filter_map(|index| {
            let error = std::fs::remove_dir_all(&index).err()?;
            Some((index, error))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::Path;

    use super::{find, find_in_developer_dirs, launch, remove_indexes};

    fn make_executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_clangd_on_the_search_path_is_used_without_asking_compilers() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("clangd");
        make_executable(&program);
        assert_eq!(find(&[dir.path().to_path_buf()]), Some(program.clone()));
        let args = launch(program).args;
        assert!(!args.iter().any(|arg| arg.contains("query-driver")));
    }

    #[test]
    fn the_first_developer_directory_with_clangd_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let (gone, xcode, tools) = (
            dir.path().join("gone"),
            dir.path().join("Xcode"),
            dir.path().join("CommandLineTools"),
        );
        let in_tools = tools.join("usr/bin/clangd");
        make_executable(&in_tools);
        let dirs = [gone, xcode.clone(), tools];
        assert_eq!(find_in_developer_dirs(&dirs), Some(in_tools));

        let in_xcode = xcode.join("Toolchains/XcodeDefault.xctoolchain/usr/bin/clangd");
        make_executable(&in_xcode);
        assert_eq!(find_in_developer_dirs(&dirs), Some(in_xcode));
        assert_eq!(find_in_developer_dirs(&[]), None);
    }

    #[test]
    fn only_indexes_in_the_project_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let index = |dir: &Path| {
            let index = dir.join(".cache/clangd/index");
            fs::create_dir_all(&index).unwrap();
            fs::write(index.join("a.idx"), "").unwrap();
            index
        };
        let removed = [index(&root), index(&root.join("lib"))];
        let kept = [index(dir.path()), index(&root.join("other"))];
        // リンクの先は、ほかの所のもの。
        let elsewhere = index(&dir.path().join("elsewhere"));
        fs::create_dir_all(root.join("lib/src")).unwrap();
        symlink(
            dir.path().join("elsewhere/.cache"),
            root.join("lib/src/.cache"),
        )
        .unwrap();

        let unremoved = remove_indexes(&[root.join("lib/src/a.c")], &root);

        assert!(unremoved.is_empty());
        for index in removed {
            assert!(!index.exists(), "{}", index.display());
            assert!(index.parent().unwrap().exists());
        }
        for index in kept.into_iter().chain([elsewhere]) {
            assert!(index.join("a.idx").exists(), "{}", index.display());
        }
    }
}

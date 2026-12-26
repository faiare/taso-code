//! アプリのデータディレクトリに残っている、言語サーバーの索引。
//!
//! いま使っているサーバーは、索引をディスクに残さない（メモリに持つだけ）。残っているのは、
//! 前に使っていた PHP のサーバーに、アプリが置き場所を渡していたもの。消すのは [`PLACES`] に
//! 挙げた場所だけで、ダウンロードしたサーバーの本体は残す。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::download::Text;
use crate::localization::tr;

/// 索引を置いていた場所。`servers/<slug>/` か、`inside` があれば `servers/<slug>/<バージョン>/<inside>/`。
struct Place {
    label: Text,
    slug: &'static str,
    inside: Option<&'static str>,
}

const PLACES: [Place; 4] = [
    Place {
        label: || {
            tr!(
                "Intelephense の索引",
                "Intelephense index",
                "Intelephense 색인"
            )
        },
        slug: "intelephense",
        inside: Some("storage"),
    },
    Place {
        label: || tr!("Phpactor の索引", "Phpactor index", "Phpactor 색인"),
        slug: "phpactor",
        inside: Some("cache-1"),
    },
    Place {
        label: || {
            tr!(
                "Intelephense の索引に足した定義",
                "Definitions added to the Intelephense index",
                "Intelephense 색인에 추가한 정의"
            )
        },
        slug: "intelephense-projects",
        inside: None,
    },
    Place {
        label: || {
            tr!(
                "Phpactor の索引に足した定義",
                "Definitions added to the Phpactor index",
                "Phpactor 색인에 추가한 정의"
            )
        },
        slug: "phpactor-projects",
        inside: None,
    },
];

/// 消せる索引のディレクトリ。
#[derive(Clone, Debug, PartialEq)]
pub struct IndexDir {
    pub label: &'static str,
    pub path: PathBuf,
    pub bytes: u64,
}

/// 消せなかった索引。
#[derive(Debug)]
pub struct Unremoved {
    pub dir: IndexDir,
    /// 残っている大きさ。
    pub left: u64,
    pub error: io::Error,
}

/// `servers_dir` に残っている索引。時間がかかるので、バックグラウンドで呼ぶ。
///
/// 途中にシンボリックリンクがあるものは、アプリが作ったものではないので含めない。
pub fn find(servers_dir: &Path) -> Vec<IndexDir> {
    let mut found = Vec::new();
    for place in &PLACES {
        let base = servers_dir.join(place.slug);
        let paths = match place.inside {
            None => vec![base],
            Some(inside) if is_reached_without_links(servers_dir, &base) => {
                let mut paths: Vec<_> = fs::read_dir(&base)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|version| version.path().join(inside))
                    .collect();
                paths.sort();
                paths
            }
            Some(_) => Vec::new(),
        };
        for path in paths {
            if is_reached_without_links(servers_dir, &path) {
                found.push(IndexDir {
                    label: (place.label)(),
                    bytes: size(&path),
                    path,
                });
            }
        }
    }
    found
}

/// [`find`] で見つけた `dirs` を消し、消せなかったものを返す。1 つ失敗しても、残りは消す。
/// 時間がかかるので、バックグラウンドで呼ぶ。
pub fn remove(servers_dir: &Path, dirs: Vec<IndexDir>) -> Vec<Unremoved> {
    dirs.into_iter()
        .filter_map(|dir| {
            // 確かめている間に、すでに消えたもの。
            if matches!(fs::symlink_metadata(&dir.path), Err(error) if error.kind() == io::ErrorKind::NotFound)
            {
                return None;
            }
            // 見つけた後に置き換えられたものは、たどらない。
            let removed = if is_reached_without_links(servers_dir, &dir.path) {
                // 中のシンボリックリンクは、リンクだけを消す。
                fs::remove_dir_all(&dir.path)
            } else {
                Err(io::Error::other(tr!(
                    "ディレクトリでなくなっています",
                    "It is no longer a directory",
                    "더 이상 디렉터리가 아닙니다"
                )))
            };
            let error = removed.err()?;
            Some(Unremoved {
                left: size(&dir.path),
                dir,
                error,
            })
        })
        .collect()
}

/// `path` が `servers_dir` の中のディレクトリで、`servers_dir` からそこまでに
/// シンボリックリンクがないか。
pub(super) fn is_reached_without_links(servers_dir: &Path, path: &Path) -> bool {
    path.starts_with(servers_dir)
        && path
            .ancestors()
            .take_while(|dir| dir.starts_with(servers_dir))
            .all(|dir| fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()))
}

/// `dir` の中のファイルの大きさの合計。読めないものは数えない。リンクはたどらない。
fn size(dir: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            // `DirEntry::metadata` はリンクをたどらない。
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};

    use super::{IndexDir, find, remove};

    fn write(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0; bytes]).unwrap();
    }

    fn paths(dirs: &[IndexDir]) -> Vec<&Path> {
        dirs.iter().map(|dir| dir.path.as_path()).collect()
    }

    /// 索引とほかのものが混ざったデータディレクトリの `servers`。
    fn servers() -> (tempfile::TempDir, PathBuf) {
        let data = tempfile::tempdir().unwrap();
        let servers = data.path().join("servers");
        for (file, bytes) in [
            ("intelephense/1.18.5/storage/1/data", 10),
            ("intelephense/1.18.5/package/lib/intelephense.js", 1),
            ("phpactor/2026/cache-1/phpactor/index/a", 20),
            ("phpactor/2026/cache-1/phpactor/index/b", 5),
            ("phpactor/2026/phpactor.phar", 1),
            ("intelephense-projects/abc/model.php", 3),
            ("phpactor-projects/abc/config/phpactor/phpactor.json", 4),
            // 同じ名前のディレクトリが、いまのサーバーの中にあっても消さない。
            ("vtsls/0.3.0/storage/a", 1),
            ("php-taso-lsp/0.3.2/php-taso-lsp", 1),
            ("../sessions", 1),
            ("../trusted-projects", 1),
        ] {
            write(&servers.join(file), bytes);
        }
        (data, servers)
    }

    #[test]
    fn only_the_indexes_are_found_and_removed() {
        let (data, servers) = servers();
        let found = find(&servers);
        assert_eq!(
            paths(&found),
            [
                servers.join("intelephense/1.18.5/storage"),
                servers.join("phpactor/2026/cache-1"),
                servers.join("intelephense-projects"),
                servers.join("phpactor-projects"),
            ]
        );
        let sizes: Vec<_> = found.iter().map(|dir| dir.bytes).collect();
        assert_eq!(sizes, [10, 25, 3, 4]);

        assert!(remove(&servers, found.clone()).is_empty());

        assert!(found.iter().all(|dir| !dir.path.exists()));
        assert_eq!(find(&servers), [] as [IndexDir; 0]);
        for kept in [
            "servers/intelephense/1.18.5/package/lib/intelephense.js",
            "servers/phpactor/2026/phpactor.phar",
            "servers/vtsls/0.3.0/storage/a",
            "servers/php-taso-lsp/0.3.2/php-taso-lsp",
            "sessions",
            "trusted-projects",
        ] {
            assert!(data.path().join(kept).is_file(), "{kept}");
        }
        // すでにないものは、失敗にしない。
        assert!(remove(&servers, found).is_empty());
    }

    #[test]
    fn a_missing_directory_has_no_indexes() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(find(&data.path().join("servers")), [] as [IndexDir; 0]);
    }

    #[test]
    fn links_are_not_followed_out_of_the_data_directory() {
        let outside = tempfile::tempdir().unwrap();
        let precious = outside.path().join("1.0/storage/precious");
        write(&precious, 100);
        let data = tempfile::tempdir().unwrap();
        let servers = data.path().join("servers");
        // サーバーのディレクトリ・バージョン・索引そのものがリンクのもの。
        fs::create_dir_all(servers.join("phpactor/1.0")).unwrap();
        symlink(outside.path(), servers.join("intelephense")).unwrap();
        symlink(outside.path(), servers.join("phpactor/1.0/cache-1")).unwrap();
        symlink(outside.path(), servers.join("phpactor/2.0")).unwrap();
        symlink(outside.path(), servers.join("intelephense-projects")).unwrap();
        // 索引の中にリンクがあるもの。
        write(&servers.join("phpactor-projects/abc/a"), 2);
        symlink(outside.path(), servers.join("phpactor-projects/link")).unwrap();

        let found = find(&servers);
        assert_eq!(paths(&found), [servers.join("phpactor-projects")]);
        assert!(found[0].bytes < 100, "リンクの先は数えない");
        assert!(remove(&servers, found).is_empty());

        assert!(!servers.join("phpactor-projects").exists());
        assert!(precious.is_file());

        // `servers` 自体がリンクのとき。
        let linked = data.path().join("linked");
        write(&servers.join("phpactor-projects/abc/a"), 2);
        symlink(&servers, &linked).unwrap();
        assert_eq!(find(&linked), [] as [IndexDir; 0]);
    }

    #[test]
    fn an_index_replaced_by_a_link_after_it_was_found_is_left_alone() {
        let (_data, servers) = servers();
        let outside = tempfile::tempdir().unwrap();
        let precious = outside.path().join("abc/precious");
        write(&precious, 1);
        let mut found = find(&servers);
        found.retain(|dir| dir.path.ends_with("phpactor-projects"));
        fs::remove_dir_all(&found[0].path).unwrap();
        symlink(outside.path(), &found[0].path).unwrap();

        let unremoved = remove(&servers, found);

        assert_eq!(unremoved.len(), 1);
        assert!(precious.is_file());
    }

    #[test]
    fn a_failure_is_reported_with_what_is_left_and_the_rest_is_removed() {
        let (_data, servers) = servers();
        let locked = servers.join("intelephense/1.18.5/storage/1");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        // root は、書き込めないディレクトリからも消せる。
        let enforced = fs::write(locked.join("probe"), "").is_err();

        let unremoved = remove(&servers, find(&servers));

        if enforced {
            assert_eq!(unremoved.len(), 1);
            assert_eq!(unremoved[0].dir.label, "Intelephense の索引");
            assert_eq!(unremoved[0].left, 10);
            assert_eq!(
                unremoved[0].error.kind(),
                std::io::ErrorKind::PermissionDenied
            );
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(!servers.join("phpactor/2026/cache-1").exists());
        assert!(!servers.join("phpactor-projects").exists());
    }
}
